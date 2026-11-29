use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("notes"))?;
        fs::create_dir_all(root.path().join("fake/piper"))?;
        fs::create_dir_all(root.path().join("fake/piper_tts-0.1.dist-info"))?;
        fs::write(
            root.path().join("fake/piper_tts-0.1.dist-info/METADATA"),
            "Metadata-Version: 2.1\nName: piper-tts\nVersion: 0.1\n",
        )?;
        fs::write(
            root.path().join("fake/piper/config.py"),
            "class SynthesisConfig:\n    def __init__(self, speaker_id=None): pass\n",
        )?;
        fs::write(
            root.path().join("fake/piper/__init__.py"),
            r#"
import os
from pathlib import Path
import struct
import time

class PiperVoice:
    @classmethod
    def load(cls, path, config_path):
        return cls()

    def synthesize_wav(self, text, output, settings):
        if text == "Break speech.":
            raise ValueError("fake voice rejected text")
        if text == "Hold output.":
            root = Path(os.environ["MD_AUDIO_TEST_SYNC"])
            root.joinpath("worker-entered").touch()
            deadline = time.monotonic() + 10
            while not root.joinpath("worker-release").is_file():
                if time.monotonic() >= deadline:
                    raise TimeoutError("test did not release worker")
                time.sleep(0.02)
        output.setparams((1, 2, 1000, 0, "NONE", "not compressed"))
        output.writeframes(struct.pack("<hhh", len(text), 123, -123))
"#,
        )?;
        fs::write(root.path().join("voice.onnx"), "fake model")?;
        fs::write(
            root.path().join("voice.onnx.json"),
            r#"{"audio":{"sample_rate":1000}}"#,
        )?;
        Ok(Self { root })
    }

    fn path(&self) -> &Path {
        self.root.path()
    }

    fn note(&self, relative: &str, contents: impl AsRef<[u8]>) -> Result<()> {
        let path = self.path().join("notes").join(relative);
        fs::create_dir_all(path.parent().context("note parent")?)?;
        fs::write(path, contents)?;
        Ok(())
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_md-audio"));
        command
            .current_dir(self.path())
            .env("PYTHONPATH", self.path().join("fake"))
            .env("APPDATA", self.path().join("settings"))
            .env("MD_AUDIO_TEST_SYNC", self.path())
            .args(args)
            .arg("--json");
        command
    }

    fn render(&self, path: &str) -> Command {
        self.command(&[
            "render",
            path,
            "--voice",
            "voice.onnx",
            "--out-dir",
            "out",
            "--cache-dir",
            "cache",
        ])
    }
}

fn receipt(output: Output, exit: i32) -> Result<Value> {
    assert_eq!(
        output.status.code(),
        Some(exit),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).context("expected a single JSON object on stdout")
}

#[test]
fn plan_reports_omissions_and_invalid_files() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.note("A.md", "# Einführung\n\n```python\nomitted()\n```\n")?;
    fixture.note("B.md", b"\xff")?;
    fixture.note("nested/C.markdown", "Skipped without recursion.")?;
    let result = receipt(
        fixture
            .command(&["plan", "notes", "--out-dir", "out"])
            .output()?,
        3,
    )?;
    assert_eq!(result["version"], 1);
    assert_eq!(result["status"], "partial");
    let docs = result["documents"].as_array().context("plan documents")?;
    assert_eq!(docs.len(), 2);
    assert_eq!(docs[0]["source"], "A.md");
    assert_eq!(docs[0]["chunks"], 1);
    assert_eq!(docs[0]["warnings"][0], "Code blocks omitted");
    assert_eq!(docs[1]["source"], "B.md");
    assert!(docs[1]["error"].as_str().unwrap().contains("UTF-8"));
    assert!(!fixture.path().join("out").exists());

    let invalid = receipt(fixture.command(&["plan", "nonexistent.md"]).output()?, 2)?;
    assert_eq!(invalid["status"], "error");
    Ok(())
}

fn samples(path: &Path) -> Result<Vec<i16>> {
    let mut reader = hound::WavReader::open(path)?;
    assert_eq!(reader.spec().sample_rate, 1000);
    assert_eq!(reader.spec().channels, 1);
    Ok(reader
        .samples::<i16>()
        .collect::<std::result::Result<_, _>>()?)
}

#[test]
fn folder_render_combines_pcm_and_reuses_unchanged_chunks() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.note("A.md", "Erster Text.\n\nSecond paragraph.")?;
    fixture.note("nested/Ü.md", "Another note.")?;
    let render = || {
        fixture
            .render("notes")
            .args(["--recursive", "--combine", "course.wav"])
            .output()
    };

    let first = receipt(render()?, 0)?;
    assert_eq!(first["synthesis_calls"], 3);
    assert_eq!(first["cache_hits"], 0);
    let unchanged = receipt(render()?, 0)?;
    assert_eq!(unchanged["synthesis_calls"], 0);
    assert_eq!(unchanged["cache_hits"], 3);
    assert_eq!(unchanged["documents"][0]["changed"], false);
    assert_eq!(unchanged["documents"][1]["changed"], false);

    fixture.note("A.md", "Ein anderer Text.\n\nSecond paragraph.")?;
    let changed = receipt(render()?, 0)?;
    assert_eq!(changed["synthesis_calls"], 1);
    assert_eq!(changed["cache_hits"], 2);
    assert_eq!(changed["documents"][0]["changed"], true);
    assert_eq!(changed["documents"][1]["changed"], false);
    let combined = &changed["combined"];
    let a = samples(&fixture.path().join("out/A.wav"))?;
    let b = samples(&fixture.path().join("out/nested/Ü.wav"))?;
    assert_eq!(combined["chapters"][0]["start_frame"], 0);
    assert_eq!(combined["chapters"][0]["end_frame"], a.len());
    assert_eq!(combined["chapters"][1]["start_frame"], a.len());
    assert_eq!(combined["chapters"][1]["end_frame"], a.len() + b.len());
    assert_eq!(combined["frames"], a.len() + b.len());
    assert_eq!(
        samples(&fixture.path().join("out/course.wav"))?,
        [a, b].concat()
    );
    let disk: Value = serde_json::from_slice(&fs::read(
        changed["manifest"].as_str().context("manifest path")?,
    )?)?;
    assert_eq!(changed, disk);
    Ok(())
}

#[test]
fn preserves_colliding_files_and_requires_explicit_partial_combining() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.note("A.md", "Successful speech.")?;
    fixture.note("B.md", "Break speech.")?;
    fixture.note("C.md", "Continues after failure.")?;
    fs::create_dir(fixture.path().join("out"))?;
    let occupied = fixture.path().join("out/A.wav");
    fs::write(&occupied, "user-owned output")?;

    let blocked = receipt(
        fixture
            .render("notes")
            .args(["--combine", "course.wav"])
            .output()?,
        3,
    )?;
    assert_eq!(fs::read_to_string(&occupied)?, "user-owned output");
    assert_eq!(blocked["documents"][0]["status"], "error");
    assert_eq!(blocked["documents"][0]["synthesis_calls"], 0);
    assert_eq!(blocked["documents"][1]["status"], "error");
    assert_eq!(blocked["documents"][2]["status"], "ok");
    assert_eq!(blocked["combined"]["status"], "skipped");
    assert!(!fixture.path().join("out/course.wav").exists());

    let partial = receipt(
        fixture
            .render("notes")
            .args(["--combine", "course.wav", "--partial", "--overwrite"])
            .output()?,
        3,
    )?;
    assert_eq!(partial["documents"][0]["status"], "ok");
    assert_eq!(partial["combined"]["status"], "ok");
    assert_eq!(partial["combined"]["chapters"][0]["source"], "A.md");
    assert_eq!(partial["combined"]["chapters"][1]["source"], "C.md");
    assert_eq!(partial["combined"]["chapters"].as_array().unwrap().len(), 2);
    Ok(())
}

#[test]
fn rejects_combined_output_resolving_to_a_document_wav() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.note("A.md", "First chapter.")?;
    fixture.note("B.md", "Second chapter.")?;
    let collision = receipt(
        fixture
            .render("notes")
            .args(["--combine", "../out/A.wav", "--overwrite"])
            .output()?,
        2,
    )?;
    assert_eq!(collision["status"], "error");
    assert!(!fixture.path().join("out/A.wav").exists());
    Ok(())
}

#[test]
fn ordered_profile_render_reuses_pcm_for_unaffected_paragraphs() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.note("A.md", "Read the API.\n\nAn ordinary paragraph.")?;
    fixture.note("B.md", "Opening chapter.")?;
    fs::write(fixture.path().join("order.json"), r#"["B.md","A.md"]"#)?;
    let profile = fixture.path().join("speech.json");
    let set_profile = |pronunciation: &str| -> Result<()> {
        fs::write(
            &profile,
            serde_json::to_vec(&serde_json::json!({
                "version": 1, "name": "lecture-de",
                "replacements": [{"from": "API", "to": pronunciation}]
            }))?,
        )?;
        Ok(())
    };
    let flags = ["--order", "order.json", "--pronunciations", "speech.json"];
    let plan = |show_text| {
        let mut command = fixture.command(&["plan", "notes"]);
        command.args(flags);
        if show_text {
            command.arg("--show-text");
        }
        command.output()
    };
    let render = || {
        fixture
            .render("notes")
            .args(flags)
            .args(["--combine", "course.wav"])
            .output()
    };

    set_profile("A P I")?;
    let preview = receipt(plan(true)?, 0)?;
    assert_eq!(preview["documents"][0]["source"], "B.md");
    assert_eq!(
        preview["documents"][1]["narration"][0]["text"],
        "Read the A P I."
    );
    let ordinary_plan = receipt(plan(false)?, 0)?;
    assert!(ordinary_plan["documents"][1].get("narration").is_none());

    let cold = receipt(render()?, 0)?;
    assert_eq!(cold["synthesis_calls"], 3);
    assert_eq!(cold["combined"]["chapters"][0]["source"], "B.md");
    assert_eq!(cold["combined"]["chapters"][1]["source"], "A.md");

    set_profile("ay pee eye")?;
    let revised = receipt(render()?, 0)?;
    assert_eq!(revised["cache_hits"], 2);
    assert_eq!(revised["synthesis_calls"], 1);
    assert_eq!(revised["documents"][0]["changed"], false);
    assert_eq!(revised["documents"][1]["changed"], true);
    assert_eq!(
        fs::read_to_string(fixture.path().join("notes/A.md"))?,
        "Read the API.\n\nAn ordinary paragraph."
    );
    Ok(())
}

fn wait_for_worker(fixture: &Fixture, child: &mut Child) -> Result<()> {
    let start = Instant::now();
    while !fixture.path().join("worker-entered").is_file() {
        assert!(
            child.try_wait()?.is_none(),
            "first render exited before starting synthesis"
        );
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "worker never entered"
        );
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

#[test]
fn concurrent_render_locks_document_output() -> Result<()> {
    let fixture = Fixture::new()?;
    fixture.note("A.md", "Hold output.")?;
    let mut first = fixture
        .render("notes")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    wait_for_worker(&fixture, &mut first)?;
    let second = fixture.render("notes").output();
    fs::write(fixture.path().join("worker-release"), "")?;
    let first = receipt(first.wait_with_output()?, 0)?;
    let second = receipt(second?, 3)?;
    assert_eq!(first["documents"][0]["status"], "ok");
    assert_eq!(second["documents"][0]["synthesis_calls"], 0);
    assert!(
        second["documents"][0]["error"]
            .as_str()
            .unwrap()
            .contains("output in use")
    );
    assert!(!samples(&fixture.path().join("out/A.wav"))?.is_empty());
    Ok(())
}
