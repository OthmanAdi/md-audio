@echo off
setlocal
cd /d "%~dp0"
if not defined LOCALAPPDATA goto failed
if not exist "companion\setup.py" (
  echo Extract the entire ZIP before running this file.
  goto failed
)

rem Reuse the interpreter configured by an existing md-audio installation.
set "MD_AUDIO_HOME=%LOCALAPPDATA%\md-audio"
set "MD_AUDIO_PYTHON="
if exist "%MD_AUDIO_HOME%\python-path.txt" set /p MD_AUDIO_PYTHON=<"%MD_AUDIO_HOME%\python-path.txt"
if defined MD_AUDIO_PYTHON if exist "%MD_AUDIO_PYTHON%" (
  "%MD_AUDIO_PYTHON%" -I -c "import sys,tkinter,venv; assert sys.version_info >= (3, 11)" >nul 2>nul
  if not errorlevel 1 goto setup
)

rem A fresh machine gets a private, checksum-verified CPython runtime.
set "MD_AUDIO_RUNTIME=%MD_AUDIO_HOME%\orca-companion\python-3.13.18"
set "MD_AUDIO_PYTHON=%MD_AUDIO_RUNTIME%\python.exe"
if exist "%MD_AUDIO_PYTHON%" goto setup
set "MD_AUDIO_STAGE=%TEMP%\md-audio-orca-%RANDOM%%RANDOM%"
mkdir "%MD_AUDIO_STAGE%" || goto failed
echo Downloading the private Python runtime...
curl.exe -q -fsSL --retry 2 --connect-timeout 15 --max-time 300 -o "%MD_AUDIO_STAGE%\python.tar.gz" "https://github.com/astral-sh/python-build-standalone/releases/download/20261201/cpython-3.13.18%%2B20261201-x86_64-pc-windows-msvc-install_only.tar.gz" || goto failed
powershell.exe -NoProfile -NonInteractive -Command "$ErrorActionPreference='Stop'; $stream=[IO.File]::OpenRead([IO.Path]::Combine($env:MD_AUDIO_STAGE,'python.tar.gz')); $sha=[Security.Cryptography.SHA256]::Create(); try { if ([BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-','') -ne 'f8d22ea1ca7274e0f48910911c0082b5b0562b1dd254d1aafa56887a2b4eee10') { throw 'Python runtime checksum did not match.' } } finally { $stream.Dispose(); $sha.Dispose() }" || goto failed
tar.exe -xzf "%MD_AUDIO_STAGE%\python.tar.gz" -C "%MD_AUDIO_STAGE%" || goto failed
"%MD_AUDIO_STAGE%\python\python.exe" -I -c "import tkinter,venv" || goto failed
if not exist "%MD_AUDIO_HOME%\orca-companion" mkdir "%MD_AUDIO_HOME%\orca-companion" || goto failed
move "%MD_AUDIO_STAGE%\python" "%MD_AUDIO_RUNTIME%" >nul || goto failed
del "%MD_AUDIO_STAGE%\python.tar.gz"
rmdir "%MD_AUDIO_STAGE%"

:setup
"%MD_AUDIO_PYTHON%" -E -B -m companion.setup %*
if errorlevel 1 goto failed
exit /b 0

:failed
echo.
echo md-audio Orca speech setup did not complete.
echo If a download failed, check your connection and run the installer again.
if "%MD_AUDIO_NO_PAUSE%"=="1" exit /b 1
pause
exit /b 1
