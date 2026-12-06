# md-audio Orca speech

Highlight an agent reply in Orca and hear it while you keep working. You can listen to a long plan, a status update, or just the paragraph you want to review.

## Install on Windows

1. [Download the Windows x64 ZIP](https://github.com/OthmanAdi/md-audio/releases/download/orca-speech-v1.0.0/md-audio-orca-speech-windows-x64.zip) and extract all files to a folder.
2. Double-click **Install-Orca-Speech.cmd** and wait for **md-audio · Orca speech** to open. On a fresh machine, setup downloads a private Python runtime, Piper, and a starter English voice. The first install needs internet access and may take a few minutes. No account or admin rights are required.
3. In Orca, turn on **Settings → Terminal → Copy on select**. Focus the terminal, then drag over a sentence and release.

You can minimize the companion while it runs. Reopen it from the Start menu under **md-audio Orca speech**. It uses any voices already configured through md-audio if the existing runtime is available. The included starter setup uses Piper Lessac (US English).

| Action | Shortcut |
|---|---|
| Stop the current reading | **Ctrl+Alt+S** |
| Pause or resume reading new selections | **Ctrl+Alt+P** |

Both controls are also in the companion window. A new selection interrupts the previous reading. If Windows has reserved one of the shortcuts, the companion tells you which one.

## If it stays quiet

- Check that the companion is open, it says **Ready**, and **Copy on select** is enabled in Orca.
- Focus Orca with a click, then drag across the text. If the same range was already selected, click to clear it and try again. In mouse-aware terminal apps, Orca supports **Shift+drag** to select text.
- Check the Windows output device and choose an available voice that matches the text. Longer passages and some voices take more time to start.

## How it works

This is an independent companion for Orca on Windows x64. It reads a fresh clipboard update from the foreground Orca process after a mouse drag. Orca's clipboard cannot distinguish a terminal selection from another write by the same Orca process during that gesture. The selection behavior was tested with Orca 1.4.292. Keyboard selection and double-click alone do not start playback.

The companion generates speech on your computer and keeps its working audio in memory. Orca's copy behavior still follows your Windows clipboard history and sync settings. Once installed, reading works offline.

To update, close the companion and run the new ZIP's installer. To remove it, close the companion, remove its Start menu shortcut, then remove the folder at `%LOCALAPPDATA%\md-audio\orca-companion`.

The project code is [MIT licensed](https://github.com/OthmanAdi/md-audio/blob/main/LICENSE). The installer downloads separate upstream components with their own terms, including [Python Build Standalone](https://github.com/astral-sh/python-build-standalone), [Piper](https://github.com/OHF-Voice/piper1-gpl), and the [Lessac voice](https://huggingface.co/rhasspy/piper-voices/blob/441d4acfc479677c7f0ea54f722b39ad58f3fb70/en/en_US/lessac/medium/MODEL_CARD).
