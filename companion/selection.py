"""Observe fresh Orca copy-on-select clipboard writes on Windows.

The clipboard does not identify a terminal pane. The gesture, owner and focus
checks reduce accidental reads, but cannot distinguish every Orca clipboard
write from a selection; the companion documents this limitation.
"""
from __future__ import annotations

import ctypes
from ctypes import wintypes
import os
import queue
import sys
import threading
import time


class SelectionGate:
    """Admit one fresh clipboard write following a drag in the same window."""

    def __init__(self, settle_seconds: float = 0.1, timeout_seconds: float = 1.5, drag_size=(4, 4)):
        self.settle_seconds = settle_seconds
        self.timeout_seconds = timeout_seconds
        self.drag_size = drag_size
        self.reset()

    def reset(self):
        self.start = None
        self.pending = None

    def begin(self, window: int, sequence: int, allowed: bool, foreground: int, point):
        self.reset()
        if allowed and window and sequence and foreground == window:
            self.start = (window, sequence, point)

    def end(self, window: int, foreground: int, now: float, point):
        start, self.start = self.start, None
        if (start is None or window != start[0] or foreground != start[0]
                or (abs(point[0] - start[2][0]) < self.drag_size[0]
                    and abs(point[1] - start[2][1]) < self.drag_size[1])):
            self.pending = None
            return
        self.pending = {
            "window": start[0],
            "baseline": start[1],
            "deadline": now + self.timeout_seconds,
            "candidate": None,
            "since": None,
        }

    def observe(self, foreground: int, sequence: int, owner_is_orca: bool, now: float):
        pending = self.pending
        if not pending:
            return None
        if foreground != pending["window"] or now > pending["deadline"]:
            self.reset()
            return None
        if not sequence or sequence == pending["baseline"]:
            return None
        if not owner_is_orca:
            self.reset()
            return None
        if pending["candidate"] is not None and sequence != pending["candidate"]:
            self.reset()
            return None
        if pending["candidate"] is None:
            pending["candidate"] = sequence
            pending["since"] = now
            return None
        if now - pending["since"] >= self.settle_seconds:
            self.reset()
            return sequence
        return None


class WindowsSelectionWatcher:
    """A low-level mouse hook plus bounded, foreground-scoped clipboard read.

    Call poll() from the application thread. close() removes only our hook.
    The callback receives plain text and must not log it.
    """

    MAX_CLIPBOARD_BYTES = 2_000_000

    def __init__(self, on_selection, on_error, on_hotkey=None):
        if sys.platform != "win32":
            raise RuntimeError("The Orca companion currently requires Windows.")
        self.on_selection = on_selection
        self.on_error = on_error
        self.on_hotkey = on_hotkey or (lambda _action: None)
        self.unavailable_shortcuts = []
        self.events = queue.SimpleQueue()
        self.enabled = threading.Event()
        self.enabled.set()
        self._generation = 0
        self.ready = threading.Event()
        self.thread = None
        self.thread_id = 0
        self.hook = None
        self.error = None
        self.user32 = ctypes.WinDLL("user32", use_last_error=True)
        self.kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
        self._bind_api()
        self.gate = SelectionGate(drag_size=(max(1, self.user32.GetSystemMetrics(68)),
                                              max(1, self.user32.GetSystemMetrics(69))))

    def _bind_api(self):
        u, k = self.user32, self.kernel32
        self.hook_type = ctypes.WINFUNCTYPE(ctypes.c_ssize_t, ctypes.c_int, wintypes.WPARAM, wintypes.LPARAM)
        u.SetWindowsHookExW.argtypes = [ctypes.c_int, self.hook_type, wintypes.HINSTANCE, wintypes.DWORD]
        u.SetWindowsHookExW.restype = wintypes.HANDLE
        u.CallNextHookEx.argtypes = [wintypes.HANDLE, ctypes.c_int, wintypes.WPARAM, wintypes.LPARAM]
        u.CallNextHookEx.restype = ctypes.c_ssize_t
        u.UnhookWindowsHookEx.argtypes = [wintypes.HANDLE]
        u.UnhookWindowsHookEx.restype = wintypes.BOOL
        u.WindowFromPoint.argtypes = [wintypes.POINT]
        u.WindowFromPoint.restype = wintypes.HWND
        u.GetAncestor.argtypes = [wintypes.HWND, wintypes.UINT]
        u.GetAncestor.restype = wintypes.HWND
        u.GetForegroundWindow.restype = wintypes.HWND
        u.GetSystemMetrics.argtypes = [ctypes.c_int]
        u.GetSystemMetrics.restype = ctypes.c_int
        u.GetClipboardOwner.restype = wintypes.HWND
        u.GetClipboardSequenceNumber.restype = wintypes.DWORD
        u.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
        u.GetWindowThreadProcessId.restype = wintypes.DWORD
        u.OpenClipboard.argtypes = [wintypes.HWND]
        u.OpenClipboard.restype = wintypes.BOOL
        u.GetClipboardData.argtypes = [wintypes.UINT]
        u.GetClipboardData.restype = wintypes.HANDLE
        u.CloseClipboard.restype = wintypes.BOOL
        u.GetMessageW.argtypes = [ctypes.POINTER(wintypes.MSG), wintypes.HWND, wintypes.UINT, wintypes.UINT]
        u.GetMessageW.restype = ctypes.c_int
        u.PeekMessageW.argtypes = [ctypes.POINTER(wintypes.MSG), wintypes.HWND, wintypes.UINT, wintypes.UINT, wintypes.UINT]
        u.PostThreadMessageW.argtypes = [wintypes.DWORD, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]
        u.PostThreadMessageW.restype = wintypes.BOOL
        u.RegisterHotKey.argtypes = [wintypes.HWND, ctypes.c_int, wintypes.UINT, wintypes.UINT]
        u.RegisterHotKey.restype = wintypes.BOOL
        u.UnregisterHotKey.argtypes = [wintypes.HWND, ctypes.c_int]
        u.UnregisterHotKey.restype = wintypes.BOOL
        k.GetCurrentThreadId.restype = wintypes.DWORD
        k.GetModuleHandleW.argtypes = [wintypes.LPCWSTR]
        k.GetModuleHandleW.restype = wintypes.HMODULE
        k.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
        k.OpenProcess.restype = wintypes.HANDLE
        k.QueryFullProcessImageNameW.argtypes = [wintypes.HANDLE, wintypes.DWORD, wintypes.LPWSTR, ctypes.POINTER(wintypes.DWORD)]
        k.QueryFullProcessImageNameW.restype = wintypes.BOOL
        k.CloseHandle.argtypes = [wintypes.HANDLE]
        k.CloseHandle.restype = wintypes.BOOL
        k.GlobalLock.argtypes = [wintypes.HGLOBAL]
        k.GlobalLock.restype = ctypes.c_void_p
        k.GlobalUnlock.argtypes = [wintypes.HGLOBAL]
        k.GlobalUnlock.restype = wintypes.BOOL
        k.GlobalSize.argtypes = [wintypes.HGLOBAL]
        k.GlobalSize.restype = ctypes.c_size_t

    def _window_pid(self, window):
        if not window:
            return 0
        pid = wintypes.DWORD()
        self.user32.GetWindowThreadProcessId(window, ctypes.byref(pid))
        return pid.value

    def _is_orca(self, window):
        process = self.kernel32.OpenProcess(0x1000, False, self._window_pid(window))  # PROCESS_QUERY_LIMITED_INFORMATION
        if not process:
            return False
        try:
            size = wintypes.DWORD(32768)
            path = ctypes.create_unicode_buffer(size.value)
            if not self.kernel32.QueryFullProcessImageNameW(process, 0, path, ctypes.byref(size)):
                return False
            return os.path.basename(path.value).casefold() == "orca.exe"
        finally:
            self.kernel32.CloseHandle(process)

    def start(self):
        if self.thread is not None:
            return
        self.thread = threading.Thread(target=self._hook_loop, name="orca-selection-hook", daemon=True)
        self.thread.start()
        if not self.ready.wait(3):
            raise RuntimeError("The Windows selection listener did not start.")
        if self.error:
            raise RuntimeError(self.error)

    def _hook_loop(self):
        class MouseInfo(ctypes.Structure):
            _fields_ = [("point", wintypes.POINT), ("mouse_data", wintypes.DWORD),
                        ("flags", wintypes.DWORD), ("time", wintypes.DWORD),
                        ("extra_info", ctypes.c_size_t)]

        self.thread_id = self.kernel32.GetCurrentThreadId()
        message = wintypes.MSG()
        self.user32.PeekMessageW(ctypes.byref(message), None, 0, 0, 0)

        @self.hook_type
        def hook_proc(code, event, data):
            try:
                generation = self._generation
                if code >= 0 and self.enabled.is_set() and event in (0x0201, 0x0202):
                    point = ctypes.cast(data, ctypes.POINTER(MouseInfo)).contents.point
                    window = self.user32.GetAncestor(self.user32.WindowFromPoint(point), 2)  # GA_ROOT
                    position = (point.x, point.y)
                    if event == 0x0201:  # WM_LBUTTONDOWN
                        self.events.put((generation, "down", window, self.user32.GetClipboardSequenceNumber(),
                                         self._is_orca(window), self.user32.GetForegroundWindow(), position))
                    else:
                        self.events.put((generation, "up", window, self.user32.GetForegroundWindow(), time.monotonic(), position))
            except Exception:
                # Never let an exception escape the native hook callback.
                self.events.put((self._generation, "error"))
            return self.user32.CallNextHookEx(self.hook, code, event, data)

        self._hook_proc = hook_proc  # keep the native callback alive
        self.hook = self.user32.SetWindowsHookExW(14, hook_proc, self.kernel32.GetModuleHandleW(None), 0)
        if not self.hook:
            self.error = "Windows could not install the selection listener."
            self.ready.set()
            return
        registered = []
        # MOD_CONTROL | MOD_ALT | MOD_NOREPEAT; these remain active while paused.
        for hotkey_id, key, label in ((1, 0x53, "Ctrl+Alt+S"), (2, 0x50, "Ctrl+Alt+P")):
            if self.user32.RegisterHotKey(None, hotkey_id, 0x4003, key):
                registered.append(hotkey_id)
            else:
                self.unavailable_shortcuts.append(label)
        self.ready.set()
        try:
            while self.user32.GetMessageW(ctypes.byref(message), None, 0, 0) > 0:
                if message.message == 0x0312:  # WM_HOTKEY
                    self.events.put((self._generation, "hotkey", int(message.wParam)))
        finally:
            for hotkey_id in registered:
                self.user32.UnregisterHotKey(None, hotkey_id)
            self.user32.UnhookWindowsHookEx(self.hook)
            self.hook = None

    def set_enabled(self, enabled):
        if enabled:
            self.enabled.set()
        else:
            self.enabled.clear()
        self.clear_selection()

    def clear_selection(self):
        self._generation += 1
        self.gate.reset()

    def poll(self):
        if not self.enabled.is_set():
            self.gate.reset()
        try:
            while True:
                event = self.events.get_nowait()
                if event[1] == "hotkey":
                    action = {1: "stop", 2: "toggle"}.get(event[2])
                    if action:
                        self.on_hotkey(action)
                elif not self.enabled.is_set() or event[0] != self._generation:
                    continue
                elif event[1] == "down":
                    self.gate.begin(event[2], event[3], event[4], event[5], event[6])
                elif event[1] == "up":
                    self.gate.end(event[2], event[3], event[4], event[5])
                else:
                    self.gate.reset()
                    self.on_error("The selection listener encountered an error.")
        except queue.Empty:
            pass
        pending = self.gate.pending
        if not pending:
            return
        window = pending["window"]
        sequence = self.user32.GetClipboardSequenceNumber()
        owner_pid = self._window_pid(self.user32.GetClipboardOwner()) if sequence != pending["baseline"] else 0
        target_pid = self._window_pid(window)
        owner_matches = bool(owner_pid and target_pid and owner_pid == target_pid)
        accepted = self.gate.observe(self.user32.GetForegroundWindow(), sequence, owner_matches, time.monotonic())
        if accepted is None:
            return
        try:
            text = self._read_selection(window, accepted)
            if text and text.strip():
                self.on_selection(text)
        except (OSError, ValueError) as exc:
            self.on_error(str(exc))

    def _read_selection(self, window, sequence):
        u, k = self.user32, self.kernel32
        if u.GetForegroundWindow() != window or u.GetClipboardSequenceNumber() != sequence:
            return None
        owner_pid = self._window_pid(u.GetClipboardOwner())
        if not owner_pid or owner_pid != self._window_pid(window):
            return None
        opened = False
        for _ in range(5):
            if u.OpenClipboard(None):
                opened = True
                break
            time.sleep(0.01)
        if not opened:
            raise OSError("The clipboard was busy; select the text again.")
        try:
            if u.GetClipboardSequenceNumber() != sequence or u.GetForegroundWindow() != window:
                return None
            handle = u.GetClipboardData(13)  # CF_UNICODETEXT
            if not handle:
                return None
            byte_count = k.GlobalSize(handle)
            if byte_count > self.MAX_CLIPBOARD_BYTES:
                raise ValueError("Selection is too large; select a smaller passage.")
            pointer = k.GlobalLock(handle)
            if not pointer:
                raise OSError("Could not read the selected text from the clipboard.")
            try:
                return ctypes.wstring_at(pointer, byte_count // ctypes.sizeof(ctypes.c_wchar)).split("\0", 1)[0]
            finally:
                k.GlobalUnlock(handle)
        finally:
            u.CloseClipboard()

    def close(self):
        self.set_enabled(False)
        if self.thread and self.thread.is_alive() and self.thread_id:
            self.user32.PostThreadMessageW(self.thread_id, 0x0012, 0, 0)  # WM_QUIT
            self.thread.join(timeout=3)
