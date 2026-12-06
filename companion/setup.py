"""Install the Windows companion for the current user."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import urllib.request
import uuid

from .speech import read_voice_registry


ROOT = Path(__file__).resolve().parents[1]
PACKAGE = Path(__file__).resolve().parent
VOICE_SOURCE = ("https://huggingface.co/rhasspy/piper-voices/resolve/"
                "441d4acfc479677c7f0ea54f722b39ad58f3fb70/en/en_US/lessac/medium/")
MODEL = "en_US-lessac-medium.onnx"
VOICE_FILES = {
    MODEL: "5efe09e69902187827af646e1a6e9d269dee769f9877d17b16b1b46eeaaf019f",
    MODEL + ".json": "efe19c417bed055f2d69908248c6ba650fa135bc868b0e6abb3da181dab690a0",
}

MAKE_SHORTCUT = r"""
$ErrorActionPreference = 'Stop'
$programs = [Environment]::GetFolderPath('Programs')
$target = Join-Path $programs 'md-audio Orca speech.lnk'
$temporary = Join-Path $programs ('md-audio-' + [Guid]::NewGuid().ToString('N') + '.lnk')
$backup = $temporary + '.bak'
try {
    $shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut($temporary)
    $shortcut.TargetPath = $env:MD_AUDIO_SETUP_PYTHONW
    $shortcut.Arguments = '-E -B -m companion.app'
    $shortcut.WorkingDirectory = $env:MD_AUDIO_SETUP_DIRECTORY
    $shortcut.IconLocation = (Join-Path $env:MD_AUDIO_SETUP_DIRECTORY 'companion\orca-speech.ico') + ',0'
    $shortcut.Description = 'Read selected Orca terminal text aloud'
    $shortcut.Save()
    if ([System.IO.File]::Exists($target)) {
        [System.IO.File]::Replace($temporary, $target, $backup)
    } else {
        [System.IO.File]::Move($temporary, $target)
    }
} finally {
    if ([System.IO.File]::Exists($temporary)) {
        [System.IO.File]::Delete($temporary)
    }
    if ([System.IO.File]::Exists($backup)) {
        [System.IO.File]::Delete($backup)
    }
}
"""


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def get_model_file(directory, name, expected):
    path = directory / name
    if path.is_file() and digest(path) == expected:
        return path
    print(f"Downloading {name}…", flush=True)
    with tempfile.NamedTemporaryFile(dir=directory, delete=False) as file:
        staged = Path(file.name)
    try:
        request = urllib.request.Request(VOICE_SOURCE + name, headers={"User-Agent": "md-audio-orca-setup/1"})
        with urllib.request.urlopen(request, timeout=60) as response, staged.open("wb") as file:
            shutil.copyfileobj(response, file)
        if digest(staged) != expected:
            raise RuntimeError(f"The download checksum did not match for {name}.")
        staged.replace(path)
    finally:
        staged.unlink(missing_ok=True)
    return path


def setup_default_voice(install):
    directory = install / "voices"
    directory.mkdir(parents=True, exist_ok=True)
    paths = {name: get_model_file(directory, name, checksum) for name, checksum in VOICE_FILES.items()}
    record = {
        "version": 1,
        "default": "piper:lessac",
        "voices": {
            "piper:lessac": {
                "engine": "piper", "model": str(paths[MODEL]), "config": str(paths[MODEL + ".json"]),
                "speaker": "", "language": "en-US",
            }
        },
    }
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=install, delete=False) as file:
        json.dump(record, file, indent=2)
        staged = Path(file.name)
    try:
        staged.replace(install / "voices.json")
    finally:
        staged.unlink(missing_ok=True)


def supports_gui(python):
    return python.is_file() and python.with_name("pythonw.exe").is_file() and subprocess.run(
        [str(python), "-I", "-B", "-c", "import tkinter"], capture_output=True
    ).returncode == 0


def select_runtime(install):
    legacy = install.parent / "python-path.txt"
    if legacy.is_file():
        existing = Path(legacy.read_text(encoding="utf-8-sig").strip())
        if supports_gui(existing) and subprocess.run(
            [str(existing), "-E", "-B", "-c", "import piper"], capture_output=True
        ).returncode == 0:
            return existing
    private = install / "runtime" / "Scripts" / "python.exe"
    if not supports_gui(private):
        subprocess.run([sys.executable, "-I", "-m", "venv", str(private.parents[1])], check=True)
    return private


def install_companion(install, *, shortcut, launch):
    python = select_runtime(install)
    _, voices = read_voice_registry(include_companion=False)
    # Existing voice registrations and their runtime belong to md-audio.
    # A clean install instead gets one voice and a dedicated Python environment.
    private_runtime = python == install / "runtime" / "Scripts" / "python.exe"
    if private_runtime:
        subprocess.run(
            [str(python), "-I", "-m", "pip", "--isolated", "install", "--disable-pip-version-check",
             "--only-binary=:all:", "--index-url", "https://pypi.org/simple", "-r", str(ROOT / "requirements.txt")],
            check=True,
        )
    if not voices or private_runtime:
        setup_default_voice(install)

    version = install / "versions" / uuid.uuid4().hex
    version.mkdir(parents=True)
    (version / "companion").mkdir()
    for name in ("__init__.py", "app.py", "selection.py", "speech.py"):
        shutil.copyfile(PACKAGE / name, version / "companion" / name)
    shutil.copyfile(ROOT / "assets" / "orca-speech.ico", version / "companion" / "orca-speech.ico")
    if private_runtime:
        (version / "companion" / "use-starter-voice").touch()
    pythonw = python.with_name("pythonw.exe")
    if shortcut:
        environment = dict(os.environ, MD_AUDIO_SETUP_PYTHONW=str(pythonw), MD_AUDIO_SETUP_DIRECTORY=str(version))
        subprocess.run(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", MAKE_SHORTCUT],
                       env=environment, check=True)
    print(f"Installed md-audio Orca speech in {version}", flush=True)
    if shortcut:
        print("Open md-audio Orca speech from the Start menu.", flush=True)
    if launch:
        subprocess.Popen([str(pythonw), "-E", "-B", "-m", "companion.app"], cwd=version)
    return python, version


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--no-shortcut", action="store_true", help="Install without a Start menu entry")
    parser.add_argument("--no-launch", action="store_true", help="Install without opening the companion")
    options = parser.parse_args()
    if sys.platform != "win32":
        parser.exit(1, "This app requires Windows.\n")
    install = Path(os.environ["LOCALAPPDATA"]) / "md-audio" / "orca-companion"
    try:
        install_companion(install, shortcut=not options.no_shortcut, launch=not options.no_launch)
    except (OSError, RuntimeError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Setup could not finish: {error}\n")


if __name__ == "__main__":
    main()
