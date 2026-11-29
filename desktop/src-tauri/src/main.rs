#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod windows_job;

use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs, io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{Arc, Mutex},
};
use tauri::{ipc::Response, Manager, State, WindowEvent};
use tempfile::TempDir;
use windows_job::Job;

type BridgeResult<T> = Result<T, String>;

struct Engine {
    cli: PathBuf,
    python: Option<OsString>,
    shared: Arc<Mutex<Session>>,
}

#[derive(Default)]
struct Session {
    running: Option<Arc<RenderJob>>,
    last: Option<RenderOutput>,
}

struct RenderJob {
    process: Job,
    phase: Mutex<JobPhase>,
}

enum JobPhase {
    Queued,
    Running,
    Canceled,
}

struct RenderOutput {
    paths: HashSet<PathBuf>,
    _temporary: Option<TempDir>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenderRequest {
    input: PathBuf,
    voice: Option<String>,
    out_dir: Option<PathBuf>,
    recursive: bool,
    combine: Option<PathBuf>,
}

#[tauri::command]
async fn source_info(path: PathBuf) -> BridgeResult<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let metadata =
            fs::metadata(&path).map_err(|err| error("Could not read the source", err))?;
        Ok(json!({ "folder": metadata.is_dir() }))
    })
    .await
    .map_err(|err| error("Source inspection failed", err))?
}

impl Engine {
    fn command(&self) -> Command {
        let mut command = Command::new(&self.cli);
        command
            .arg("--json")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(windows_job::SPAWN_FLAGS);

        if let Some(python) = &self.python {
            command.arg("--python").arg(python);
        }
        command
    }
}

fn error(context: &str, err: impl std::fmt::Display) -> String {
    format!("{context}: {err}")
}

fn spawn_cli(mut command: Command, job: &Job) -> BridgeResult<Child> {
    let mut child = command
        .spawn()
        .map_err(|err| error("Could not start md-audio", err))?;
    if let Err(err) = job.attach_and_start(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error("Could not start the managed CLI process", err));
    }
    Ok(child)
}

fn read_result(child: Child) -> BridgeResult<Value> {
    let Output {
        stdout,
        stderr,
        status,
    } = child
        .wait_with_output()
        .map_err(|err| error("Could not read md-audio result", err))?;
    serde_json::from_slice(&stdout).map_err(|err| {
        let detail = String::from_utf8_lossy(&stderr);
        format!(
            "md-audio returned {status} without a JSON result ({err}). {}",
            detail.trim()
        )
    })
}

async fn query(command: Command) -> BridgeResult<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let job = Job::new().map_err(|err| error("Could not create a CLI process group", err))?;
        read_result(spawn_cli(command, &job)?)
    })
    .await
    .map_err(|err| error("CLI task failed", err))?
}

#[tauri::command]
async fn inspect_inputs(
    input: PathBuf,
    recursive: bool,
    engine: State<'_, Engine>,
) -> BridgeResult<Value> {
    let mut command = engine.command();
    command.arg("plan");
    if recursive {
        command.arg("--recursive");
    }
    command.arg("--").arg(input);
    query(command).await
}

#[tauri::command]
async fn list_voices(engine: State<'_, Engine>) -> BridgeResult<Value> {
    let mut command = engine.command();
    command.args(["voices", "list"]);
    query(command).await
}

#[tauri::command]
async fn set_default_voice(alias: String, engine: State<'_, Engine>) -> BridgeResult<Value> {
    let mut command = engine.command();
    command.args(["voices", "default", "--", &alias]);
    query(command).await
}

#[tauri::command]
async fn add_voice(
    alias: String,
    model: PathBuf,
    config: Option<PathBuf>,
    speaker: Option<String>,
    language: Option<String>,
    engine: State<'_, Engine>,
) -> BridgeResult<Value> {
    let mut command = engine.command();
    command.args(["voices", "add", "--validate", "--default-if-unset"]);
    command.arg("--model").arg(model);
    if let Some(config) = config {
        command.arg("--config").arg(config);
    }
    if let Some(speaker) = speaker {
        command.arg("--speaker").arg(speaker);
    }
    if let Some(language) = language {
        command.arg("--language").arg(language);
    }
    command.arg("--").arg(alias);
    query(command).await
}

#[tauri::command]
async fn render_audio(request: RenderRequest, engine: State<'_, Engine>) -> BridgeResult<Value> {
    run_audio(request, &engine, "render").await
}

#[tauri::command]
async fn play_audio(request: RenderRequest, engine: State<'_, Engine>) -> BridgeResult<Value> {
    run_audio(request, &engine, "play").await
}

async fn run_audio(request: RenderRequest, engine: &Engine, mode: &str) -> BridgeResult<Value> {
    let temporary = request
        .out_dir
        .is_none()
        .then(|| {
            tempfile::Builder::new()
                .prefix("md-audio-listen-")
                .tempdir()
        })
        .transpose()
        .map_err(|err| error("Could not create a listening folder", err))?;
    let output_dir = request
        .out_dir
        .as_deref()
        .or(temporary.as_ref().map(TempDir::path));
    let mut command = engine.command();
    command.arg(mode);
    if let Some(output_dir) = output_dir {
        command.arg("--out-dir").arg(output_dir);
    }
    if request.recursive {
        command.arg("--recursive");
    }
    if let Some(voice) = request.voice {
        command.arg("--voice").arg(voice);
    }
    if let Some(combine) = request.combine {
        command.arg("--combine").arg(combine);
    }
    command.arg("--").arg(request.input);

    let shared = Arc::clone(&engine.shared);
    let job = Arc::new(RenderJob {
        process: Job::new().map_err(|err| error("Could not create a render process group", err))?,
        phase: Mutex::new(JobPhase::Queued),
    });
    {
        let mut session = shared
            .lock()
            .map_err(|err| error("Render state is unavailable", err))?;
        if session.running.is_some() {
            return Err("A render is already running.".into());
        }
        session.running = Some(Arc::clone(&job));
    }

    tauri::async_runtime::spawn_blocking(move || {
        let started = {
            let mut phase = job
                .phase
                .lock()
                .map_err(|err| error("Render state is unavailable", err))?;
            match *phase {
                JobPhase::Canceled => None,
                _ => {
                    let child = spawn_cli(command, &job.process);
                    if child.is_ok() {
                        *phase = JobPhase::Running;
                    }
                    Some(child)
                }
            }
        };
        let result = started.map(|child| child.and_then(read_result));
        let mut session = shared
            .lock()
            .map_err(|err| error("Render state is unavailable", err))?;
        if session
            .running
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &job))
        {
            session.running = None;
        }
        let phase = job
            .phase
            .lock()
            .map_err(|err| error("Render state is unavailable", err))?;
        let result = match result {
            Some(result) if !matches!(*phase, JobPhase::Canceled) => result,
            _ => return Ok(json!({ "version": 1, "status": "canceled" })),
        };
        if let Ok(value) = &result {
            let files = value["documents"].as_array().into_iter().flatten();
            let paths = files
                .chain(std::iter::once(&value["combined"]))
                .filter(|entry| entry["status"] == "ok")
                .filter_map(|entry| entry["output"].as_str())
                .map(PathBuf::from)
                .collect::<HashSet<_>>();
            session.last = (!paths.is_empty()).then(|| RenderOutput {
                paths,
                _temporary: temporary,
            });
        }
        result
    })
    .await
    .map_err(|err| error("Render task failed", err))?
}

fn cancel(engine: &Engine) -> BridgeResult<bool> {
    let session = engine
        .shared
        .lock()
        .map_err(|err| error("Render state is unavailable", err))?;
    let Some(job) = &session.running else {
        return Ok(false);
    };
    let mut phase = job
        .phase
        .lock()
        .map_err(|err| error("Render state is unavailable", err))?;
    if matches!(*phase, JobPhase::Running) {
        job.process
            .cancel()
            .map_err(|err| error("Could not cancel md-audio", err))?;
    }
    *phase = JobPhase::Canceled;
    Ok(true)
}

#[tauri::command]
fn cancel_render(engine: State<'_, Engine>) -> BridgeResult<bool> {
    cancel(&engine)
}

fn approved_path(session: &Session, path: &Path) -> BridgeResult<()> {
    if session
        .last
        .as_ref()
        .is_some_and(|last| last.paths.contains(path))
    {
        Ok(())
    } else {
        Err("Choose a WAV from the current audio result.".into())
    }
}

#[tauri::command]
async fn read_audio(path: PathBuf, engine: State<'_, Engine>) -> BridgeResult<Response> {
    let shared = Arc::clone(&engine.shared);
    tauri::async_runtime::spawn_blocking(move || {
        let session = shared
            .lock()
            .map_err(|err| error("Audio state is unavailable", err))?;
        approved_path(&session, &path)?;
        fs::read(path)
            .map(Response::new)
            .map_err(|err| error("Could not open rendered audio", err))
    })
    .await
    .map_err(|err| error("Audio read failed", err))?
}

#[tauri::command]
async fn save_audio(
    path: PathBuf,
    destination: PathBuf,
    engine: State<'_, Engine>,
) -> BridgeResult<()> {
    let shared = Arc::clone(&engine.shared);
    tauri::async_runtime::spawn_blocking(move || {
        let session = shared
            .lock()
            .map_err(|err| error("Audio state is unavailable", err))?;
        approved_path(&session, &path)?;
        if !destination.is_absolute() {
            return Err("Choose an absolute destination for the WAV.".into());
        }
        let parent = destination
            .parent()
            .ok_or("Choose an absolute destination for the WAV.")?;
        let mut source =
            fs::File::open(&path).map_err(|err| error("Could not open rendered audio", err))?;
        let mut staged = tempfile::NamedTempFile::new_in(parent)
            .map_err(|err| error("Could not open the destination folder", err))?;
        io::copy(&mut source, &mut staged).map_err(|err| error("Could not write WAV", err))?;
        staged
            .persist_noclobber(&destination)
            .map_err(|err| error("Could not save WAV", err.error))?;
        Ok(())
    })
    .await
    .map_err(|err| error("Audio save failed", err))?
}

fn engine() -> BridgeResult<Engine> {
    let exe = std::env::current_exe().map_err(|err| error("Could not locate md-audio", err))?;
    let cli = exe.with_file_name("md-audio.exe");
    #[cfg(debug_assertions)]
    let cli = if cli.is_file() {
        cli
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("binaries")
            .join(format!("md-audio-{}.exe", env!("MD_AUDIO_BUILD_TARGET")))
    };

    let python = {
        let mut args = std::env::args_os().skip(1);
        let explicit = args.find(|arg| arg == "--python").and_then(|_| args.next());
        explicit.or_else(|| {
            if std::env::var_os("MD_AUDIO_PYTHON").is_some()
                || cli.with_file_name("python-path.txt").is_file()
            {
                return None;
            }
            let installed = PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
                .join("md-audio")
                .join("python-path.txt");
            fs::read_to_string(installed)
                .ok()
                .map(|text| text.trim_start_matches('\u{feff}').trim().to_owned())
                .filter(|text| !text.is_empty())
                .map(OsString::from)
        })
    };
    Ok(Engine {
        cli,
        python,
        shared: Arc::default(),
    })
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(engine().expect("locate desktop runtime"))
        .on_window_event(|window, event| {
            if matches!(event, WindowEvent::CloseRequested { .. }) {
                let _ = cancel(&window.state::<Engine>());
            }
        })
        .invoke_handler(tauri::generate_handler![
            source_info,
            inspect_inputs,
            list_voices,
            set_default_voice,
            add_voice,
            render_audio,
            play_audio,
            cancel_render,
            read_audio,
            save_audio
        ])
        .run(tauri::generate_context!())
        .expect("run md-audio desktop");
}
