"""Local speech for an explicit text selection on Windows."""

import ctypes
import json
import logging
import os
import re
import threading
import time
from collections import OrderedDict, deque
from dataclasses import dataclass, field
from pathlib import Path


def _read_registry(path):
    try:
        registry = json.loads(path.read_text(encoding="utf-8-sig"))
    except FileNotFoundError:
        return None, {}
    except ValueError:
        raise ValueError("The md-audio voice registry is not valid JSON.") from None

    if not isinstance(registry, dict) or registry.get("version") != 1:
        raise ValueError("The md-audio voice registry version is invalid.")
    voices = registry.get("voices")
    if not isinstance(voices, dict) or any(not isinstance(voice, dict) for voice in voices.values()):
        raise ValueError("The md-audio voice registry has invalid voice records.")
    default = registry.get("default")
    if default is not None and not isinstance(default, str):
        raise ValueError("The md-audio default voice alias is invalid.")
    return default, voices


def read_voice_registry(*, include_companion=True, prefer_companion=False):
    """Read registered md-audio voices and the separately installed starter voice."""
    base = os.environ.get("APPDATA") or os.environ.get("XDG_CONFIG_HOME")
    directory = Path(base) if base else Path.home() / ".config"
    default, voices = _read_registry(directory / "md-audio" / "voices.json")
    local = os.environ.get("LOCALAPPDATA")
    if not include_companion or not local:
        return default, voices
    starter, supplied = _read_registry(Path(local) / "md-audio" / "orca-companion" / "voices.json")
    if prefer_companion and starter in supplied:
        return starter, {**voices, **supplied}
    return (default if default in voices else starter), {**supplied, **voices}


def _text_chunks(text, first_limit=260, limit=480):
    """Split on sentence or word boundaries while preserving plain text."""
    text = text.strip()
    start = 0
    chunk_limit = first_limit
    while start < len(text):
        end = min(start + chunk_limit, len(text))
        if end < len(text):
            word_boundary = sentence_boundary = 0
            for match in re.finditer(r"\s+", text[start:end + 1]):
                offset = match.start()
                if offset:
                    word_boundary = start + offset
                    if offset >= chunk_limit // 3 and text[word_boundary - 1] in ".!?。！？":
                        sentence_boundary = word_boundary
            end = sentence_boundary or word_boundary or end
        yield text[start:end]
        start = end
        while start < len(text) and text[start].isspace():
            start += 1
        chunk_limit = limit


class _SpeechError(Exception):
    """An error message safe to display without exposing the selection."""


def _load_model(engine, model, config):
    if not Path(model).is_file() or not Path(config).is_file():
        raise _SpeechError("The selected voice model or configuration file is missing.")
    try:
        if engine == "piper":
            from piper import PiperVoice

            # Piper's debug logger includes raw text and its phoneme logger includes input symbols.
            logging.getLogger("piper.voice").disabled = True
            logging.getLogger("piper.phoneme_ids").disabled = True
            model_dir = Path(model).parent
            metadata = json.loads(Path(config).read_text(encoding="utf-8"))
            if metadata.get("phoneme_type") == "pinyin" and not (model_dir / "g2pW/g2pw.onnx").is_file():
                raise _SpeechError("The selected Piper voice needs locally installed g2pW phonemizer files.")
            return PiperVoice.load(model, config_path=config, download_dir=model_dir)

        from kokoro_onnx import Kokoro

        # Kokoro can enable phoneme logging via LOG_LEVEL.
        logging.getLogger("kokoro_onnx").disabled = True
        return Kokoro(model, config)
    except ImportError:
        raise _SpeechError("The selected speech runtime is unavailable in this Python installation.") from None


def _synthesize(model, voice, text):
    if voice["engine"] == "piper":
        from piper.config import SynthesisConfig

        speaker = voice.get("speaker")
        settings = SynthesisConfig(speaker_id=int(speaker) if speaker else None)
        for chunk in model.synthesize(text, settings):
            if chunk.sample_width != 2 or chunk.sample_channels != 1:
                raise _SpeechError("The selected Piper voice did not produce 16-bit mono audio.")
            yield chunk.sample_rate, chunk.audio_int16_bytes
    else:
        import numpy as np

        for samples, rate in _kokoro_audio(model, voice, text):
            pcm = np.clip(np.asarray(samples) * 32_768, -32_768, 32_767).astype("<i2").tobytes()
            yield rate, pcm


def _kokoro_audio(model, voice, text):
    from kokoro_onnx.config import MAX_PHONEME_LENGTH

    language = voice.get("language") or "en-us"
    speaker = voice.get("speaker") or "af_heart"
    phonemes = model.tokenizer.phonemize(text, language)
    # A short source string can expand beyond Kokoro's context. Keep two slots
    # available for padding and give create() only batches it cannot truncate.
    limit = MAX_PHONEME_LENGTH - 2
    for part in _text_chunks(phonemes, first_limit=limit, limit=limit):
        yield model.create(part, voice=speaker, is_phonemes=True)


class _WaveFormat(ctypes.Structure):
    _pack_ = 1
    _fields_ = [
        ("format_tag", ctypes.c_uint16),
        ("channels", ctypes.c_uint16),
        ("samples_per_second", ctypes.c_uint32),
        ("bytes_per_second", ctypes.c_uint32),
        ("block_align", ctypes.c_uint16),
        ("bits_per_sample", ctypes.c_uint16),
        ("extra_bytes", ctypes.c_uint16),
    ]


class _WaveHeader(ctypes.Structure):
    _fields_ = [
        ("data", ctypes.c_void_p),
        ("length", ctypes.c_uint32),
        ("bytes_recorded", ctypes.c_uint32),
        ("user", ctypes.c_size_t),
        ("flags", ctypes.c_uint32),
        ("loops", ctypes.c_uint32),
        ("next", ctypes.c_void_p),
        ("reserved", ctypes.c_size_t),
    ]


class _WaveOut:
    """A WinMM output handle owned exclusively by one speech request."""

    _DONE = 1
    _KEEP_ALIVE = []

    def __init__(self, rate):
        self.rate = rate
        self._lock = threading.Lock()
        self._handle = ctypes.c_void_p()
        self._buffers = deque()
        self._interrupted = False

        self._winmm = ctypes.WinDLL("winmm.dll")
        uint, pointer = ctypes.c_uint32, ctypes.c_void_p
        self._winmm.waveOutOpen.argtypes = (
            ctypes.POINTER(pointer), uint, ctypes.POINTER(_WaveFormat), ctypes.c_size_t, ctypes.c_size_t, uint
        )
        self._winmm.waveOutOpen.restype = uint
        for name in ("waveOutPrepareHeader", "waveOutWrite", "waveOutUnprepareHeader"):
            function = getattr(self._winmm, name)
            function.argtypes = (pointer, ctypes.POINTER(_WaveHeader), uint)
            function.restype = uint
        for name in ("waveOutReset", "waveOutClose"):
            function = getattr(self._winmm, name)
            function.argtypes = (pointer,)
            function.restype = uint

        # WAVE_MAPPER chooses the default device. No callbacks cross the ctypes boundary.
        format_ = _WaveFormat(1, 1, rate, rate * 2, 2, 16, 0)
        self._check(self._winmm.waveOutOpen(ctypes.byref(self._handle), 0xFFFFFFFF, ctypes.byref(format_),
                                          0, 0, 0), "open the Windows audio device")

    @staticmethod
    def _check(code, action):
        if code:
            raise _SpeechError(f"Could not {action} (Windows audio error {code}).")

    def _unprepare(self, header):
        self._check(self._winmm.waveOutUnprepareHeader(self._handle, ctypes.byref(header),
                                                      ctypes.sizeof(header)), "free an audio buffer")

    def _wait_for_room(self, target, canceled):
        with self._lock:
            duration = sum(header.length for header, _ in self._buffers) / (self.rate * 2)
        deadline = time.monotonic() + duration + 5
        while not canceled.is_set():
            with self._lock:
                while self._buffers and self._buffers[0][0].flags & self._DONE:
                    self._unprepare(self._buffers[0][0])
                    self._buffers.popleft()
                if len(self._buffers) <= target:
                    return
            if time.monotonic() >= deadline:
                raise _SpeechError("The Windows audio device did not finish its playback buffer.")
            canceled.wait(0.015)

    def write(self, pcm, canceled):
        # Keep one item playing and one queued, with at most one more being synthesized.
        self._wait_for_room(1, canceled)
        with self._lock:
            if canceled.is_set():
                return
            buffer = ctypes.create_string_buffer(pcm)
            header = _WaveHeader(ctypes.addressof(buffer), len(pcm))
            self._check(self._winmm.waveOutPrepareHeader(self._handle, ctypes.byref(header),
                                                        ctypes.sizeof(header)), "prepare an audio buffer")
            self._buffers.append((header, buffer))
            self._check(self._winmm.waveOutWrite(self._handle, ctypes.byref(header),
                                                ctypes.sizeof(header)), "play speech")

    def finish(self, canceled):
        self._wait_for_room(0, canceled)

    def interrupt(self):
        with self._lock:
            if self._handle and self._buffers and not self._interrupted:
                self._check(self._winmm.waveOutReset(self._handle), "stop speech")
                self._interrupted = True

    def close(self):
        with self._lock:
            if not self._handle:
                return
            try:
                if self._buffers and not self._interrupted:
                    self._check(self._winmm.waveOutReset(self._handle), "stop speech")
                while self._buffers:
                    self._unprepare(self._buffers[0][0])
                    self._buffers.popleft()
                self._check(self._winmm.waveOutClose(self._handle), "close the Windows audio device")
            except _SpeechError:
                # A failed driver cleanup must not free memory still held by the driver.
                self._KEEP_ALIVE.append(self)
                raise
            self._handle = ctypes.c_void_p()


@dataclass
class _Request:
    text: str | None
    alias: str
    voice: dict
    canceled: threading.Event = field(default_factory=threading.Event)


class SpeechService:
    """Play one selection at a time and notify a thread-safe status callback."""

    def __init__(self, on_status):
        self._on_status = on_status
        self._condition = threading.Condition()
        self._closed = False
        self._pending = None
        self._active = None
        self._player = None
        self._models = OrderedDict()
        self._thread = threading.Thread(target=self._run, name="md-audio-speech", daemon=True)
        self._thread.start()

    def speak(self, text, alias, voice_dict):
        """Queue selected text, replacing any earlier queued or playing request."""
        with self._condition:
            if self._closed:
                return
            self._cancel_locked()
            self._pending = _Request(text, alias, dict(voice_dict))
            self._condition.notify()

    def warm(self, alias, voice_dict):
        """Queue a voice model load at lower priority than selected text."""
        with self._condition:
            if self._closed or (self._pending is not None and self._pending.text is not None):
                return
            if self._active is not None and self._active.text is None:
                self._active.canceled.set()
            self._pending = _Request(None, alias, dict(voice_dict))
            self._condition.notify()

    def stop(self):
        """Cancel pending synthesis and stop this service's playback."""
        with self._condition:
            if self._closed:
                return
            self._cancel_locked(report_stop=True)

    def close(self):
        """Cancel output and release the worker when its current engine call returns."""
        with self._condition:
            self._closed = True
            self._cancel_locked()
            self._condition.notify()
        if threading.current_thread() is not self._thread:
            self._thread.join(timeout=1)

    def _cancel_locked(self, report_stop=False):
        self._pending = None
        if self._active is not None:
            self._active.canceled.set()
        try:
            if self._player is not None:
                self._player.interrupt()
        except _SpeechError as error:
            if report_stop:
                self._emit("error", str(error))
        else:
            if report_stop:
                self._emit("stopped", "Reading stopped.")

    def _emit(self, event, detail):
        try:
            self._on_status(event, detail)
        except Exception:
            # A failing observer must not break playback or the worker loop.
            pass

    def _report(self, request, event, detail):
        with self._condition:
            if not self._closed and not request.canceled.is_set():
                self._emit(event, detail)

    def _model_for(self, request):
        voice = request.voice
        engine = voice.get("engine") or request.alias.partition(":")[0]
        if engine not in ("piper", "kokoro"):
            raise _SpeechError("The selected voice does not use Piper or Kokoro.")
        model = voice.get("model")
        config = voice.get("config")
        if not isinstance(model, str) or not model or not isinstance(config, str) or not config:
            raise _SpeechError("The selected voice needs a registered model and configuration file.")
        voice["engine"] = engine
        key = engine, model, config
        if key not in self._models:
            self._report(request, "loading", "Loading the selected local voice.")
            if request.canceled.is_set():
                return None
            try:
                self._models[key] = _load_model(*key)
            except _SpeechError:
                raise
            except Exception:
                raise _SpeechError("Could not load the selected local voice.") from None
            if len(self._models) > 2:
                self._models.popitem(last=False)
        self._models.move_to_end(key)
        return self._models[key]

    def _play(self, request):
        if not request.text.strip():
            raise _SpeechError("No text is selected.")
        model = self._model_for(request)
        if request.canceled.is_set():
            return
        player = None
        try:
            for text in _text_chunks(request.text):
                if request.canceled.is_set():
                    break
                for rate, pcm in _synthesize(model, request.voice, text):
                    if request.canceled.is_set():
                        return
                    if not pcm:
                        continue
                    if player is None:
                        player = _WaveOut(rate)
                        with self._condition:
                            self._player = player
                        player.write(pcm, request.canceled)
                        self._report(request, "speaking", "Reading the selection.")
                    else:
                        if rate != player.rate:
                            raise _SpeechError("The voice changed its audio sample rate during playback.")
                        player.write(pcm, request.canceled)
            if player is not None:
                player.finish(request.canceled)
            elif not request.canceled.is_set():
                raise _SpeechError("The selected voice produced no playable speech.")
        finally:
            if player is not None:
                try:
                    player.close()
                finally:
                    with self._condition:
                        self._player = None

    def _run(self):
        while True:
            with self._condition:
                self._condition.wait_for(lambda: self._closed or self._pending is not None)
                if self._closed:
                    self._models.clear()
                    return
                request = self._pending
                self._pending = None
                self._active = request

            try:
                if request.text is None:
                    self._model_for(request)
                    self._report(request, "ready", "The selected voice is ready.")
                else:
                    self._play(request)
                    self._report(request, "finished", "Reading finished.")
            except _SpeechError as error:
                self._report(request, "error", str(error))
            except Exception:
                detail = ("Could not load the selected local voice." if request.text is None
                          else "Could not synthesize or play the selection.")
                self._report(request, "error", detail)
            finally:
                with self._condition:
                    self._active = None
                del request
