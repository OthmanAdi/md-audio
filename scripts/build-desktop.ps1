param(
    [switch]$PrepareOnly,
    [switch]$Dev,
    [switch]$NoBundle
)
$ErrorActionPreference = 'Stop'
if ($PrepareOnly -and ($Dev -or $NoBundle)) {
    throw '-PrepareOnly stages the CLI without running Tauri. Use it on its own.'
}
if ($Dev -and $NoBundle) {
    throw '-NoBundle only applies to a release build.'
}

$root = Split-Path -Parent $PSScriptRoot
$desktop = Join-Path $root 'desktop'
$hostLine = & rustc -vV | Select-String '^host: '
if ($LASTEXITCODE -ne 0 -or -not $hostLine) { throw 'Could not identify the Rust host.' }
$triple = $hostLine.ToString().Substring(6)
if ($triple -notmatch '-pc-windows-msvc$') { throw "Use a Windows MSVC Rust host to build the desktop app. Found $triple." }

$targetDir = Join-Path $root 'target\desktop-sidecar'
& cargo build --locked --release --target $triple --target-dir $targetDir --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'CLI release build failed.' }
$bins = Join-Path $desktop 'src-tauri\binaries'
New-Item -ItemType Directory -Force $bins | Out-Null
$sidecar = Join-Path $bins "md-audio-$triple.exe"
Copy-Item -LiteralPath (Join-Path $targetDir "$triple\release\md-audio.exe") -Destination $sidecar -Force
if ($PrepareOnly) { Write-Output $sidecar; return }

Push-Location $desktop
try {
    & npm ci
    if ($LASTEXITCODE -ne 0) { throw 'Desktop dependency installation failed.' }
    if ($Dev) {
        & npm run tauri -- dev
    } elseif ($NoBundle) {
        & npm run tauri -- build --no-bundle -- --locked
    } else {
        & npm run tauri -- build -- --locked
    }
    if ($LASTEXITCODE -ne 0) { throw 'Desktop build or launch failed.' }
} finally {
    Pop-Location
}
