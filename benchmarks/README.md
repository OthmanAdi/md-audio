# Windows benchmarks

Run from the repository root with the release executable, registered aliases and Python with psutil installed.

```powershell
python benchmarks/windows.py --cli target/release/md-audio.exe --results benchmarks/windows-results.json
```

The benchmark uses five repetitions by default. It generates a one-sentence note, a spoken walkthrough with headings, and 30 distinct short notes. The default run is silent. Add explicit workload `--workload play` when you want the one-sentence note to play through the default Windows speakers on every sample. The play workload runs independently from the WAV exports. Each cold run has an empty application cache and a fresh CLI process. Windows can retain model files in its filesystem cache. Primed runs use the paired cold run's cache and a fresh output directory. The separate worker-lifetime comparison changes only whether the engine worker survives between documents. Both arms use one CLI process, one discovery and voice preflight, the same source files, the same voice and settings, and an initially empty application cache.

The runner validates real WAV framing and checks the cache counters in each CLI result. JSON keeps individual measurements and summarizes successful attempts. The real-time factor divides wall time by the sum of output durations. Playback wall time includes waiting for Windows to finish the audio. Process-tree working sets are sampled together every 20 ms and may miss transient peaks or count shared pages in multiple processes. The playback onset is the CLI's device-cursor measurement. Additional validation uses the default Windows render endpoint's WASAPI loopback stream.

```powershell
python benchmarks/loopback/probe.py --cli target/release/md-audio.exe --voice piper:lessac
```

The loopback probe additionally requires NumPy and SoundCard. It plays from an empty application cache and matches the opening and closing of the exported WAV to the endpoint's timestamped capture. It prints the matched onsets, waveform correlation and endpoint without saving system audio.

## Worker lifetime comparison

Build the benchmark-only feature to a separate target and run the 30-note comparison.

```powershell
$benchTarget = Join-Path $env:TEMP 'md-audio-bench-adapters-target'
cargo build --locked --release --features bench-adapters --target-dir $benchTarget
python benchmarks/windows.py --cli "$benchTarget/release/md-audio.exe" --results benchmarks/windows-fresh.json --worker-lifetime-gate --timeout 600
```

The runner confirms each trial's worker starts through the instrumented result. A cold running worker starts once, a primed cache starts none, and a fresh worker per document starts 30. The normal build excludes the benchmarking switch and counter.
## Results

See [the sanitized Windows measurements](windows-summary.json) for per-condition medians, ranges, failure counts, executable checksums, model identities, and exact cache counters. These measurements came from a development workstation with normal OS caching and other local activity. The workloads use a small fixed corpus and the results describe those fixtures on this machine.

| Workload | Piper cold | Piper primed | Kokoro cold | Kokoro primed |
| --- | ---: | ---: | ---: | ---: |
| First speech on Windows | 3.289 s | 0.393 s | 7.477 s | 0.405 s |
| Export one note | 4.686 s | 0.404 s | 8.371 s | 0.460 s |
| Export lecture excerpt | 5.668 s | 0.453 s | 90.459 s | 0.542 s |
| Export 30 notes | 8.410 s | 1.094 s | 113.195 s | 0.962 s |

Each cell is the median of five successful runs. The worker-lifetime build ran the same 30-note Piper batch in 6.922 seconds with one worker, 94.398 seconds with one fresh worker per note, and 0.889 seconds from the primed cache. Reuse reduced the median cold wall time by 92.7 percent.

Kokoro rendered the same 30-note folder in a median of 106.865 seconds with one loaded worker, 186.760 seconds with 30 fresh workers, and 0.905 seconds from the primed cache. Worker reuse reduced the median cold wall time by 42.8 percent. All five trials per condition rendered 30 WAVs. Three trials resumed with the same benchmark binary after an interruption.
