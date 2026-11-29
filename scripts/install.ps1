param(
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'md-audio'),
    [string]$Python = 'python',
    [switch]$UseExistingPython,
    [switch]$WithKokoro,
    [switch]$WithDesktop,
    [switch]$NoShortcut,
    [switch]$NoPath,
    [switch]$Force
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$InstallDir = [System.IO.Path]::GetFullPath($InstallDir)
$exe = Join-Path $InstallDir 'md-audio.exe'
if ((Test-Path -LiteralPath $exe) -and -not $Force) {
    throw "An installation already exists at $exe. Use -Force to replace the executable."
}
$buildDir = Join-Path $root 'target\install-build'
& cargo build --release --target-dir $buildDir --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'Cargo build failed.' }
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
if ($UseExistingPython) {
    $pythonPath = (& $Python -c 'import sys; print(sys.executable)')
    if ($LASTEXITCODE -ne 0 -or -not $pythonPath) { throw 'Could not locate the selected Python interpreter.' }
} else {
    $venv = Join-Path $InstallDir 'venv'
    if (-not (Test-Path -LiteralPath (Join-Path $venv 'Scripts\python.exe'))) {
        & $Python -m venv $venv
        if ($LASTEXITCODE -ne 0) { throw 'Could not create the Python virtual environment.' }
    }
    $pythonPath = Join-Path $venv 'Scripts\python.exe'
    & $pythonPath -m pip install -r (Join-Path $root 'requirements.txt')
    if ($LASTEXITCODE -ne 0) { throw 'Piper installation failed.' }
    if ($WithKokoro) {
        & $pythonPath -m pip install -r (Join-Path $root 'requirements-kokoro.txt')
        if ($LASTEXITCODE -ne 0) { throw 'Kokoro installation failed.' }
    }
}
& $pythonPath -c 'from piper import PiperVoice; from piper.config import SynthesisConfig'
if ($LASTEXITCODE -ne 0) { throw 'Selected Python does not have a compatible Piper installation.' }
if ($WithKokoro) {
    & $pythonPath -c 'from kokoro_onnx import Kokoro; import soundfile'
    if ($LASTEXITCODE -ne 0) { throw 'Selected Python does not have a compatible Kokoro installation.' }
}
Copy-Item -LiteralPath (Join-Path $buildDir 'release\md-audio.exe') -Destination $exe -Force
[System.IO.File]::WriteAllText((Join-Path $InstallDir 'python-path.txt'), $pythonPath.Trim(), [System.Text.UTF8Encoding]::new($false))
if (-not $NoPath) {
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $entries = @($userPath -split ';' | Where-Object { $_ })
    $exists = $false
    foreach ($entry in $entries) {
        if ($entry.Trim().TrimEnd('\') -ieq $InstallDir.TrimEnd('\')) { $exists = $true; break }
    }
    if (-not $exists) {
        $newPath = (@($entries) + $InstallDir) -join ';'
        [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
        Write-Host "Added $InstallDir to the user PATH. Open a new terminal."
    }
}
if ($WithDesktop) {
    $desktopSource = Join-Path $root 'desktop'
    & (Join-Path $PSScriptRoot 'build-desktop.ps1') -NoBundle
    if ($LASTEXITCODE -ne 0) { throw 'Desktop build failed.' }
    $desktopDir = Join-Path $InstallDir 'desktop'
    New-Item -ItemType Directory -Force -Path $desktopDir | Out-Null
    $desktopExe = Join-Path $desktopDir 'md-audio-desktop.exe'
    Copy-Item -LiteralPath (Join-Path $desktopSource 'src-tauri\target\release\md-audio-desktop.exe') -Destination $desktopExe -Force
    Copy-Item -LiteralPath $exe -Destination (Join-Path $desktopDir 'md-audio.exe') -Force
    Copy-Item -LiteralPath (Join-Path $InstallDir 'python-path.txt') -Destination (Join-Path $desktopDir 'python-path.txt') -Force
    if (-not $NoShortcut) {
        $programs = [Environment]::GetFolderPath('Programs')
        $shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $programs 'md-audio.lnk'))
        $shortcut.TargetPath = $desktopExe
        $shortcut.WorkingDirectory = $desktopDir
        $shortcut.Description = 'md-audio listening desk'
        $shortcut.Save()
        Write-Host 'Created the md-audio Start menu shortcut.'
    }
    Write-Host "Desktop app: $desktopExe"
}
Write-Host "Installed $exe"
Write-Host "Python: $pythonPath"
Write-Host "Run now with: & '$exe' --help"

