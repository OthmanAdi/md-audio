<img src="assets/orca-speech.png" width="64" height="64" align="left" alt="">

# md-audio

Hear Markdown drafts and Orca terminal replies with voices that run on your device.

[Open the free browser reader](https://othmanadi.github.io/md-audio/) · [Get Orca speech for Windows](https://github.com/OthmanAdi/md-audio/releases/tag/orca-speech-v1.0.0) · [MIT license](LICENSE)

## Read a selection in Orca on Windows

Drag over a paragraph in an Orca terminal and release to hear it. Use it to listen to an agent's plan or status update while you keep working. **Ctrl+Alt+S** stops the current reading. **Ctrl+Alt+P** pauses or resumes listening.

1. [Download the Windows x64 ZIP](https://github.com/OthmanAdi/md-audio/releases/download/orca-speech-v1.0.0/md-audio-orca-speech-windows-x64.zip) and extract all files.
2. Run **Install-Orca-Speech.cmd**. On a fresh machine, it sets up a local English voice.
3. In Orca, enable **Settings → Terminal → Copy on select**, then drag over text in a terminal.

[Setup, voices, and troubleshooting](companion/README.md)

## First listen

**In your browser:** open a Markdown file and press **Play** to hear Heart. Select **Save WAV** once the recording is ready. On first use the browser downloads the voice and a roughly 92 MB speech model. Your document and generated audio stay on your device. A recent browser with WebAssembly SIMD and audio output is required. Model downloads require internet access.

Download the [Windows desktop installer](https://github.com/OthmanAdi/md-audio/releases/latest/download/md-audio-desktop-windows-x64-setup.exe) or the [standalone Windows CLI](https://github.com/OthmanAdi/md-audio/releases/latest/download/md-audio.exe). Both run on Windows x64 and use Python for local speech. The [release notes](https://github.com/OthmanAdi/md-audio/releases/latest) include setup steps and SHA-256 checksums.

Once a voice is configured, listen to a Markdown file or preview and render a folder:

```powershell
md-audio play talk.md --voice piper:lessac
md-audio plan lessons --recursive
md-audio render lessons --recursive --voice piper:lessac --out-dir audio --combine course.wav
```

`play` also writes a WAV. A bare input path renders a WAV without playback.

## Listen to the samples

*At midnight, the last train carried one passenger and a blue bicycle.*

| Piper · Lessac | Kokoro · Heart |
| --- | --- |
| [Play the WAV · 4.04 s](samples/lessac.wav) | [Play the WAV · 4.10 s](samples/heart.wav) |

*Um Mitternacht saß im letzten Zug ein einziger Fahrgast. Neben ihm stand ein blaues Fahrrad.*

| Piper · Thorsten | Piper · Kerstin |
| --- | --- |
| [WAV anhören · 4,77 s](samples/thorsten.wav) | [WAV anhören · 5,55 s](samples/kerstin.wav) |

The cover plots the two English recordings on the same time axis. Each row has its own vertical scale. [English source](samples/night-train-en.txt) · [German source](samples/night-train-de.txt)

## Time to first speech

On a Ryzen AI Max+ 395 running Windows 11, we played one short note five times per condition. Each trial started a new CLI process. The Windows output cursor recorded when the first speech signal reached the device.

| Voice | Empty speech cache | Same note, cached |
| --- | ---: | ---: |
| Piper · Lessac | 3.29 s | 0.39 s |
| Kokoro · Heart | 7.48 s | 0.41 s |

These are medians. Windows kept its normal filesystem cache. An independent WASAPI loopback check matched both recordings to the audio delivered to the output endpoint. A cold two-paragraph Kokoro run had a roughly two-second gap before its second paragraph. [Workloads, ranges and reproduction](benchmarks/README.md)

## Install from source on Windows

Install Rust and Python, clone or copy this source tree, then run in PowerShell:

```powershell
.\scripts\install.ps1
```

The installer builds a release executable and installs it under `%LOCALAPPDATA%\md-audio`. It creates a Python virtual environment there and installs Piper. It adds that directory to your user PATH once; open a new terminal to use `md-audio` by name. Pass `-NoPath` to leave PATH unchanged. A compatible voice model and its matching JSON configuration are separate downloads.

To install the optional Kokoro runtime in the virtual environment, use `.\scripts\install.ps1 -WithKokoro`. To use a Python installation that already has Piper and Kokoro, pass its executable explicitly:

```powershell
.\scripts\install.ps1 -UseExistingPython -WithKokoro -Python 'C:\path\to\python.exe'
```

For Kokoro, supply its model and voices files separately and register them with an alias, for example:

```powershell
md-audio voices add kokoro:af_heart --model D:\voices\kokoro-v1.0.onnx --config D:\voices\voices-v1.0.bin --speaker af_heart --language en-us
md-audio play talk.md --voice kokoro:af_heart
```

The installer checks the required engine imports and records the interpreter in `python-path.txt` next to the executable. `-Force` replaces an existing executable. `MD_AUDIO_PYTHON` or `--python` can select an interpreter at runtime. Install dependencies only from sources you trust, and check the separate licenses for the engine and voice models before redistribution.

## Desktop listening desk

![The md-audio listening desk on Windows.](assets/desktop-preview.png)

To build the Windows desktop app from source, install Node.js as well as Rust and Python, then run:

```powershell
.\scripts\install.ps1 -WithDesktop -WithKokoro
```

The installer places the desktop app beside the CLI and creates an **md-audio** Start menu shortcut. Use `-NoShortcut` to omit it. The app uses the same configured voices as the CLI. Open the listening desk, choose a Markdown file or folder, select a voice, and press Play. A finished recording can be saved as WAV. Folder selection offers an option to include subfolders.

## Configure a voice

```powershell
md-audio voices add piper:lessac --model 'D:\voices\en_US-lessac-medium.onnx'
md-audio voices default piper:lessac
md-audio voices list
md-audio doctor --voice piper:lessac
```

The matching model JSON is normally next to the ONNX file. Use `--config PATH` when it is elsewhere; `--speaker ID` and `--language LANG` supply voice metadata where needed. A voice pack must be compatible with the installed Piper runtime.

## Use

```powershell
md-audio play talk.md
md-audio render talk.md --voice piper:lessac --out-dir audio
md-audio plan lessons --recursive --json
md-audio render lessons --recursive --voice piper:lessac --out-dir audio --combine course.wav --json
```

The folder workflow produces one WAV per selected document. `--combine` additionally assembles a WAV in the requested chapter order; a relative combined path is resolved under the output directory, or the input root when no output directory is given. `--cache-dir DIR` selects a cache location. `--overwrite` permits replacing existing outputs, and `--partial` allows a combined result if some documents fail. Inspect the plan before rendering a large folder.

For a specific chapter sequence, pass `--order chapters.json`. The JSON file is an array of relative Markdown paths and must list every selected document exactly once:

```json
["intro.md", "part-1/lesson.md"]
```

Use `--pronunciations profile.json` to apply a versioned set of literal spoken replacements without changing the source. For example:

```json
{"version": 1, "name": "lecture-de", "replacements": [{"from": "API", "to": "A P I"}]}
```

Use `plan --show-text` when you explicitly want the spoken chunks in the plan; the plan excludes spoken text by default. JSON output is intended for automation; progress and diagnostics are written separately. Use `md-audio --help` and each command's `--help` for the available options. Markdown is treated as input data; review the plan for skipped content before relying on it as a complete reading.

The Piper samples use Lessac medium, Thorsten high and Kerstin low. The Kokoro sample uses the v1.0 quantized model with `af_heart`. [Piper voice documentation](https://github.com/OHF-Voice/piper1-gpl/blob/main/docs/VOICES.md) · [Kokoro ONNX](https://github.com/thewh1teagle/kokoro-onnx)

## Run the browser reader locally

With Node.js 24 installed, run `npm ci` and `npm run dev` from `web/`. Open the local URL Vite prints. `npm test` checks Markdown narration and `npm run build` creates the static site in `web/dist/`. The public deployment uses GitHub Pages. Speech runs in a local browser worker and needs no API key, database, or hosted inference account.

## License

Original md-audio code is available under the [MIT License](LICENSE), copyright © 2026 Ahmad Othman Ammar Adi. Third-party libraries, fonts, engines and voice models retain their own licenses. [Kokoro model card](https://huggingface.co/hexgrad/Kokoro-82M)

