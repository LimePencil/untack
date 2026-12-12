#!/usr/bin/env python3
"""Compare complete Markdown exports in sequential, fresh CLI processes.

The timer includes process startup, extraction, rendering, stdout writes, and
process exit. Linux timings include GNU time wrapper overhead for both binaries.
Output hashing, input inspection, and report writing are outside the timer.
Peak memory is GNU time maximum RSS on Linux or peak working set on Windows, in KiB.
Default runs use one warm-up and three measurements per binary/input, rotating
binary order over a deterministic shuffled corpus. OS caches are not flushed.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import signal
import statistics
import subprocess
import tempfile
import time
from zipfile import ZipFile

if __package__:
    from .benchmark_process import TIME_BINARY
else:
    from benchmark_process import TIME_BINARY


ROOT = Path(__file__).resolve().parents[1]
MB = 1_000_000
READERS = ("baseline", "candidate")


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def source_fingerprints():
    files = sorted((ROOT / "crates").rglob("*.rs"))
    files += [ROOT / "Cargo.toml", ROOT / "Cargo.lock"]
    files += sorted((ROOT / "crates").rglob("Cargo.toml"))
    files += [Path(__file__).resolve()]
    return {str(p.relative_to(ROOT)): sha256(p) for p in files}


def _timeout(_signal, _frame):
    raise TimeoutError("export child exceeded timeout")


def _windows_peak_kib(child):
    """Query the measured process while Popen still holds its Windows handle."""
    import ctypes
    from ctypes import wintypes

    class ProcessMemoryCounters(ctypes.Structure):
        _fields_ = [
            ("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD),
            ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
            ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
            ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t),
        ]

    counters = ProcessMemoryCounters()
    counters.cb = ctypes.sizeof(counters)
    get_memory = ctypes.WinDLL("psapi", use_last_error=True).GetProcessMemoryInfo
    get_memory.argtypes = (wintypes.HANDLE, ctypes.POINTER(ProcessMemoryCounters), wintypes.DWORD)
    get_memory.restype = wintypes.BOOL
    if not get_memory(int(child._handle), ctypes.byref(counters), counters.cb):
        raise ctypes.WinError(ctypes.get_last_error())
    return counters.PeakWorkingSetSize // 1024


def _measure_windows(command, stdout, stderr, timeout):
    start = time.perf_counter_ns()
    with subprocess.Popen(command, stdout=stdout, stderr=stderr) as child:
        sample = {}
        try:
            child.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            sample["timeout"] = True
            child.kill()
            child.wait()
        sample["wall_seconds"] = (time.perf_counter_ns() - start) / 1e9
        sample["exit_code"] = child.returncode
        sample["peak_rss_kib"] = _windows_peak_kib(child)
        return sample


def _measure_linux(command, stdout, stderr, timeout):
    """GNU time avoids inheriting the Python parent's RSS measurement floor."""
    with tempfile.NamedTemporaryFile() as rss:
        previous_handler = signal.signal(signal.SIGALRM, _timeout)
        sample = {}
        start = time.perf_counter_ns()
        try:
            child = subprocess.Popen(
                [str(TIME_BINARY), "--quiet", "--format=%M", f"--output={rss.name}", *command],
                stdout=stdout, stderr=stderr, start_new_session=True,
            )
            signal.setitimer(signal.ITIMER_REAL, timeout)
            _, status, _usage = os.wait4(child.pid, 0)
        except TimeoutError:
            sample["timeout"] = True
            os.killpg(child.pid, signal.SIGKILL)
            _, status, _usage = os.wait4(child.pid, 0)
        finally:
            elapsed = (time.perf_counter_ns() - start) / 1e9
            signal.setitimer(signal.ITIMER_REAL, 0)
            signal.signal(signal.SIGALRM, previous_handler)
        sample["wall_seconds"] = elapsed
        child.returncode = os.waitstatus_to_exitcode(status)
        sample["exit_code"] = child.returncode
        rss.seek(0)
        value = rss.read().strip()
        if value.isdigit():
            sample["peak_rss_kib"] = int(value)
        return sample


def run_export(binary, path, expected, timeout):
    """Accept a native executable or an explicit interpreter command."""
    command = [binary] if isinstance(binary, (str, os.PathLike)) else binary
    measure = _measure_windows if os.name == "nt" else _measure_linux
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        try:
            sample = measure([*command, "export", str(path)], stdout, stderr, timeout)
        except OSError as error:
            return {"error": str(error)}
        stdout.seek(0)
        stderr.seek(0)
        data = stdout.read()
        error = stderr.read()
        sample.update(
            markdown_bytes=len(data),
            markdown_sha256=hashlib.sha256(data).hexdigest(),
        )
        problems = []
        if sample.get("timeout"):
            problems.append("timeout")
        if "peak_rss_kib" not in sample:
            problems.append("missing or invalid GNU time peak RSS")
        if sample["exit_code"] not in (0, 2):
            problems.append("export failed")
        if sample["exit_code"] != expected["exit_code"]:
            problems.append("exit code differs from golden")
        if len(data) != expected["markdown_bytes"]:
            problems.append("Markdown length differs from golden")
        if sample["markdown_sha256"] != expected["markdown_sha256"]:
            problems.append("Markdown hash differs from golden")
        if error:
            sample["stderr"] = error.decode(errors="replace")[:4000]
            problems.append("unexpected stderr")
        if problems:
            sample["error"] = "; ".join(problems)
        return sample


def summarize(records, reader):
    good = [r for r in records if r["measurements"][reader]["complete"]]
    result = {"successful_files": len(good), "failed_files": len(records) - len(good)}
    if not good:
        return result
    compressed = sum(r["compressed_bytes"] for r in good)
    expanded = sum(r["expanded_bytes"] for r in good)
    wall = sum(r["measurements"][reader]["median_wall_seconds"] for r in good)
    result.update(
        compressed_bytes=compressed,
        expanded_bytes=expanded,
        sum_file_median_wall_seconds=wall,
        weighted_wall_seconds_per_compressed_mb=wall / (compressed / MB),
        weighted_wall_seconds_per_expanded_mb=wall / (expanded / MB),
        max_file_median_peak_rss_mib=max(
            r["measurements"][reader]["median_peak_rss_kib"] for r in good
        ) / 1024,
    )
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--golden", type=Path, required=True, help="baseline export manifest.json")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--corpus", type=Path, default=ROOT / "data/corpus")
    parser.add_argument("--input", type=Path, action="append")
    parser.add_argument("--repetitions", type=int, default=3)
    parser.add_argument("--warmups", type=int, default=1)
    parser.add_argument("--timeout", type=float, default=180)
    parser.add_argument("--directional", action="store_true", help="explicit single-input probe; permits no warm-up")
    args = parser.parse_args()
    if platform.system() not in ("Linux", "Windows"):
        parser.error("child memory measurement requires Linux or Windows")
    if os.name != "nt" and not TIME_BINARY.is_file():
        parser.error("GNU time is required at /usr/bin/time or on PATH")
    if args.repetitions < 3 or args.warmups < 0 or args.timeout <= 0:
        parser.error("at least three repetitions, nonnegative warm-ups, and a positive timeout are required")
    corpus_manifest = args.corpus / "manifest.jsonl"
    corpus = {
        row["sha256"]: row
        for row in map(json.loads, corpus_manifest.read_text().splitlines())
    }
    inputs = sorted(set(p.resolve() for p in args.input)) if args.input else [
        (args.corpus / "files" / f"{identity}.cell").resolve()
        for identity in sorted(corpus)
    ]
    if args.directional and len(inputs) != 1:
        parser.error("directional probes require exactly one --input")
    if args.warmups == 0 and not args.directional:
        parser.error("zero warm-ups require --directional with a single input")
    random.Random(20261016).shuffle(inputs)
    golden_hash = sha256(args.golden)
    golden_doc = json.loads(args.golden.read_text())
    golden = {r["input_sha256"]: r for r in golden_doc["records"]}
    binaries = {reader: getattr(args, reader).resolve() for reader in READERS}
    identities = {reader: sha256(binary) for reader, binary in binaries.items()}
    if identities["baseline"] != golden_doc["binary_sha256"]:
        parser.error("baseline binary does not match golden manifest")
    fingerprints = source_fingerprints()
    manifest_hash = sha256(corpus_manifest)
    args.output.mkdir(parents=True, exist_ok=True)
    if os.name == "nt":
        cpu = platform.processor()
        rss_source = "Windows PeakWorkingSetSize divided by 1024"
        wall_wrapper = "direct Windows child process"
        time_hash = None
    else:
        cpu = next((line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
                    if line.startswith("model name")), "unknown")
        rss_source = "GNU time individual export-child maximum RSS, Linux KiB; native wrapper avoids Python RSS inheritance"
        wall_wrapper = "GNU time wrapper startup and exit included identically for both binaries"
        time_hash = sha256(TIME_BINARY)
    provenance = {
        "method": __doc__,
        "mb_bytes": MB,
        "limits": "default",
        "repetitions": args.repetitions,
        "warmups_per_input_reader": args.warmups,
        "directional_probe": args.directional,
        "cache_policy": "warm filesystem caches; no cache flushing",
        "stdout_destination": "temporary regular file; bytes checked after child exit",
        "rss_source": rss_source,
        "wall_wrapper": wall_wrapper,
        "time_binary_sha256": time_hash,
        "binary_paths": {k: str(v) for k, v in binaries.items()},
        "binary_sha256": identities,
        "golden_manifest_sha256": golden_hash,
        "corpus_manifest_sha256": manifest_hash,
        "source_sha256": fingerprints,
        "environment": {
            "cpu": cpu, "platform": platform.platform(), "logical_cpus": os.cpu_count(),
            "python": platform.python_version(), "architecture": platform.machine(),
        },
    }
    (args.output / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
    records = []
    failures = []
    for index, path in enumerate(inputs):
        identity = sha256(path)
        expected = golden.get(identity)
        if expected is None:
            raise ValueError(f"input absent from golden manifest: {path}")
        if expected["input_bytes"] != path.stat().st_size:
            raise ValueError(f"input length differs from golden: {path}")
        with ZipFile(path) as archive:
            expanded = sum(part.file_size for part in archive.infolist())
        record = {
            "sha256": identity, "compressed_bytes": path.stat().st_size,
            "expanded_bytes": expanded,
            "golden_markdown_sha256": expected["markdown_sha256"],
            "golden_markdown_bytes": expected["markdown_bytes"],
            "measurements": {r: {"warmups": [], "runs": []} for r in READERS},
            "execution_order": [],
        }
        if identity in corpus:
            audit = corpus[identity].get("audit", {})
            record["stored_cells"] = audit.get("cell_count")
            record["sheets"] = audit.get("sheet_count")
        for phase, repetitions in [("warmups", args.warmups), ("runs", args.repetitions)]:
            for repetition in range(repetitions):
                order = READERS if (index + repetition) % 2 == 0 else READERS[::-1]
                record["execution_order"].append({"phase": phase, "repetition": repetition, "readers": order})
                for reader in order:
                    sample = run_export(binaries[reader], path, expected, args.timeout)
                    record["measurements"][reader][phase].append(sample)
                    if "error" in sample:
                        failures.append({"sha256": identity, "reader": reader, "phase": phase,
                                         "repetition": repetition, "sample": sample})
        for reader, measurement in record["measurements"].items():
            runs = measurement["runs"]
            measurement["complete"] = all("error" not in r for r in measurement["warmups"] + runs)
            if measurement["complete"]:
                measurement["median_wall_seconds"] = statistics.median(r["wall_seconds"] for r in runs)
                measurement["median_peak_rss_kib"] = statistics.median(r["peak_rss_kib"] for r in runs)
        if all(m["complete"] for m in record["measurements"].values()):
            base, candidate = [record["measurements"][r] for r in READERS]
            record["speedup"] = base["median_wall_seconds"] / candidate["median_wall_seconds"]
            record["peak_rss_reduction_ratio"] = base["median_peak_rss_kib"] / candidate["median_peak_rss_kib"]
        records.append(record)
        (args.output / "samples.json").write_text(json.dumps(records, indent=2) + "\n")
        if (index + 1) % 10 == 0 or index + 1 == len(inputs):
            print(json.dumps({"files": index + 1, "total": len(inputs), "failures": len(failures)}), flush=True)
    integrity_errors = []
    for reader, binary in binaries.items():
        if sha256(binary) != identities[reader]:
            integrity_errors.append(f"{reader} binary changed during benchmark")
    if source_fingerprints() != fingerprints:
        integrity_errors.append("source files changed during benchmark")
    if sha256(args.golden) != golden_hash or sha256(corpus_manifest) != manifest_hash:
        integrity_errors.append("input/golden manifest changed during benchmark")
    common = [r for r in records if all(m["complete"] for m in r["measurements"].values())]
    summary = {reader: summarize(common, reader) for reader in READERS}
    comparison = {"common_successful_files": len(common), "requested_files": len(records)}
    if common:
        comparison["speedup"] = summary["baseline"]["sum_file_median_wall_seconds"] / summary["candidate"]["sum_file_median_wall_seconds"]
    report = {
        **provenance, "summary": summary, "comparison": comparison,
        "reader_summary": {reader: summarize(records, reader) for reader in READERS},
        "largest_file": max(records, key=lambda r: r["compressed_bytes"]),
        "failures": failures, "integrity_errors": integrity_errors, "records": records,
    }
    (args.output / "results.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"summary": summary, "comparison": comparison,
                      "failures": failures, "integrity_errors": integrity_errors}, indent=2), flush=True)
    raise SystemExit(bool(failures or integrity_errors))


if __name__ == "__main__":
    main()
