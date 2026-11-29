mod playback;
mod policy;
mod reader;
mod render;
mod voices;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

#[derive(Parser)]
#[command(
    name = "md-audio",
    version,
    about = "Read Markdown aloud with local voices",
    after_help = "First listen: md-audio play talk.md --voice piper:lessac\nSave a WAV: md-audio talk.md"
)]
struct Cli {
    #[arg(long, global = true)]
    json: bool,
    #[arg(long, global = true)]
    python: Option<String>,
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Play speech as chunks become ready and save the WAV.
    Play(Input),
    /// Save speech as WAV files.
    Render(Input),
    /// Preview inputs, spoken chunk counts and omissions.
    Plan(Input),
    /// Check the selected runtime and voice.
    Doctor {
        #[arg(long)]
        voice: Option<String>,
    },
    /// Manage local voices.
    Voices {
        #[command(subcommand)]
        command: VoiceAction,
    },
}
#[derive(Subcommand)]
enum VoiceAction {
    List,
    Add {
        alias: String,
        #[arg(long)]
        model: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        speaker: Option<String>,
        #[arg(long)]
        language: Option<String>,
        /// Check model metadata and that the selected runtime is installed.
        #[arg(long)]
        validate: bool,
        /// Use this alias when the registry has no default yet.
        #[arg(long)]
        default_if_unset: bool,
    },
    Default {
        alias: String,
    },
}
#[derive(Args)]
struct Input {
    path: PathBuf,
    /// JSON file listing every selected chapter in reading order.
    #[arg(long)]
    order: Option<PathBuf>,
    /// Named pronunciation rules for this reading.
    #[arg(long)]
    pronunciations: Option<PathBuf>,
    /// Include the spoken text and source byte ranges in a plan.
    #[arg(long)]
    show_text: bool,
    #[arg(long)]
    voice: Option<String>,
    #[arg(long)]
    recursive: bool,
    #[arg(long)]
    out_dir: Option<PathBuf>,
    #[arg(long)]
    cache_dir: Option<PathBuf>,
    #[arg(long)]
    combine: Option<PathBuf>,
    #[arg(long)]
    overwrite: bool,
    #[arg(long, requires = "combine")]
    partial: bool,
}
fn interpreter(explicit: Option<String>) -> String {
    explicit
        .or_else(|| std::env::var("MD_AUDIO_PYTHON").ok())
        .or_else(|| {
            let exe = std::env::current_exe().ok()?;
            let text = std::fs::read_to_string(exe.with_file_name("python-path.txt")).ok()?;
            Some(text.trim_start_matches('\u{feff}').trim().to_owned()).filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "python".into())
}

fn engine_command(python: &str) -> Command {
    let mut command = Command::new(python);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}
fn run(input: Input, mode: &str, python: String) -> Result<Value> {
    let cache = input.cache_dir.unwrap_or_else(|| {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("md-audio/cache")
    });
    if input.show_text && mode != "plan" {
        bail!("--show-text is available with plan")
    }
    let mut docs = reader::discover(
        &input.path,
        input.recursive,
        input.out_dir.as_deref(),
        &cache,
    )?;
    policy::apply(
        &mut docs,
        input.order.as_deref(),
        input.pronunciations.as_deref(),
    )?;
    if docs.is_empty() {
        bail!("No Markdown files found in {}", input.path.display())
    }
    let base = input.out_dir.as_deref().unwrap_or_else(|| {
        if input.path.is_dir() {
            &input.path
        } else {
            input.path.parent().unwrap_or(Path::new("."))
        }
    });
    let combine = input.combine.map(|p| base.join(p));
    if let Some(ref target) = combine {
        render::validate_combine(&docs, target)?;
    }
    if mode == "plan" {
        let entries:Vec<_>=docs.iter().map(|d|{
            let mut row=json!({"source":d.relative,"output":d.output,"chunks":d.chunks.len(),"warnings":d.warnings,"error":d.error});
            if input.show_text {row["narration"]=json!(d.chunks)}
            row
        }).collect();
        let status = if docs.iter().any(|d| d.error.is_some()) {
            "partial"
        } else {
            "ok"
        };
        return Ok(json!({"version":1,"status":status,"documents":entries,"combined":combine}));
    }
    let voice = voices::resolve(input.voice.as_deref())?;
    let mut worker = tempfile::Builder::new().suffix(".py").tempfile()?;
    worker.write_all(include_bytes!("../engine/worker.py"))?;
    render::run(
        &docs,
        &voice,
        &render::Options {
            play: mode == "play",
            cache_dir: cache,
            combine,
            overwrite: input.overwrite,
            partial: input.partial,
            python,
            worker: worker.path().into(),
        },
    )
}
fn execute(cli: Cli) -> Result<Value> {
    let python = interpreter(cli.python);
    voices::set_python(&python);
    match cli.command {
        Action::Play(i) => run(i, "play", python),
        Action::Render(i) => run(i, "render", python),
        Action::Plan(i) => run(i, "plan", python),
        Action::Voices { command } => match command {
            VoiceAction::List => voices::list(),
            VoiceAction::Add {
                alias,
                model,
                config,
                speaker,
                language,
                validate,
                default_if_unset,
            } => {
                let default = voices::register(
                    &alias,
                    &model,
                    config.as_deref(),
                    speaker.as_deref(),
                    language.as_deref(),
                    validate,
                    default_if_unset,
                )?;
                let mut result = json!({"status":"ok","registered":alias});
                if default_if_unset {
                    result["default"] = default;
                }
                Ok(result)
            }
            VoiceAction::Default { alias } => {
                voices::set_default(&alias)?;
                Ok(json!({"status":"ok","default":alias}))
            }
        },
        Action::Doctor { voice } => {
            let v = voices::resolve(voice.as_deref())?;
            let pkg = if v.engine == "kokoro" {
                "kokoro-onnx"
            } else {
                "piper-tts"
            };
            let o=engine_command(&python).args(["-c","import sys, importlib, importlib.metadata as m; importlib.import_module(sys.argv[2]); print(m.version(sys.argv[1]))",pkg,if v.engine=="kokoro"{"kokoro_onnx"}else{"piper"}]).output().context("launch speech Python")?;
            if !o.status.success() {
                bail!(
                    "Cannot import {pkg} in {python}: {}",
                    String::from_utf8_lossy(&o.stderr)
                )
            }
            Ok(
                json!({"status":"ok","python":python,"engine":v.engine,"engine_version":String::from_utf8_lossy(&o.stdout).trim(),"model":v.model,"fingerprint":v.fingerprint}),
            )
        }
    }
}
fn expand_shorthand(args: &mut Vec<OsString>) {
    let mut index = 1;
    while let Some(arg) = args.get(index) {
        let word = arg.to_string_lossy();
        if word == "--python" {
            index += 2;
            continue;
        }
        if word == "--json" || word.starts_with("--python=") {
            index += 1;
            continue;
        }
        if !word.starts_with('-')
            && !matches!(
                word.as_ref(),
                "play" | "render" | "plan" | "voices" | "doctor" | "help"
            )
        {
            args.insert(index, "render".into())
        }
        break;
    }
}
fn main() -> ExitCode {
    playback::mark_start();
    let mut args: Vec<OsString> = std::env::args_os().collect();
    expand_shorthand(&mut args);
    let wants_json = args.iter().any(|arg| arg == "--json");
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(e) if wants_json && e.use_stderr() => {
            println!(
                "{}",
                json!({"version":1,"status":"error","error":e.to_string()})
            );
            return ExitCode::from(2);
        }
        Err(e) => e.exit(),
    };
    let machine = cli.json;
    match execute(cli) {
        Ok(value) => {
            if machine {
                println!("{value}")
            } else {
                print_human(&value)
            }
            if matches!(
                value["status"].as_str(),
                Some("partial" | "error" | "failed")
            ) {
                ExitCode::from(3)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(err) => {
            if machine {
                println!(
                    "{}",
                    json!({"version":1,"status":"error","error":format!("{err:#}")})
                )
            } else {
                eprintln!("md-audio: {err:#}")
            };
            ExitCode::from(2)
        }
    }
}
fn print_human(v: &Value) {
    if let Some(voices) = v.get("voices").and_then(Value::as_object) {
        if voices.is_empty() {
            println!("Register a voice with md-audio voices add piper:my-voice --model PATH")
        }
        for (name, voice) in voices {
            let default = if v["default"].as_str() == Some(name) {
                "  (default)"
            } else {
                ""
            };
            println!(
                "{name}  {}{default}",
                voice["language"].as_str().unwrap_or("")
            );
        }
        return;
    }
    if let Some(rows) = v
        .get("documents")
        .or_else(|| v.get("files"))
        .and_then(Value::as_array)
    {
        for r in rows {
            println!(
                "{}  {}",
                r.get("output")
                    .or_else(|| r.get("source"))
                    .and_then(Value::as_str)
                    .unwrap_or("?"),
                r.get("error")
                    .and_then(Value::as_str)
                    .map(String::from)
                    .unwrap_or_else(|| r
                        .get("chunks")
                        .and_then(Value::as_u64)
                        .map(|n| format!("{n} chunks"))
                        .unwrap_or_else(|| r
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("ok")
                            .into()))
            );
            if let Some(w) = r.get("warnings").and_then(Value::as_array) {
                for item in w {
                    eprintln!("  {}", item.as_str().unwrap_or(""))
                }
            }
            if let Some(chunks) = r["narration"].as_array() {
                for chunk in chunks {
                    println!("  {}", chunk["text"].as_str().unwrap_or(""))
                }
            }
        }
        if let Some(t) = v["first_speech_ms"].as_f64() {
            println!("First speech {:.2} s", t / 1000.0)
        }
        if let Some(s) = v["combined"]["output"].as_str() {
            println!("{s}")
        }
        if let Some(s) = v["manifest"].as_str() {
            println!("Manifest {s}")
        }
        if let Some(errors) = v["errors"].as_array() {
            for e in errors {
                if let Some(s) = e.as_str() {
                    eprintln!("md-audio: {s}")
                }
            }
        }
    } else {
        println!("{}", serde_json::to_string_pretty(v).unwrap_or_default())
    }
}
