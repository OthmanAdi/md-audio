"""Measure real md-audio processes and write JSON evidence after every sample."""

import argparse
import hashlib
import json
import os
import platform
from pathlib import Path
import statistics
import subprocess
import tempfile
import threading
import time
import wave

import psutil


VOICES = ("piper:lessac", "kokoro:af_heart")
NOTE = "Please open the file and save your work."
LECTURE = """# Reading a batch report

Start by checking how many documents the program found. A missing document can mean that the
path was wrong or that the file type was excluded. Compare the displayed list with the folder
you intended to render before you start a long run.

## Review the audio

Play the first chapter and listen for a clear opening. Then check a paragraph with numbers,
abbreviations, and technical names. A report can confirm that the file exists and that its
duration is plausible. Listening can reveal pronunciation and pauses that a file check misses.

## Revise one section

Change one paragraph and run the same command again. Keep the existing cache directory so the
program can reuse unaffected sections. Read the result to find the changed file. When there is
a combined version, check the chapter boundaries after the edit.

## Share the result

Choose the files that your listeners actually need. A course with several sessions may work
better as individual chapters than as one continuous recording. Include the chapter names in
the same order as the recording so that a listener can find the right section.
"""
TOPICS = (
    "browser", "cache", "document", "editor", "file", "folder", "lesson", "manifest",
    "model", "network", "notebook", "output", "parser", "path", "pipeline", "project",
    "receipt", "recording", "renderer", "report", "runtime", "script", "section",
    "speaker", "terminal", "transcript", "voice", "volume", "window", "workspace",
)


def prepare_fixtures(root):
    notes = root / "notes"
    notes.mkdir(parents=True)
    (root / "note.md").write_text(NOTE + "\n", encoding="utf-8")
    (root / "lecture.md").write_text(LECTURE, encoding="utf-8")
    for index, topic in enumerate(TOPICS, start=1):
        (notes / f"{index:02d}-{topic}.md").write_text(
            f"Open the {topic} and check the first entry.\n", encoding="utf-8"
        )
    return {"note": root / "note.md", "lecture": root / "lecture.md", "batch": notes}


def wav_duration(path):
    with wave.open(str(path), "rb") as wav:
        frames = wav.getnframes()
        if frames <= 0 or len(wav.readframes(frames)) != frames * wav.getsampwidth() * wav.getnchannels():
            raise ValueError(f"Invalid PCM length in {path}")
        return frames / wav.getframerate()


def measured_run(command, timeout, environment=None):
    started = time.perf_counter()
    process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=environment)
    parent = psutil.Process(process.pid)
    stop = threading.Event()
    peak = 0

    def sample_memory():
        nonlocal peak
        while not stop.is_set():
            try:
                family = [parent, *parent.children(recursive=True)]
            except psutil.NoSuchProcess:
                return
            rss = 0
            for member in family:
                try:
                    rss += member.memory_info().rss
                except (psutil.NoSuchProcess, psutil.AccessDenied):
                    pass
            peak = max(peak, rss)
            stop.wait(0.02)

    sampler = threading.Thread(target=sample_memory)
    sampler.start()
    timed_out = False
    try:
        stdout, stderr = process.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        timed_out = True
        for child in reversed(parent.children(recursive=True)):
            try:
                child.kill()
            except psutil.NoSuchProcess:
                pass
        process.kill()
        stdout, stderr = process.communicate()
    finally:
        wall = time.perf_counter() - started
        stop.set()
        sampler.join()
    report = None
    output = stdout.decode("utf-8", errors="replace").strip()
    try:
        report = json.loads(output)
    except json.JSONDecodeError:
        pass
    return {
        "wall_s": wall,
        "sampled_peak_rss_bytes": peak,
        "exit_code": process.returncode,
        "timed_out": timed_out,
        "report": report,
        "stderr": stderr.decode("utf-8", errors="replace").strip(),
        **({"stdout": output} if output and report is None else {}),
    }


def invoke(args, subcommand, source, voice, cache, out, fresh_worker):
    environment = os.environ.copy()
    environment.pop("MD_AUDIO_BENCH_FRESH_WORKER", None)
    if fresh_worker:
        environment["MD_AUDIO_BENCH_FRESH_WORKER"] = "1"
    return measured_run([
        str(args.cli), subcommand, str(source), "--voice", voice,
        "--cache-dir", str(cache), "--out-dir", str(out), "--json",
    ], args.timeout, environment)


def sample(args, voice, workload, source, condition, run_dir, cache):
    action = "play" if workload == "play" else "render"
    fresh_worker = condition == "fresh_worker_per_document"
    call = invoke(args, action, source, voice, cache, run_dir, fresh_worker)
    expected = len(TOPICS) if workload == "batch" else 1
    wav_paths = list(run_dir.rglob("*.wav"))
    failures = int(call["exit_code"] != 0 or call["timed_out"])
    wall = call["wall_s"]
    duration = None
    pcm_error = None
    if wav_paths:
        try:
            duration = sum(map(wav_duration, wav_paths))
        except (OSError, ValueError, wave.Error) as error:
            pcm_error = str(error)
    report = call["report"] if isinstance(call["report"], dict) else {}
    if report.get("status") != "ok":
        failures += 1
    synthesis_calls = report.get("synthesis_calls", 0)
    cache_hits = report.get("cache_hits", 0)
    if condition == "primed_cache" and (synthesis_calls != 0 or cache_hits == 0):
        failures += 1
    if condition != "primed_cache" and synthesis_calls == 0:
        failures += 1
    worker_starts = report.get("benchmark_worker_starts")
    if args.worker_lifetime_gate:
        expected_workers = expected if fresh_worker else int(condition != "primed_cache")
        if worker_starts != expected_workers:
            failures += 1
    first_wav = report.get("first_wav_ms")
    first_speech = report.get("first_speech_ms") if action == "play" else None
    if len(wav_paths) != expected or pcm_error or duration is None:
        failures += 1
    if action == "play" and not isinstance(first_speech, (int, float)):
        failures += 1
    return {
        "voice": voice,
        "workload": workload,
        "condition": condition,
        "wall_s": wall,
        "sampled_peak_rss_bytes": call["sampled_peak_rss_bytes"],
        "audio_s": duration,
        "real_time_factor": wall / duration if duration else None,
        "first_speech_ms": first_speech,
        "first_wav_ms": first_wav,
        "synthesis_calls": synthesis_calls,
        "benchmark_worker_starts": worker_starts,
        "cache_hits": cache_hits,
        "wav_count": len(wav_paths),
        "failures": failures,
        "wav_error": pcm_error,
        "call": call,
    }


def summarize(rows):
    metrics = ("wall_s", "sampled_peak_rss_bytes", "audio_s", "real_time_factor", "first_speech_ms", "first_wav_ms")
    grouped = {}
    for row in rows:
        key = (row["voice"], row["workload"], row["condition"])
        grouped.setdefault(key, []).append(row)
    result = []
    for (voice, workload, condition), group in grouped.items():
        entry = {
            "voice": voice,
            "workload": workload,
            "condition": condition,
            "attempts": len(group),
            "failed_attempts": sum(row["failures"] > 0 for row in group),
        }
        for metric in metrics:
            values = [row[metric] for row in group if not row["failures"] and row[metric] is not None]
            if values:
                entry[metric] = {"median": statistics.median(values), "min": min(values), "max": max(values)}
        result.append(entry)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", required=True, type=Path)
    parser.add_argument("--results", required=True, type=Path)
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--timeout", type=float, default=120, help="Per-process seconds")
    parser.add_argument("--voice", choices=VOICES, action="append")
    parser.add_argument("--workload", choices=("play", "note", "lecture", "batch"), action="append")
    parser.add_argument("--worker-lifetime-gate", action="store_true", help="Compare worker reuse to fresh workers using a bench-adapters feature build")
    args = parser.parse_args()
    args.cli = args.cli.resolve(strict=True)
    args.results = args.results.resolve()
    if args.repeats < 1:
        parser.error("--repeats must be positive")
    if args.worker_lifetime_gate and args.workload not in (None, ["batch"]):
        parser.error("--worker-lifetime-gate requires the batch workload")
    workloads = ["batch"] if args.worker_lifetime_gate else args.workload or ["note", "lecture", "batch"]
    with tempfile.TemporaryDirectory(prefix="md-audio-benchmark-") as temp:
        root = Path(temp)
        fixtures = prepare_fixtures(root / "fixtures")
        fixtures["play"] = fixtures["note"]
        rows = []
        with args.cli.open("rb") as exe:
            cli_sha256 = hashlib.file_digest(exe, "sha256").hexdigest()
        metadata = {
            "platform": platform.platform(),
            "python": platform.python_version(),
            "logical_cpus": psutil.cpu_count(),
            "physical_cpus": psutil.cpu_count(logical=False),
            "memory_sample_interval_ms": 20,
            "cli": str(args.cli),
            "cli_sha256": cli_sha256,
            "onnx_threads": os.environ.get("MD_AUDIO_ONNX_THREADS"),
        }
        for voice_index, voice in enumerate(args.voice or VOICES):
            for workload in workloads:
                base = root / f"{voice_index}-{workload}"
                for repeat in range(args.repeats):
                    cache = base / f"cache-{repeat}"
                    conditions = ["cold_cache", "primed_cache"]
                    if args.worker_lifetime_gate:
                        conditions.append("fresh_worker_per_document")
                    for condition in conditions:
                        active_cache = base / f"fresh-cache-{repeat}" if condition == "fresh_worker_per_document" else cache
                        row = sample(
                            args, voice, workload, fixtures[workload], condition,
                            base / f"{repeat}-{condition}", active_cache,
                        )
                        row["repeat"] = repeat + 1
                        rows.append(row)
                        args.results.parent.mkdir(parents=True, exist_ok=True)
                        pending = args.results.with_suffix(args.results.suffix + ".tmp")
                        pending.write_text(json.dumps({"metadata": metadata, "samples": rows, "summary": summarize(rows)}, indent=2), encoding="utf-8")
                        pending.replace(args.results)
                        if args.worker_lifetime_gate and row["benchmark_worker_starts"] is None:
                            raise RuntimeError("Rebuild the CLI with --features bench-adapters for this benchmark.")
                        print(voice, workload, condition, repeat + 1, f"{row['wall_s']:.3f}s",
                              f"first_speech_ms={row['first_speech_ms']}",
                              f"failures={row['failures']}", flush=True)
    with args.cli.open("rb") as exe:
        if hashlib.file_digest(exe, "sha256").hexdigest() != cli_sha256:
            raise RuntimeError("The executable changed during the benchmark; discard mixed-version results.")
    return int(any(row["failures"] for row in rows))


if __name__ == "__main__":
    raise SystemExit(main())
