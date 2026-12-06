"""Small Windows control window for Orca selected-text speech."""
import ctypes
from ctypes import wintypes
from pathlib import Path
import queue
import sys
import tkinter as tk
from tkinter import messagebox, ttk

from .selection import WindowsSelectionWatcher
from .speech import SpeechService, read_voice_registry


class SingleInstance:
    def __init__(self, name="Local\\md-audio-orca-speech"):
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel.CreateMutexW.argtypes = [ctypes.c_void_p, wintypes.BOOL, wintypes.LPCWSTR]
        kernel.CreateMutexW.restype = wintypes.HANDLE
        kernel.CloseHandle.argtypes = [wintypes.HANDLE]
        kernel.CloseHandle.restype = wintypes.BOOL
        self.kernel = kernel
        self.handle = kernel.CreateMutexW(None, False, name)
        if not self.handle:
            raise OSError("Could not start the companion's single-instance check.")
        self.already_running = ctypes.get_last_error() == 183  # ERROR_ALREADY_EXISTS

    def close(self):
        if self.handle:
            self.kernel.CloseHandle(self.handle)
            self.handle = None


class Companion:
    def __init__(self, root):
        self.root = root
        self.root.title("md-audio · Orca speech")
        icon = Path(__file__).with_name("orca-speech.ico")
        if icon.is_file():
            self.root.iconbitmap(str(icon))
        self.root.minsize(420, 350)
        self.root.configure(bg="#f7f4ed")
        self.root.protocol("WM_DELETE_WINDOW", self.close)
        self.statuses = queue.SimpleQueue()
        self.voice_records = {}
        self.is_listening = True
        self.closed = False
        self.voice = tk.StringVar()
        self.status = tk.StringVar(value="Starting…")
        self.shortcut_info = tk.StringVar(value="Stop: Ctrl+Alt+S    Pause / resume: Ctrl+Alt+P")

        self._build_window()
        self.speech = SpeechService(lambda event, detail: self.statuses.put((event, detail)))
        self.watcher = None
        try:
            self.watcher = WindowsSelectionWatcher(self._read_selection, self._watcher_error, self._shortcut)
            self.watcher.start()
            if self.watcher.unavailable_shortcuts:
                self.shortcut_info.set("Unavailable: " + ", ".join(self.watcher.unavailable_shortcuts) + ". Use the buttons.")
        except RuntimeError as error:
            if self.watcher:
                self.watcher.close()
                self.watcher = None
            self.is_listening = False
            self.pause_button.configure(state="disabled")
            self.status.set(str(error))

        self._load_voices()
        self.root.after(25, self._tick)

    def _build_window(self):
        bg = "#f7f4ed"
        ink = "#292821"
        muted = "#635f53"
        paper = "#fffcf5"
        self.root.option_add("*Font", "{Segoe UI} 10")
        style = ttk.Style(self.root)
        style.configure("Voice.TCombobox", padding=4)

        frame = tk.Frame(self.root, bg=bg, padx=24, pady=20)
        frame.pack(fill="both", expand=True)
        tk.Label(frame, text="md-audio", font=("Segoe UI", 11, "bold"), fg="#a04c29", bg=bg).pack(anchor="w")
        tk.Label(frame, text="Select to listen", font=("Georgia", 24), fg=ink, bg=bg).pack(anchor="w", pady=(6, 2))
        tk.Label(frame, text="In Orca, drag across text and release the mouse.", fg=muted, bg=bg,
                 justify="left", wraplength=410).pack(anchor="w", pady=(0, 15))

        panel = tk.Frame(frame, bg=paper, highlightbackground="#d2cdbf", highlightthickness=1, padx=15, pady=13)
        panel.pack(fill="x")
        tk.Label(panel, text="VOICE", font=("Segoe UI", 9, "bold"), fg=muted, bg=paper).pack(anchor="w")
        self.voice_box = ttk.Combobox(panel, textvariable=self.voice, state="readonly", style="Voice.TCombobox")
        self.voice_box.pack(fill="x", pady=(5, 12))
        self.voice_box.bind("<<ComboboxSelected>>", self._voice_changed)

        self.status_label = tk.Label(panel, textvariable=self.status, fg=ink, bg=paper,
                                     justify="left", anchor="w", wraplength=390)
        self.status_label.pack(fill="x", pady=(0, 12))
        buttons = tk.Frame(panel, bg=paper)
        buttons.pack(fill="x")
        self.pause_button = tk.Button(buttons, text="Pause listening", command=self.toggle_listening,
                                      bg="#6a553e", fg="white", activebackground="#544330",
                                      activeforeground="white", relief="flat", padx=12, pady=7, cursor="hand2")
        self.pause_button.pack(side="left", padx=(0, 8))
        self.stop_button = tk.Button(buttons, text="Stop audio", command=self.stop_audio,
                                     bg="#e7e2d6", fg=ink, activebackground="#d8d1c2", relief="flat",
                                     padx=12, pady=7, cursor="hand2")
        self.stop_button.pack(side="left")
        tk.Label(frame, textvariable=self.shortcut_info, fg=ink, bg=bg,
                 justify="left", wraplength=410).pack(anchor="w", pady=(10, 0))
        tk.Label(frame, text="Leave this window running. Orca’s Copy on select must be on.\n"
                             "Speech is generated locally.", fg=muted, bg=bg,
                 justify="left", wraplength=410).pack(anchor="w", pady=(12, 0))
        self.root.bind("<Escape>", lambda _event: self.stop_audio())

    def _load_voices(self):
        try:
            default, self.voice_records = read_voice_registry(
                prefer_companion=Path(__file__).with_name("use-starter-voice").exists()
            )
        except ValueError as error:
            self.voice_records = {}
            self.status.set(str(error))
            if self.watcher:
                self.watcher.set_enabled(False)
            self.is_listening = False
            self.pause_button.configure(state="disabled")
            return
        except OSError:
            self.voice_records = {}
            self.status.set("Cannot read the md-audio voice settings. Check the file and reopen this window.")
            if self.watcher:
                self.watcher.set_enabled(False)
            self.is_listening = False
            self.pause_button.configure(state="disabled")
            return
        aliases = sorted(self.voice_records)
        self.voice_box["values"] = aliases
        if not aliases:
            self.voice_box.configure(state="disabled")
            self.status.set("No md-audio voices found. Configure a voice, then reopen this window.")
            if self.watcher:
                self.watcher.set_enabled(False)
            self.is_listening = False
            self.pause_button.configure(state="disabled")
            return
        self.voice.set(default if default in self.voice_records else aliases[0])
        if self.is_listening:
            self.status.set("Ready · waiting for a selection in Orca.")
            self.speech.warm(self.voice.get(), self.voice_records[self.voice.get()])

    def _voice_changed(self, _event=None):
        self.speech.stop()
        if self.is_listening:
            self.status.set("Preparing the selected voice…")
            self.speech.warm(self.voice.get(), self.voice_records[self.voice.get()])

    def _read_selection(self, text):
        alias = self.voice.get()
        if not self.is_listening or alias not in self.voice_records:
            return
        self.status.set("Preparing the selection…")
        self.speech.speak(text, alias, self.voice_records[alias])

    def _watcher_error(self, message):
        self.status.set(message)

    def _shortcut(self, action):
        if action == "stop":
            self.stop_audio()
        elif action == "toggle" and self.voice_records:
            self.toggle_listening()

    def stop_audio(self):
        if self.watcher:
            # A drag can have a clipboard write in flight when Stop is pressed.
            self.watcher.clear_selection()
        self.speech.stop()
        self.status.set("Audio stopped · listening is still on." if self.is_listening else "Listening paused.")

    def toggle_listening(self):
        if not self.watcher:
            return
        self.is_listening = not self.is_listening
        self.watcher.set_enabled(self.is_listening)
        if self.is_listening:
            self.pause_button.configure(text="Pause listening")
            self.status.set("Ready · waiting for a selection in Orca.")
        else:
            self.speech.stop()
            self.pause_button.configure(text="Resume listening")
            self.status.set("Listening paused.")

    def _tick(self):
        if self.closed:
            return
        if self.watcher:
            self.watcher.poll()
        try:
            while True:
                event, detail = self.statuses.get_nowait()
                if event == "error":
                    self.status.set(detail)
                elif not self.is_listening:
                    continue
                elif event == "loading":
                    self.status.set("Loading the local voice…")
                elif event == "speaking":
                    self.status.set("Reading the selection.")
                elif event in ("finished", "ready"):
                    self.status.set("Ready · waiting for a selection in Orca.")
                elif event == "stopped":
                    self.status.set("Audio stopped · listening is still on.")
        except queue.Empty:
            pass
        self.root.after(25, self._tick)

    def close(self):
        if self.closed:
            return
        self.closed = True
        if self.watcher:
            self.watcher.close()
        self.speech.close()
        self.root.destroy()


def main():
    if sys.platform != "win32":
        raise SystemExit("The Orca speech companion currently requires Windows.")
    root = tk.Tk()
    root.withdraw()
    try:
        instance = SingleInstance()
    except OSError as error:
        messagebox.showerror("md-audio · Orca speech", str(error), parent=root)
        root.destroy()
        return
    if instance.already_running:
        messagebox.showinfo("md-audio · Orca speech", "The companion is already running.", parent=root)
        instance.close()
        root.destroy()
        return
    try:
        Companion(root)
        root.deiconify()
        root.mainloop()
    finally:
        instance.close()


if __name__ == "__main__":
    main()
