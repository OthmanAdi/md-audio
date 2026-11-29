use anyhow::{Context, Result, bail};
use fs2::FileExt;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};
static PYTHON: std::sync::OnceLock<String> = std::sync::OnceLock::new();
pub fn set_python(path: &str) {
    let _ = PYTHON.set(path.to_string());
}

#[derive(Clone, Debug)]
pub struct Voice {
    pub name: String,
    pub version: String,
    pub engine: String,
    pub model: String,
    pub config: String,
    pub speaker: String,
    pub language: String,
    pub fingerprint: String,
}

// Windows: %APPDATA%/md-audio/voices.json. Else: $XDG_CONFIG_HOME/md-audio/voices.json
// or ~/.config/md-audio/voices.json. No raw model data is stored here.
fn config_path() -> Result<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .context("cannot locate user configuration directory")?;
    Ok(base.join("md-audio").join("voices.json"))
}
fn read_registry() -> Result<Value> {
    let p = config_path()?;
    if !p.exists() {
        return Ok(json!({"version":1,"default":null,"voices":{}}));
    }
    let v: Value =
        serde_json::from_slice(&fs::read(&p).with_context(|| format!("reading {}", p.display()))?)?;
    if v["version"] != 1 || !v["voices"].is_object() {
        bail!("invalid or unsupported voice registry: {}", p.display());
    }
    Ok(v)
}
fn lock_registry() -> Result<fs::File> {
    let p = config_path()?;
    fs::create_dir_all(p.parent().unwrap())?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(p.with_extension("lock"))?;
    file.lock_exclusive()?;
    Ok(file)
}
fn write_registry(v: &Value) -> Result<()> {
    use std::io::Write;
    let p = config_path()?;
    fs::create_dir_all(p.parent().unwrap())?;
    let mut temp = tempfile::NamedTempFile::new_in(p.parent().unwrap())?;
    temp.write_all(&serde_json::to_vec_pretty(v)?)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    temp.persist(&p).map_err(|e| e.error)?;
    Ok(())
}
fn engine_alias(alias: &str) -> Result<(&str, &str)> {
    let (engine, name) = alias
        .split_once(':')
        .context("voice alias must be piper:name or kokoro:name")?;
    if !matches!(engine, "piper" | "kokoro") || name.is_empty() || name.contains(':') {
        bail!("invalid voice alias: {alias}");
    }
    Ok((engine, name))
}
fn absolute_file(path: &Path) -> Result<String> {
    let p = fs::canonicalize(path)
        .with_context(|| format!("voice file not found: {}", path.display()))?;
    if !p.is_file() {
        bail!("voice path is not a file: {}", p.display());
    }
    Ok(p.to_string_lossy().into_owned())
}
fn hash_file(h: &mut Sha256, path: &str) -> Result<()> {
    let mut f = fs::File::open(path)?;
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(())
}
fn runtime_version(engine: &str) -> Result<String> {
    let package = if engine == "piper" {
        "piper-tts"
    } else {
        "kokoro-onnx"
    };
    let out = crate::engine_command(PYTHON.get().map_or("python", String::as_str))
        .args([
            "-c",
            "import importlib.metadata,sys; print(importlib.metadata.version(sys.argv[1]))",
            package,
        ])
        .output()
        .context("could not start Python to identify voice runtime")?;
    if !out.status.success() {
        bail!(
            "Python package {package} is unavailable: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
pub fn list() -> Result<Value> {
    read_registry()
}
pub fn register(
    alias: &str,
    model: &Path,
    config: Option<&Path>,
    speaker: Option<&str>,
    language: Option<&str>,
    validate: bool,
    default_if_unset: bool,
) -> Result<Value> {
    let (engine, _) = engine_alias(alias)?;
    let model = absolute_file(model)?;
    let default_config = PathBuf::from(format!("{model}.json"));
    let config = absolute_file(config.unwrap_or(&default_config))?;
    let speaker = speaker.unwrap_or("");
    let language = language.unwrap_or("");
    if validate {
        let extension = Path::new(&model).extension().and_then(|part| part.to_str());
        if !extension.is_some_and(|part| part.eq_ignore_ascii_case("onnx"))
            || fs::metadata(&model)?.len() == 0
            || model == config
        {
            bail!("choose a nonempty ONNX model and its separate voice configuration");
        }
        validate_config(engine, &config, speaker, language)?;
        runtime_version(engine)?;
        if engine == "kokoro" {
            let out = crate::engine_command(PYTHON.get().map_or("python", String::as_str))
                .args([
                    "-c",
                    "import sys,zipfile; z=zipfile.ZipFile(sys.argv[1]); z.getinfo(sys.argv[2]+'.npy')",
                    &config,
                    speaker,
                ])
                .output()
                .context("open the Kokoro voice bank")?;
            if !out.status.success() {
                bail!(
                    "the Kokoro voice bank does not contain speaker {speaker} or could not be opened"
                );
            }
        }
    }
    let _lock = lock_registry()?;
    let mut v = read_registry()?;
    v["voices"][alias] = json!({"engine":engine,"model":model,"config":config,"speaker":speaker,"language":language});
    if default_if_unset && v["default"].is_null() {
        v["default"] = json!(alias);
    }
    write_registry(&v)?;
    Ok(v["default"].clone())
}
pub fn set_default(alias: &str) -> Result<()> {
    let _lock = lock_registry()?;
    let mut v = read_registry()?;
    if v["voices"].get(alias).is_none() {
        bail!("unknown voice alias: {alias}");
    }
    v["default"] = json!(alias);
    write_registry(&v)
}
pub fn resolve(selection: Option<&str>) -> Result<Voice> {
    let v = read_registry()?;
    let selected = selection
        .or_else(|| v["default"].as_str())
        .context("no voice selected; register an alias and set a default")?;
    let (engine, model, config, speaker, language) = if Path::new(selected).is_file() {
        let m = absolute_file(Path::new(selected))?;
        let c = absolute_file(Path::new(&format!("{m}.json")))?;
        ("piper".to_string(), m, c, String::new(), String::new())
    } else {
        let (engine, _) = engine_alias(selected)?;
        let item = v["voices"]
            .get(selected)
            .with_context(|| format!("unknown voice alias: {selected}"))?;
        let field = |name: &str| -> Result<String> {
            Ok(item[name]
                .as_str()
                .with_context(|| format!("voice missing {name}"))?
                .to_string())
        };
        (
            engine.to_string(),
            absolute_file(Path::new(&field("model")?))?,
            absolute_file(Path::new(&field("config")?))?,
            field("speaker")?,
            field("language")?,
        )
    };
    static PIPER_VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    static KOKORO_VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let slot = if engine == "piper" {
        &PIPER_VERSION
    } else {
        &KOKORO_VERSION
    };
    validate_config(&engine, &config, &speaker, &language)?;
    let version = if let Some(v) = slot.get() {
        v.clone()
    } else {
        let v = runtime_version(&engine)?;
        let _ = slot.set(v.clone());
        v
    };
    let mut hash = Sha256::new();
    hash.update(b"md-audio-voice-v1\0");
    for s in [&engine, &version, &speaker, &language] {
        hash.update((s.len() as u64).to_le_bytes());
        hash.update(s.as_bytes());
    }
    hash_file(&mut hash, &model)?;
    hash.update(b"\0config\0");
    hash_file(&mut hash, &config)?;
    Ok(Voice {
        name: selected.to_string(),
        version,
        engine,
        model,
        config,
        speaker,
        language,
        fingerprint: format!("{:x}", hash.finalize()),
    })
}

fn validate_config(engine: &str, config: &str, speaker: &str, language: &str) -> Result<()> {
    if engine == "piper" {
        let metadata: Value =
            serde_json::from_slice(&fs::read(config)?).context("invalid Piper voice JSON")?;
        if metadata["audio"]["sample_rate"].as_u64().unwrap_or(0) == 0 {
            bail!("Piper voice configuration has no valid sample rate");
        }
        let count = metadata["num_speakers"].as_u64().unwrap_or(1);
        if !speaker.is_empty() {
            let id: u64 = speaker
                .parse()
                .context("Piper speaker must be a numeric ID")?;
            if id >= count {
                bail!("Piper speaker ID {id} outside range 0..{count}");
            }
        }
        if !language.is_empty()
            && let Some(code) = metadata["language"]["code"].as_str()
            && !code
                .replace('_', "-")
                .eq_ignore_ascii_case(&language.replace('_', "-"))
        {
            bail!("Piper voice language {code} does not match requested {language}");
        }
    } else if speaker.is_empty() {
        bail!("Kokoro requires a named speaker");
    }
    Ok(())
}
