# Verify Windows playback

Run from the repository root on Windows, with the release binary built and each voice registered. Use an isolated Python environment containing `SoundCard==0.4.6` and NumPy. The probe reads the default speaker loopback endpoint. It places a two-paragraph input, an empty cache and the resulting WAV in a temporary directory.

```powershell
python benchmarks/loopback/probe.py --cli target/release/md-audio.exe --voice piper:lessac
python benchmarks/loopback/probe.py --cli target/release/md-audio.exe --voice kokoro:af_heart
```

The parent takes a Windows performance-counter timestamp just before process creation. Capture uses WASAPI packet timestamps in the same clock domain. Each run compares opening and closing half-second windows in the saved WAV against the recorded endpoint waveform, including alignment of the first sample reaching magnitude 64 in signed 16-bit PCM. A high correlation at each end establishes that both portions reached the endpoint. The reference is a render from the same playback invocation. The digital measurement excludes speaker electronics, acoustic travel and the listener. The CLI cursor has a later start origin at Rust program entry. Timestamp precision depends on the driver and its audio period. Reported decimal places permit recalculation.

Positive end-minus-start alignment drift indicates that the closing phrase reached the endpoint later than its position in the WAV predicts. The identity check passes independently of drift. The initial Kokoro run contained a roughly two-second gap between phrases. In the tested implementation the renderer waits for each new paragraph's synthesis before it can queue that paragraph. A cache miss that takes longer than the prior queued audio can interrupt live playback.

The original two JSON receipts used the release binary before the eight-second producer queue cap and subsequent runtime tuning. They are one waveform check per voice. Use the main benchmark for repeated timing comparisons.
