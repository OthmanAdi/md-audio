use crate::{playback::Player, reader::Document, voices::Voice};
use anyhow::{Context, Result, bail, ensure};
use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{BufRead, BufReader, BufWriter, Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Stdio},
    sync::mpsc::{self, Receiver},
    time::Duration,
};
use tempfile::NamedTempFile;

pub struct Options {
    pub play: bool,
    pub cache_dir: PathBuf,
    pub combine: Option<PathBuf>,
    pub overwrite: bool,
    pub partial: bool,
    pub python: String,
    pub worker: PathBuf,
}

#[cfg(windows)]
fn worker_job(child: &Child) -> Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    // Noninheritable handle. Windows terminates the worker and its descendants
    // if the CLI exits abruptly, including Ctrl+C and forced termination.
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error()).context("create worker job");
    }
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe {
        SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error()).context("configure worker shutdown");
    }
    if unsafe { AssignProcessToJobObject(raw, child.as_raw_handle()) } == 0 {
        return Err(std::io::Error::last_os_error()).context("attach worker to CLI lifetime");
    }
    Ok(job)
}

struct Worker {
    #[cfg(windows)]
    _job: std::os::windows::io::OwnedHandle,
    child: Child,
    input: ChildStdin,
    replies: Receiver<std::io::Result<String>>,
}

impl Worker {
    fn new(opts: &Options) -> Result<Self> {
        let mut child = crate::engine_command(&opts.python)
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .arg("-u")
            .arg(&opts.worker)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .context("launch speech worker")?;
        #[cfg(windows)]
        let job = match worker_job(&child) {
            Ok(handle) => handle,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let input = child
            .stdin
            .take()
            .context("speech worker stdin unavailable")?;
        let output = child
            .stdout
            .take()
            .context("speech worker stdout unavailable")?;
        let (sender, replies) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            #[cfg(windows)]
            _job: job,
            child,
            input,
            replies,
        })
    }

    fn synthesize(&mut self, voice: &Voice, text: &str, output: &Path) -> Result<()> {
        let request = json!({"engine":voice.engine,"model":voice.model,"config":voice.config,
            "speaker":voice.speaker,"language":voice.language,"text":text,"output":output});
        serde_json::to_writer(&mut self.input, &request)?;
        self.input.write_all(b"\n")?;
        self.input.flush()?;
        let line = self
            .replies
            .recv_timeout(Duration::from_secs(180))
            .context("worker exited or timed out waiting for audio")??;
        let reply: Value = serde_json::from_str(&line).context("invalid worker reply")?;
        ensure!(
            reply["ok"] == true,
            "{}",
            reply["error"].as_str().unwrap_or("synthesis failed")
        );
        Ok(())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn file_digest(path: &Path) -> Result<String> {
    digest_reader(File::open(path)?)
}

fn digest_reader(mut file: impl Read) -> Result<String> {
    let mut hash = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hash.update(&buf[..read]);
    }
    Ok(hex::encode(hash.finalize()))
}

fn open_wav(path: &Path) -> Result<WavReader<BufReader<File>>> {
    let file = File::open(path)?;
    let file_bytes = file.metadata()?.len();
    let r = WavReader::new(BufReader::new(file))?;
    let spec = r.spec();
    ensure!(
        spec.channels == 1
            && spec.sample_format == SampleFormat::Int
            && spec.bits_per_sample == 16
            && (1..=u32::MAX / 2).contains(&spec.sample_rate)
            && u64::from(r.duration()) * 2 <= file_bytes
            && r.duration() > 0,
        "expected nonempty mono PCM16 WAV at {}",
        path.display()
    );
    Ok(r)
}

fn pcm(path: &Path) -> Result<(u32, Vec<i16>)> {
    let mut r = open_wav(path)?;
    let rate = r.spec().sample_rate;
    let frames = r.duration() as usize;
    let data = r
        .samples::<i16>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    ensure!(data.len() == frames, "incomplete PCM");
    Ok((rate, data))
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn temp_at(path: &Path) -> Result<NamedTempFile> {
    fs::create_dir_all(parent(path))?;
    Ok(NamedTempFile::new_in(parent(path))?)
}

struct Cache<'a> {
    voice: &'a Voice,
    opts: &'a Options,
    runtime: String,
    worker: Option<Worker>,
    #[cfg(feature = "bench-adapters")]
    worker_starts: usize,
    hits: usize,
    calls: usize,
}

impl Cache<'_> {
    fn chunk(&mut self, text: &str, pause: u32) -> Result<(u32, Vec<i16>)> {
        let key = digest(&serde_json::to_vec(&json!([
            "md-audio-pcm-v1",
            self.runtime,
            self.voice.fingerprint,
            self.voice.engine,
            self.voice.speaker,
            self.voice.language,
            text,
            pause
        ]))?);
        let path = self.opts.cache_dir.join(format!("{key}.wav"));
        if let Ok((rate, data)) = pcm(&path) {
            self.hits += 1;
            return Ok((rate, data));
        }
        let temp = tempfile::Builder::new()
            .suffix(".wav")
            .tempfile_in(&self.opts.cache_dir)?;
        if self.worker.is_none() {
            self.worker = Some(Worker::new(self.opts)?);
            #[cfg(feature = "bench-adapters")]
            {
                self.worker_starts += 1;
            }
        }
        self.calls += 1;
        let output = std::path::absolute(temp.path())?;
        let result = self
            .worker
            .as_mut()
            .unwrap()
            .synthesize(self.voice, text, &output);
        if let Err(e) = result {
            self.worker.take();
            return Err(e);
        }
        let (rate, data) = pcm(temp.path()).context("invalid synthesized audio")?;
        temp.persist(&path)?;
        Ok((rate, data))
    }
}

fn sidecar(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".md-audio.json");
    PathBuf::from(name)
}

struct Target {
    path: PathBuf,
    owner: String,
    previous: Option<Value>,
    replace: bool,
    _lock: File,
}

impl Target {
    fn inspect(path: &Path, owner: String, overwrite: bool) -> Result<Self> {
        let lock_dir = std::env::temp_dir().join("md-audio-output-locks-v1");
        fs::create_dir_all(&lock_dir)?;
        let lock_path = lock_dir.join(digest(path_key(path)?.as_bytes()));
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock_path)?;
        lock.try_lock()
            .with_context(|| format!("output in use: {}", path.display()))?;
        let receipt = sidecar(path);
        let previous: Option<Value> = fs::read(&receipt)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        let owned = previous
            .as_ref()
            .is_some_and(|r| r["schema"] == "md-audio-output/1" && r["owner"] == owner);
        ensure!(
            !receipt.exists() || owned || overwrite,
            "receipt collision at {}",
            receipt.display()
        );
        let exists = path.try_exists()?;
        if exists && !overwrite {
            let actual = file_digest(path)?;
            let matches_receipt = previous
                .as_ref()
                .is_some_and(|r| r["sha256"] == actual || r["pending_sha256"] == actual);
            ensure!(
                owned && matches_receipt,
                "existing output at {} (use --overwrite to replace)",
                path.display()
            );
        }
        Ok(Self {
            path: path.to_owned(),
            owner,
            previous,
            replace: exists,
            _lock: lock,
        })
    }

    fn publish(&self, wav: NamedTempFile) -> Result<(bool, String)> {
        let hash = file_digest(wav.path())?;
        let previous = self
            .previous
            .as_ref()
            .filter(|r| r["schema"] == "md-audio-output/1" && r["owner"] == self.owner);
        let actual = if self.replace {
            Some(file_digest(&self.path)?)
        } else {
            None
        };
        if actual.as_deref() == Some(&hash) {
            if previous.is_none_or(|r| r["sha256"] != hash || !r["pending_sha256"].is_null()) {
                self.write_receipt(Some(&hash), None)?;
            }
            return Ok((false, hash));
        }
        // WAV and sidecar are separate files. Persist the intended digest first
        // so interruption at either rename leaves an attributable, retryable output.
        let authorized_old = actual.as_deref().filter(|digest| {
            previous.is_some_and(|r| {
                r["sha256"].as_str() == Some(*digest)
                    || r["pending_sha256"].as_str() == Some(*digest)
            })
        });
        self.write_receipt(authorized_old, Some(&hash))?;
        if self.replace {
            wav.persist(&self.path)?;
        } else {
            wav.persist_noclobber(&self.path)?;
        }
        self.write_receipt(Some(&hash), None)?;
        Ok((true, hash))
    }
    fn write_receipt(&self, committed: Option<&str>, pending: Option<&str>) -> Result<()> {
        let path = sidecar(&self.path);
        let mut temp = temp_at(&path)?;
        serde_json::to_writer_pretty(
            &mut temp,
            &json!({"schema":"md-audio-output/1","owner":self.owner,
            "sha256":committed,"pending_sha256":pending}),
        )?;
        temp.flush()?;
        temp.persist(path)?;
        Ok(())
    }
}

fn write_spec(rate: u32) -> WavSpec {
    WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    }
}

struct Audio {
    file: NamedTempFile,
    writer: WavWriter<BufWriter<File>>,
    rate: u32,
    frames: u64,
}

impl Audio {
    fn new(path: &Path, rate: u32) -> Result<Self> {
        let file = temp_at(path)?;
        let writer = WavWriter::new(BufWriter::new(file.reopen()?), write_spec(rate))?;
        Ok(Self {
            file,
            writer,
            rate,
            frames: 0,
        })
    }
    fn append(&mut self, samples: &[i16]) -> Result<()> {
        // Classic mono PCM16 RIFF has 36 bytes before sample data in its
        // 32-bit chunk size. Hound increments its own u32 counter per sample.
        const MAX_FRAMES: u64 = (u32::MAX as u64 - 36) / 2;
        ensure!(
            samples.len() as u64 <= MAX_FRAMES - self.frames,
            "audio exceeds the 4 GiB classic WAV limit; split the recording"
        );
        for &s in samples {
            self.writer.write_sample(s)?;
        }
        self.frames += samples.len() as u64;
        Ok(())
    }
    fn finish(self, target: &Target) -> Result<(bool, String)> {
        self.writer.finalize()?;
        target.publish(self.file)
    }
}

fn render_doc(
    doc: &Document,
    cache: &mut Cache,
    player: &mut Option<(u32, Player)>,
) -> Result<Value> {
    if let Some(reason) = &doc.error {
        bail!("{reason}");
    }
    ensure!(
        !doc.chunks.is_empty(),
        "document contains no speakable text"
    );
    let owner = fs::canonicalize(&doc.source)?
        .to_string_lossy()
        .into_owned();
    let target = Target::inspect(&doc.output, owner, cache.opts.overwrite)?;
    let mut audio: Option<Audio> = None;
    for chunk in &doc.chunks {
        let (rate, mut samples) = cache.chunk(&chunk.text, chunk.pause_ms)?;
        let silence = (rate as u64 * u64::from(chunk.pause_ms) / 1000) as usize;
        samples.resize(
            samples
                .len()
                .checked_add(silence)
                .context("chunk too long")?,
            0,
        );
        if cache.opts.play {
            if player.is_none() {
                *player = Some((rate, Player::new(rate)?));
            }
            let (device_rate, device) = player.as_mut().unwrap();
            ensure!(*device_rate == rate, "playback sample rate changed");
            device.push(&samples)?;
        }
        if audio.is_none() {
            audio = Some(Audio::new(&doc.output, rate)?);
        }
        let out = audio.as_mut().unwrap();
        ensure!(out.rate == rate, "chunk sample rate changed");
        out.append(&samples)?;
    }
    let out = audio.context("empty audio")?;
    let frames = out.frames;
    let rate = out.rate;
    let (changed, sha256) = out.finish(&target)?;
    Ok(
        json!({"status":"ok","frames":frames,"sample_rate":rate,"duration_seconds":frames as f64/rate as f64,
        "output":doc.output,"changed":changed,"sha256":sha256}),
    )
}

// Resolve each existing prefix, including directory junctions. The remaining
// components can name output folders that a dry run has not created yet.
fn path_key(path: &Path) -> Result<String> {
    use std::path::Component;
    let mut actual = PathBuf::new();
    for component in std::path::absolute(path)?.components() {
        match component {
            Component::CurDir => continue,
            Component::ParentDir => {
                actual.pop();
            }
            Component::Normal(_) => {
                actual.push(component);
                match fs::canonicalize(&actual) {
                    Ok(real) => actual = real,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => {
                        return Err(e).with_context(|| format!("resolve {}", actual.display()));
                    }
                }
            }
            _ => actual.push(component),
        }
    }
    Ok(actual.to_string_lossy().replace('/', "\\").to_lowercase())
}

pub fn validate_combine(docs: &[Document], path: &Path) -> Result<()> {
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav")),
        "combined filename must end in .wav"
    );
    let key = path_key(path)?;
    for doc in docs {
        ensure!(
            path_key(&doc.output)? != key && path_key(&doc.source)? != key,
            "combined path conflicts with a document: {}",
            path.display()
        );
    }
    Ok(())
}

// Hash and decode the same opened file. A concurrent atomic replacement cannot
// change that handle. Windows also rejects in-place writers while it is open.
fn open_chapter(path: &Path, expected: &str) -> Result<WavReader<BufReader<File>>> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1); // FILE_SHARE_READ
    }
    let mut f = options.open(path)?;
    ensure!(
        digest_reader(&mut f)? == expected,
        "chapter changed after rendering: {}",
        path.display()
    );
    f.rewind()?;
    Ok(WavReader::new(BufReader::new(f))?)
}

fn combine(path: &Path, docs: &[Document], results: &[Value], overwrite: bool) -> Result<Value> {
    let owner = format!("md-audio-combined:{}", path_key(path)?);
    let target = Target::inspect(path, owner, overwrite)?;
    let mut audio: Option<Audio> = None;
    let mut chapters = Vec::new();
    let mut buffer = Vec::with_capacity(8192);
    for (doc, res) in docs
        .iter()
        .zip(results)
        .filter(|(_, r)| r["status"] == "ok")
    {
        let mut r = open_chapter(
            &doc.output,
            res["sha256"].as_str().context("chapter digest missing")?,
        )?;
        let rate = r.spec().sample_rate;
        if audio.is_none() {
            audio = Some(Audio::new(path, rate)?);
        }
        let out = audio.as_mut().unwrap();
        ensure!(out.rate == rate, "chapter sample rates differ");
        let start = out.frames;
        for s in r.samples::<i16>() {
            buffer.push(s?);
            if buffer.len() == 8192 {
                out.append(&buffer)?;
                buffer.clear();
            }
        }
        out.append(&buffer)?;
        buffer.clear();
        ensure!(
            res["frames"].as_u64() == Some(out.frames - start),
            "chapter frame mismatch"
        );
        chapters.push(json!({"source":doc.relative,"start_frame":start,"end_frame":out.frames}));
    }
    let out = audio.context("no completed chapters")?;
    let result = json!({"status":"ok","output":path,"sample_rate":out.rate,"frames":out.frames,"chapters":chapters});
    out.finish(&target)?;
    Ok(result)
}
pub fn run(docs: &[Document], voice: &Voice, opts: &Options) -> Result<Value> {
    ensure!(!docs.is_empty(), "no Markdown documents selected");
    let started = crate::playback::invocation_start();
    fs::create_dir_all(&opts.cache_dir)?;
    let mut destinations = HashSet::new();
    for doc in docs {
        ensure!(
            destinations.insert(path_key(&doc.output)?),
            "duplicate output: {}",
            doc.output.display()
        );
    }
    if let Some(path) = &opts.combine {
        validate_combine(docs, path)?;
    }
    let mut cache = Cache {
        voice,
        opts,
        runtime: file_digest(&opts.worker)?,
        worker: None,
        #[cfg(feature = "bench-adapters")]
        worker_starts: 0,
        hits: 0,
        calls: 0,
    };
    let mut player = None;
    let mut results = Vec::new();
    let mut first_wav_ms = None;
    let mut successes = 0;
    #[cfg(feature = "bench-adapters")]
    let fresh_worker =
        std::env::var_os("MD_AUDIO_BENCH_FRESH_WORKER").is_some_and(|value| value == "1");
    for doc in docs {
        let prior = (cache.hits, cache.calls);
        let mut result = match render_doc(doc, &mut cache, &mut player) {
            Ok(v) => {
                successes += 1;
                first_wav_ms.get_or_insert_with(|| started.elapsed().as_secs_f64() * 1000.);
                v
            }
            Err(e) => json!({"status":"error","error":format!("{e:#}")}),
        };
        result["source"] = json!(doc.relative);
        result["output"] = json!(doc.output);
        result["warnings"] = json!(doc.warnings);
        result["chunks"] = json!(doc.chunks.len());
        result["cache_hits"] = json!(cache.hits - prior.0);
        result["synthesis_calls"] = json!(cache.calls - prior.1);
        results.push(result);
        #[cfg(feature = "bench-adapters")]
        if fresh_worker {
            cache.worker.take();
        }
    }
    let mut errors = Vec::new();
    let mut first_speech_ms = None;
    if let Some((_, mut sink)) = player {
        if let Err(e) = sink.finish() {
            errors.push(format!("playback: {e:#}"));
        }
        first_speech_ms = sink.first_speech_ms();
    }
    let combined = if let Some(path) = &opts.combine {
        if successes < docs.len() && !opts.partial {
            json!({"status":"skipped","reason":"one or more chapters failed"})
        } else {
            match combine(path, docs, &results, opts.overwrite) {
                Ok(v) => v,
                Err(e) => {
                    errors.push(format!("combined audio: {e:#}"));
                    json!({"status":"error","error":format!("{e:#}")})
                }
            }
        }
    } else {
        Value::Null
    };
    let status = if successes == 0 {
        "error"
    } else if successes < docs.len() || !errors.is_empty() {
        "partial"
    } else {
        "ok"
    };
    let mut root = docs[0].output.as_path();
    for _ in docs[0].relative.components() {
        root = parent(root);
    }
    fs::create_dir_all(root)?;
    let mut staging = tempfile::Builder::new()
        .prefix("md-audio-run-")
        .suffix(".tmp")
        .tempfile_in(root)?;
    let manifest = staging.path().with_extension("json");
    let mut result = json!({"version":1,"schema":"md-audio-result/1","status":status,"engine":voice.engine,
        "voice_fingerprint":voice.fingerprint,
        "voice":{"name":voice.name,"fingerprint":voice.fingerprint,"language":voice.language,
                 "speaker":voice.speaker,"engine":voice.engine,"engine_version":voice.version,
                 "backend":"python-worker","worker_sha256":cache.runtime},"documents":results,"combined":combined,
        "cache_hits":cache.hits,"synthesis_calls":cache.calls,"errors":errors,
        "first_speech_ms":first_speech_ms,"first_wav_ms":first_wav_ms,
        "elapsed_ms":started.elapsed().as_secs_f64()*1000.,"manifest":manifest});
    result["manifest_path"] = result["manifest"].clone();
    #[cfg(feature = "bench-adapters")]
    {
        result["benchmark_worker_starts"] = json!(cache.worker_starts);
    }
    serde_json::to_writer_pretty(&mut staging, &result)?;
    staging.flush()?;
    staging.persist_noclobber(manifest)?;
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use std::process::Command;

    #[test]
    fn protects_existing_audio_and_reuses_identical_owned_outputs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("Lösung.wav");
        fs::write(&path, b"preexisting")?;
        assert!(Target::inspect(&path, "doc".into(), false).is_err());
        let replace = Target::inspect(&path, "doc".into(), true)?;
        let mut wav = Audio::new(&path, 22050)?;
        wav.append(&[0, 160, -160])?;
        assert!(wav.finish(&replace)?.0);
        drop(replace);
        let target = Target::inspect(&path, "doc".into(), false)?;
        let mut same = Audio::new(&path, 22050)?;
        same.append(&[0, 160, -160])?;
        assert!(!same.finish(&target)?.0);
        drop(target);
        fs::write(&path, b"changed elsewhere")?;
        assert!(Target::inspect(&path, "doc".into(), false).is_err());
        Ok(())
    }

    #[test]
    fn recovers_interrupted_publication_on_either_side_of_wav_rename() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("render.wav");
        let old = digest(b"old");
        let new = digest(b"new");
        fs::write(&path, b"old")?;
        let target = Target::inspect(&path, "doc".into(), true)?;
        target.write_receipt(Some(&old), Some(&new))?;
        drop(target);
        drop(Target::inspect(&path, "doc".into(), false)?);
        fs::write(&path, b"new")?;
        let target = Target::inspect(&path, "doc".into(), false)?;
        let mut audio = temp_at(&path)?;
        audio.write_all(b"new")?;
        assert!(!target.publish(audio)?.0);
        let receipt: Value = serde_json::from_slice(&fs::read(sidecar(&path))?)?;
        assert_eq!(receipt["sha256"], new);
        assert!(receipt["pending_sha256"].is_null());
        Ok(())
    }
    #[test]
    fn rejects_riff_size_overflow_before_writing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut audio = Audio::new(&dir.path().join("limit.wav"), 22050)?;
        audio.frames = (u64::from(u32::MAX) - 36) / 2;
        assert!(audio.append(&[42]).is_err());
        assert_eq!(audio.writer.duration(), 0);
        Ok(())
    }

    #[test]
    fn aliases_cannot_acquire_a_second_output_lock() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let child = dir.path().join("placeholder");
        fs::create_dir(&child)?;
        let path = dir.path().join("note.wav");
        let alias = child.join("../note.wav");
        let held = Target::inspect(&path, "source".into(), false)?;
        assert!(Target::inspect(&alias, "source".into(), true).is_err());
        drop(held);
        drop(Target::inspect(&alias, "source".into(), false)?);
        Ok(())
    }
    #[test]
    fn rejects_changed_chapter_even_with_identical_frame_count() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("chapter.wav");
        let write = |sample: i16| -> Result<()> {
            let mut writer = WavWriter::create(&path, write_spec(22050))?;
            writer.write_sample(sample)?;
            writer.finalize()?;
            Ok(())
        };
        write(1)?;
        let expected = file_digest(&path)?;
        assert!(open_chapter(&path, &expected).is_ok());
        write(2)?;
        assert!(open_chapter(&path, &expected).is_err());
        Ok(())
    }
    #[test]
    fn resolves_missing_output_and_parent_alias() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let child = dir.path().join("subfolder");
        fs::create_dir(&child)?;
        assert_eq!(
            path_key(&child.join("../new/note.wav"))?,
            path_key(&dir.path().join("new/note.wav"))?
        );
        Ok(())
    }
    #[cfg(windows)]
    #[test]
    fn resolves_directory_junction_before_output_exists() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let physical = dir.path().join("actual");
        let junction = dir.path().join("alias");
        fs::create_dir(&physical)?;
        let output = Command::new("cmd")
            .args(["/d", "/c", "mklink", "/j"])
            .arg(&junction)
            .arg(&physical)
            .output()?;
        ensure!(
            output.status.success(),
            "junction fixture failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let aliases = (
            path_key(&physical.join("future/note.wav"))?,
            path_key(&junction.join("future/note.wav"))?,
        );
        fs::remove_dir(junction)?;
        assert_eq!(aliases.0, aliases.1);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn abrupt_cli_exit_terminates_its_worker() -> Result<()> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::{
            Foundation::WAIT_OBJECT_0,
            System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        };
        const PID_FILE: &str = "MD_AUDIO_TEST_OWNED_WORKER_PID";
        if let Some(pid_file) = std::env::var_os(PID_FILE) {
            let pid_file = PathBuf::from(pid_file);
            let dir = parent(&pid_file);
            let script = dir.join("worker.py");
            fs::write(&script, "import time\ntime.sleep(20)\n")?;
            let opts = Options {
                play: false,
                cache_dir: dir.into(),
                combine: None,
                overwrite: false,
                partial: false,
                python: "python".into(),
                worker: script,
            };
            let owned = Worker::new(&opts)?;
            fs::write(pid_file, owned.child.id().to_string())?;
            std::thread::sleep(Duration::from_secs(20));
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let pid_file = dir.path().join("pid");
        let mut cli = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "render::tests::abrupt_cli_exit_terminates_its_worker",
            ])
            .env(PID_FILE, &pid_file)
            .stdout(Stdio::null())
            .spawn()?;
        let mut process = None;
        for _ in 0..250 {
            if let Some(pid) = fs::read_to_string(&pid_file)
                .ok()
                .and_then(|s| s.parse::<u32>().ok())
            {
                let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
                if !h.is_null() {
                    process = Some(unsafe { OwnedHandle::from_raw_handle(h) });
                }
                break;
            }
            if cli.try_wait()?.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if cli.try_wait()?.is_none() {
            cli.kill()?;
        }
        cli.wait()?;
        let process = process.context("fixture failed to start worker")?;
        assert_eq!(
            unsafe { WaitForSingleObject(process.as_raw_handle(), 5000) },
            WAIT_OBJECT_0
        );
        Ok(())
    }
    #[test]
    fn rejects_truncated_chunk_cache() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("cached.wav");
        let mut writer = WavWriter::create(&path, write_spec(22050))?;
        writer.write_sample(123_i16)?;
        writer.finalize()?;
        assert_eq!(pcm(&path)?.1, vec![123]);
        let len = fs::metadata(&path)?.len();
        File::options().write(true).open(&path)?.set_len(len - 1)?;
        assert!(pcm(&path).is_err());
        Ok(())
    }
}
