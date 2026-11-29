#!/usr/bin/env python3
"""Benchmark complete workbook parsing via `sheets`, in sequential fresh processes.

Reports seconds per decimal MB of compressed input and expanded ZIP content.
Hashing, ZIP inspection, JSON parsing and report writing are outside the timer.
The measured interval includes process startup, parsing and inventory encoding.
"""
import argparse
import hashlib
import json
import os
import platform
import random
import statistics
import subprocess
import time
from pathlib import Path
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
MB = 1_000_000


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def percentile(values, fraction):
    ordered = sorted(values)
    index = (len(ordered) - 1) * fraction
    low = int(index)
    high = min(low + 1, len(ordered) - 1)
    return ordered[low] + (ordered[high] - ordered[low]) * (index - low)


def summarize(records, name):
    selected = [r for r in records if r["measurements"][name]["complete"]]
    if not selected:
        return {"successful_files": 0, "failed_files": len(records)}
    times = [r["measurements"][name]["median_seconds"] for r in selected]
    rates = [t / (r["compressed_bytes"] / MB) for r, t in zip(selected, times)]
    compressed = sum(r["compressed_bytes"] for r in selected)
    expanded = sum(r["expanded_bytes"] for r in selected)
    return {
        "successful_files": len(selected), "failed_files": len(records) - len(selected),
        "compressed_bytes": compressed, "expanded_bytes": expanded,
        "sum_file_median_seconds": sum(times),
        "weighted_seconds_per_compressed_mb": sum(times) / (compressed / MB),
        "weighted_seconds_per_expanded_mb": sum(times) / (expanded / MB),
        "median_file_seconds": statistics.median(times),
        "median_file_seconds_per_compressed_mb": statistics.median(rates),
        "p10_file_seconds_per_compressed_mb": percentile(rates, .1),
        "p90_file_seconds_per_compressed_mb": percentile(rates, .9),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--corpus", type=Path, default=ROOT / "data/corpus")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--repetitions", type=int, default=3)
    parser.add_argument("--timeout", type=float, default=90)
    args = parser.parse_args()
    if args.repetitions < 3 or args.timeout <= 0:
        parser.error("at least three repetitions and a positive timeout are required")
    args.output.mkdir(parents=True, exist_ok=True)
    binaries = {"current": args.binary.resolve()}
    if args.baseline:
        binaries["baseline"] = args.baseline.resolve()
    identities = {name: sha(path) for name, path in binaries.items()}
    manifest = args.corpus / "manifest.jsonl"
    inputs = sorted({row["sha256"] for row in map(json.loads, manifest.read_text().splitlines())})
    random.Random(20261016).shuffle(inputs)
    records = []
    failures = []
    cpu = next((line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
                if line.startswith("model name")), "unknown") if Path("/proc/cpuinfo").exists() else platform.processor()
    provenance = {str(p.relative_to(ROOT)): sha(p) for p in sorted((ROOT / "crates").rglob("*.rs"))}

    def run(binary, path):
        start = time.perf_counter_ns()
        try:
            process = subprocess.run([str(binary), "sheets", str(path.resolve())],
                                     capture_output=True, timeout=args.timeout)
        except subprocess.TimeoutExpired:
            return {"seconds": (time.perf_counter_ns() - start) / 1e9, "timeout": True}, None
        elapsed = (time.perf_counter_ns() - start) / 1e9
        sample = {"seconds": elapsed, "exit_code": process.returncode,
                  "stdout_bytes": len(process.stdout),
                  "stdout_sha256": hashlib.sha256(process.stdout).hexdigest()}
        if process.returncode not in (0, 2) or process.stderr:
            sample["error"] = process.stderr.decode(errors="replace")[:1000]
            return sample, None
        try:
            document = json.loads(process.stdout)
        except ValueError:
            sample["error"] = "invalid JSON"
            return sample, None
        return sample, document

    for index, identity in enumerate(inputs):
        path = args.corpus / "files" / (identity + ".cell")
        if sha(path) != identity:
            raise SystemExit(f"input does not match the manifest SHA256 for {path}")
        with ZipFile(path) as archive:
            expanded = sum(p.file_size for p in archive.infolist())
        record = {"sha256": identity, "compressed_bytes": path.stat().st_size,
                  "expanded_bytes": expanded, "measurements": {}}
        samples = {name: [] for name in binaries}
        expected_output = None
        # One untimed warm-up per binary; no attempt to flush OS page caches.
        for name, binary in binaries.items():
            warm, doc = run(binary, path)
            if doc is None:
                failures.append({"sha256": identity, "binary": name, "warmup": warm})
        for repetition in range(args.repetitions):
            order = list(binaries)
            if (index + repetition) % 2:
                order.reverse()
            for name in order:
                sample, doc = run(binaries[name], path)
                samples[name].append(sample)
                if doc is None:
                    failures.append({"sha256": identity, "binary": name, "sample": sample})
                    continue
                if doc["file_hash"] != identity:
                    raise SystemExit(f"{name} reported a different input SHA256 for {path}")
                if expected_output is None:
                    expected_output = sample["stdout_sha256"]
                    record["stored_cells"] = sum(s["stored_cell_count"] for s in doc["sheets"])
                    record["extraction_status"] = doc["extraction_status"]
                if sample["stdout_sha256"] != expected_output:
                    failures.append({"sha256": identity, "binary": name, "error": "inventory changed"})
        for name, runs in samples.items():
            complete = all(r.get("exit_code") in (0, 2) and "error" not in r for r in runs)
            record["measurements"][name] = {"runs": runs, "complete": complete,
                "median_seconds": statistics.median(r["seconds"] for r in runs) if complete else None}
        records.append(record)
        (args.output / "samples.json").write_text(json.dumps(records, indent=2) + "\n")
        if (index + 1) % 10 == 0 or index + 1 == len(inputs):
            print(json.dumps({"files": index + 1, "total": len(inputs), "failures": len(failures)}), flush=True)

    for name, binary in binaries.items():
        if sha(binary) != identities[name]:
            raise SystemExit(f"{name} binary changed during benchmark")
    for path, digest in provenance.items():
        if sha(ROOT / path) != digest:
            raise SystemExit(f"source changed during benchmark at {path}")
    summary = {name: summarize(records, name) for name in binaries}
    bands = {label: {name: summarize([r for r in records if low <= r["compressed_bytes"] < high], name)
                    for name in binaries}
             for label, low, high in [("under_0.1_mb", 0, 100_000),
                                      ("0.1_to_1_mb", 100_000, MB), ("at_least_1_mb", MB, float("inf"))]}
    report = {"method": __doc__, "mb_bytes": MB, "repetitions": args.repetitions,
              "cache_policy": "one warm-up per input/binary; OS caches not flushed",
              "execution": "sequential fresh CLI processes; alternating binary order",
              "environment": {"cpu": cpu, "logical_cpus": os.cpu_count(),
                              "os": platform.system(), "architecture": platform.machine()},
              "manifest_sha256": sha(manifest), "binary_sha256": identities,
              "source_files": provenance, "script_sha256": sha(Path(__file__)),
              "summary": summary, "size_bands": bands, "failures": failures,
              "largest_file": max(records, key=lambda r: r["compressed_bytes"]),
              "records": records}
    (args.output / "results.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"summary": summary, "size_bands": bands, "failures": failures}, indent=2))
    raise SystemExit(bool(failures))


if __name__ == "__main__":
    main()
