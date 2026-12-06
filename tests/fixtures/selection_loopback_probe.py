"""Verify a synthetic selection against the render endpoint without saving audio.

Run with the selection fixture open and the normal companion closed. After
READY, drag the fixture's first line. Only a fixed synthetic string is spoken;
loopback samples and the actual generated PCM are held in memory and discarded.
"""
import json
import threading
import time

import numpy as np
import soundcard as sc

from companion import speech
from companion.selection import WindowsSelectionWatcher


TEXT = "The blue comet crossed the quiet sky."
RATE = 48000


def main():
    actual_pcm = []
    captured = []
    capture_ready = threading.Event()
    capture_stop = threading.Event()
    voice_ready = threading.Event()
    finished = threading.Event()
    spoken = threading.Event()
    errors = []
    original_player = speech._WaveOut

    class ObservedPlayer(original_player):
        def write(self, pcm, canceled):
            super().write(pcm, canceled)
            if not canceled.is_set():
                actual_pcm.append((self.rate, bytes(pcm)))

    speech._WaveOut = ObservedPlayer

    def status(event, detail):
        if event == "ready":
            voice_ready.set()
        elif event == "finished":
            finished.set()
        elif event == "error":
            errors.append(detail)
            finished.set()

    service = speech.SpeechService(status)
    _, voices = speech.read_voice_registry()
    voice = voices["piper:lessac"]
    service.warm("piper:lessac", voice)
    if not voice_ready.wait(15):
        raise RuntimeError("The local voice failed to warm")

    def record_output():
        try:
            speaker = sc.default_speaker()
            loopback = sc.get_microphone(speaker.id, include_loopback=True)
            with loopback.recorder(samplerate=RATE, channels=2, blocksize=4800) as recorder:
                capture_ready.set()
                while not capture_stop.is_set():
                    captured.append(recorder.record(numframes=4800).mean(axis=1))
        except Exception as error:
            errors.append(type(error).__name__)
            capture_ready.set()

    recording = threading.Thread(target=record_output, daemon=True)
    recording.start()
    if not capture_ready.wait(10) or errors:
        raise RuntimeError("Could not capture the default audio output")

    def selected(text):
        if text.strip() == TEXT:
            spoken.set()
            service.speak(text, "piper:lessac", voice)

    watcher = WindowsSelectionWatcher(selected, errors.append)
    watcher.start()
    print("READY: select the synthetic first line", flush=True)
    deadline = time.monotonic() + 40
    while not finished.is_set() and time.monotonic() < deadline:
        watcher.poll()
        time.sleep(0.025)
    if finished.is_set():
        time.sleep(0.3)
    watcher.close()
    service.close()
    capture_stop.set()
    recording.join(timeout=3)
    if errors:
        raise RuntimeError("The playback or capture reported an error: " + ", ".join(errors))
    if not spoken.is_set() or not finished.is_set() or not actual_pcm or not captured:
        raise RuntimeError("The synthetic selection did not complete through the audio device")

    native_rate = actual_pcm[0][0]
    raw = np.frombuffer(b"".join(pcm for _, pcm in actual_pcm), dtype="<i2").astype(np.float32)
    ref = np.interp(np.arange(round(len(raw) * RATE / native_rate)) * native_rate / RATE,
                    np.arange(len(raw)), raw)
    active = np.flatnonzero(np.abs(ref) >= 64)
    clip = ref[int(active[0]):int(active[0]) + RATE // 2]
    clip -= clip.mean()
    signal = np.concatenate(captured).astype(np.float32)
    n = len(clip)
    fft_size = 1 << (len(signal) + n - 1).bit_length()
    energy = np.r_[0.0, np.cumsum(signal.astype(np.float64) ** 2)]
    sums = np.r_[0.0, np.cumsum(signal.astype(np.float64))]
    variance = energy[n:] - energy[:-n] - (sums[n:] - sums[:-n]) ** 2 / n
    denominator = np.linalg.norm(clip) * np.sqrt(np.maximum(0, variance))
    def peak(reference):
        dot = np.fft.irfft(np.fft.rfft(signal, fft_size) * np.fft.rfft(reference, fft_size).conj())[:len(signal)-n+1]
        correlations = np.divide(dot, denominator, out=np.zeros_like(dot), where=denominator > 1e-8)
        return float(np.max(correlations))

    maximum = peak(clip)
    control = peak(clip[::-1])
    # Other applications may already be playing: compare the actual generated
    # PCM with a reversed-audio control, without stopping any other process.
    result = {"synthetic_selection_received": True, "actual_audio_correlation": round(maximum, 4),
              "reversed_audio_control": round(control, 4),
              "passed": maximum > 0.35 and maximum > control * 2.5}
    print(json.dumps(result), flush=True)
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
