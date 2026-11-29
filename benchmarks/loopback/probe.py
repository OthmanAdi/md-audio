"""Windows only. Install SoundCard==0.4.6 and numpy into the probe interpreter.
Run with --cli target/release/md-audio.exe --voice piper:lessac (or kokoro:af_heart).
The synthesis worker inherits the CLI's normal Python environment.
"""
import argparse
import ctypes
import json
from pathlib import Path
import subprocess
import tempfile
import time
import wave

import numpy as np
import soundcard as sc
from soundcard.mediafoundation import _com, _ffi

RATE = 48000
TEXT = "A copper kettle whistles.\n\nAcross the square, a bicycle bell answers."


def counter_seconds():
    kernel = ctypes.windll.kernel32
    count, frequency = ctypes.c_longlong(), ctypes.c_longlong()
    if not kernel.QueryPerformanceFrequency(ctypes.byref(frequency)):
        raise OSError("QueryPerformanceFrequency failed")
    if not kernel.QueryPerformanceCounter(ctypes.byref(count)):
        raise OSError("QueryPerformanceCounter failed")
    return count.value / frequency.value


def read_packet(recorder):
    # SoundCard's public record() drops GetBuffer's packet timestamp.
    client = recorder._ppCaptureClient[0]
    data, size, flags = (_ffi.new(t) for t in ("BYTE**", "UINT32*", "DWORD*"))
    stamp = _ffi.new("UINT64*")
    _com.check_error(client[0].lpVtbl.GetBuffer(client, data, size, flags, _ffi.NULL, stamp))
    try:
        n = size[0]
        if flags[0] & 2:
            audio = np.zeros(n)
        else:
            raw = _ffi.buffer(data[0], n * 2 * 4)
            audio = np.frombuffer(raw, dtype=np.float32).reshape(n, 2).mean(axis=1)
        return (stamp[0] / 1e7, audio, flags[0])
    finally:
        recorder._capture_release(size[0])


def reference(path):
    with wave.open(str(path)) as wav:
        assert wav.getsampwidth() == 2 and wav.getnchannels() == 1
        rate = wav.getframerate()
        raw = np.frombuffer(wav.readframes(wav.getnframes()), dtype="<i2")
    return np.interp(np.arange(round(len(raw)*RATE/rate))*rate/RATE, np.arange(len(raw)), raw)


def align(signal, clip):
    # Search all full-overlap locations, normalized for endpoint gain.
    n = len(clip)
    clip = clip - clip.mean()
    fft_size = 1 << (len(signal) + n - 1).bit_length()
    dot = np.fft.irfft(np.fft.rfft(signal, fft_size) *
                       np.fft.rfft(clip, fft_size).conj())[:len(signal)-n+1]
    energy = np.r_[0.0, np.cumsum(signal * signal)]
    sums = np.r_[0.0, np.cumsum(signal)]
    var = energy[n:] - energy[:-n] - (sums[n:] - sums[:-n])**2 / n
    den = np.linalg.norm(clip) * np.sqrt(np.maximum(0, var))
    corr = np.divide(dot, den, out=np.zeros_like(dot), where=den > den.max()*1e-5)
    best = int(np.argmax(corr))
    return best, round(float(corr[best]), 5)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--cli", type=Path, required=True)
    ap.add_argument("--voice", required=True)
    args = ap.parse_args()
    speaker = sc.default_speaker()
    mic = sc.get_microphone(speaker.id, include_loopback=True)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        note = root / "speech.md"
        note.write_text(TEXT, encoding="utf-8")
        command = [str(args.cli.resolve()), "play", str(note), "--voice", args.voice,
                   "--out-dir", str(root/"out"), "--cache-dir", str(root/"cache"), "--json"]
        packets = []
        with mic.recorder(samplerate=RATE, channels=2, blocksize=4800) as rec:
            period_ms = rec.deviceperiod[0]*1000
            start = counter_seconds()
            with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
                end = None
                while end is None or time.perf_counter() < end:
                    if counter_seconds() - start > 120:
                        proc.kill()
                        raise TimeoutError("CLI exceeded 120 seconds")
                    if rec._capture_available_frames():
                        packets.append(read_packet(rec))
                    else:
                        time.sleep(0.001)
                    if end is None and proc.poll() is not None:
                        end = time.perf_counter() + 0.25
                stdout, stderr = proc.communicate()
                if proc.returncode:
                    raise RuntimeError((stdout + stderr).decode(errors="replace"))
        result = json.loads(stdout)
        ref = reference(root/"out"/"speech.wav")
        if not packets:
            raise RuntimeError("Endpoint delivered no loopback packets")
        pos = [round((ts-start)*RATE) for ts, _, _ in packets]
        signal = np.zeros(max(i+len(p[1]) for i,p in zip(pos,packets)) + RATE)
        for i, (_, data, flag) in zip(pos,packets):
            if i + len(data) > 0:
                signal[max(i,0):i+len(data)] = data[max(-i,0):]
        # Separately align opening and closing voiced windows to reveal inserted gaps.
        active = np.flatnonzero(np.abs(ref) >= 64)
        begin, end = int(active[0]), int(active[-1]) + 1
        width = min(RATE//2, (end-begin)//3)
        first, c1 = align(signal,ref[begin:begin+width])
        last, c2 = align(signal,ref[end-width:end])
        invalid = sum(bool(flags & 4) for _, _, flags in packets)
        found = min(c1,c2) > 0.75 and invalid == 0
        print(json.dumps(dict(voice=args.voice,endpoint=speaker.name,
            fixture=TEXT, fresh_cache=True, synthesis_calls=result.get("synthesis_calls"),
            sample_rate=RATE, endpoint_period_ms=period_ms,
            packet_frames_median=int(np.median([len(p[1]) for p in packets])),
            invalid_timestamp_packets=invalid,
            discontinuities_after_first=sum(bool(p[2]&1) for p in packets[1:]),
            cli_cursor_ms=result["first_speech_ms"],
            matched_endpoint_onset_from_before_process_creation_ms=round(first*1000/RATE,2),
            opening_correlation=c1, closing_correlation=c2,
            end_minus_start_alignment_drift_ms=round((last-first-(end-width-begin))*1000/RATE,2),
            passed=found),indent=2))
        return int(not found)


if __name__ == "__main__":
    raise SystemExit(main())
