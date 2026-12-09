#!/usr/bin/env python3
"""Compare two CLI builds over every page of one session request."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import statistics
import subprocess
import tempfile
from threading import Timer
from time import monotonic

from benchmark_process import TIME_BINARY


MAX_LINE_BYTES = 8 * 1024 * 1024
OPERATIONS = {
    "charts": "items",
    "chunks": "records",
    "find": "items",
    "formula-caches": "items",
    "inspect": "items",
    "links": "items",
    "read": "items",
    "sheets": "sheets",
}
TOP_LEVEL_CURSOR = {"chunks", "sheets"}


def read_request(raw):
    request = json.loads(raw)
    operation = request.get("operation") if isinstance(request, dict) else None
    if not isinstance(operation, str) or operation not in OPERATIONS:
        raise ValueError(f"request operation must be one of {', '.join(OPERATIONS)}")
    options = request if operation in TOP_LEVEL_CURSOR else request.get("options", {})
    if not isinstance(options, dict):
        raise ValueError("request options must be a JSON object")
    if "continuation" in options:
        raise ValueError("the initial request must omit continuation")
    return request


def stop_session(group):
    try:
        os.killpg(group, signal.SIGKILL)
    except ProcessLookupError:
        pass


def has_incomplete_field_window(items):
    for item in items:
        if not isinstance(item, dict):
            continue
        for key in ("text_windows", "array_windows", "object_windows"):
            windows = item.get(key)
            if isinstance(windows, list) and any(
                isinstance(window, dict) and window.get("complete") is False for window in windows
            ):
                return True
    return False


def measure_session(binary, workbook, source_hash, request, max_pages, timeout=180):
    request = request.copy()
    operation = request["operation"]
    options = request
    if operation not in TOP_LEVEL_CURSOR:
        options = request["options"] = request.get("options", {}).copy()
    continuations = set()
    wire = hashlib.sha256()
    size = count = 0
    total = None
    incomplete = False
    with tempfile.TemporaryDirectory() as directory, tempfile.TemporaryFile() as errors:
        report = Path(directory) / "child.time"
        command = [TIME_BINARY, "-q", "-f", "%M %U %S", "-o", report, binary,
                   "session", workbook, "--max-requests", str(max_pages)]
        if operation == "charts":
            command.append("--charts")
        started = monotonic()
        with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=errors, start_new_session=True,
                              env={**os.environ, "LC_ALL": "C"}) as process:
            timer = Timer(timeout, stop_session, args=(process.pid,))
            timer.start()
            try:
                for page in range(1, max_pages + 1):
                    process.stdin.write(json.dumps(request, ensure_ascii=False, allow_nan=False).encode() + b"\n")
                    process.stdin.flush()
                    line = process.stdout.readline(MAX_LINE_BYTES + 1)
                    if not line.endswith(b"\n") or len(line) > MAX_LINE_BYTES:
                        raise ValueError("missing, unterminated, or oversized session response")
                    body = json.loads(line)
                    if not isinstance(body, dict) or "error" in body:
                        raise ValueError(f"session rejected {operation}: {str(body)[:2048]}")
                    payload = body.get(OPERATIONS[operation])
                    if not isinstance(payload, list) or body.get("file_hash") != source_hash:
                        raise ValueError("session returned invalid items or a changed source hash")
                    if operation != "chunks":
                        start = body.get("start_index")
                        reported_total = body.get("total_items")
                        if type(start) is not int or start != count:
                            raise ValueError(f"{operation} returned a noncontiguous page")
                        if (type(reported_total) is not int or reported_total < count + len(payload)
                                or (total is not None and reported_total != total)):
                            raise ValueError(f"{operation} returned an inconsistent total")
                        total = reported_total
                    status = body.get("response_status")
                    extraction = body.get("extraction_status")
                    if status not in ("complete", "truncated") or extraction not in (
                        "complete_for_supported_scope", "partial"
                    ) or "continuation" not in body:
                        raise ValueError("session returned missing or invalid response status")
                    incomplete |= status == "truncated" or extraction == "partial"
                    wire.update(line)
                    size += len(line)
                    count += len(payload)
                    token = body["continuation"]
                    if token is None:
                        windowed = (OPERATIONS[operation] == "items" and status == "truncated"
                                    and has_incomplete_field_window(payload))
                        if (status != "complete" and not windowed
                                or total is not None and count != total):
                            raise ValueError(f"{operation} ended without a complete response")
                        break
                    if (not isinstance(token, str) or not token or token in continuations
                            or not payload or status != "truncated"
                            or (total is not None and count == total)):
                        raise ValueError("session returned an invalid or nonadvancing continuation")
                    continuations.add(token)
                    options["continuation"] = token
                else:
                    raise ValueError("session has additional pages after --max-pages")
                process.stdin.close()
                if process.stdout.read(1):
                    raise ValueError("session emitted unexpected extra output")
                # Stop signaling the group before reaping its leader and freeing its ID.
                timer.cancel()
                timer.join()
                remaining = timeout - (monotonic() - started)
                if remaining <= 0:
                    raise subprocess.TimeoutExpired(command, timeout)
                code = process.wait(timeout=remaining)
                errors.seek(0)
                stderr = errors.read(4096)
                if code != (2 if incomplete else 0) or stderr:
                    raise ValueError(f"session exit {code}: {stderr.decode(errors='replace')}")
            except subprocess.TimeoutExpired as error:
                raise ValueError(f"session exceeded {timeout} seconds") from error
            except (OSError, ValueError) as error:
                if monotonic() - started >= timeout:
                    raise ValueError(f"session exceeded {timeout} seconds") from error
                errors.seek(0)
                detail = errors.read(4096).decode(errors="replace").strip()
                if detail:
                    raise ValueError(f"{error}: {detail}") from error
                raise
            finally:
                timer.cancel()
                timer.join()
                if process.returncode is None:
                    stop_session(process.pid)
        seconds = monotonic() - started
        rss, user_seconds, system_seconds = report.read_text(encoding="ascii").split()
    return {
        "seconds": seconds, "cpu_seconds": float(user_seconds) + float(system_seconds),
        "peak_rss_kib": int(rss), "wire_sha256": wire.hexdigest(),
        "wire_bytes": size, "pages": page, "items": count, "exit_code": code,
    }


def digest(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def identity(sample):
    return tuple(sample[field] for field in ("wire_sha256", "wire_bytes", "pages", "items", "exit_code"))


def benchmark(binaries, workbook, request_path, repetitions, max_pages):
    request_bytes = request_path.read_bytes()
    request = read_request(request_bytes)
    source = digest(workbook)
    binary_hashes = {mode: digest(binary) for mode, binary in binaries}
    samples = []
    expected = None
    for iteration in range(repetitions + 1):
        pair = {}
        for mode, binary in (binaries if iteration % 2 == 0 else reversed(binaries)):
            sample = measure_session(binary, workbook, source, request, max_pages)
            sample_identity = identity(sample)
            if expected is None:
                expected = sample_identity
            elif sample_identity != expected:
                raise ValueError(f"{mode} changed response bytes or the session exit code")
            pair[mode] = sample
        if iteration:
            samples.append(pair)
    if (digest(workbook) != source or request_path.read_bytes() != request_bytes
            or any(digest(binary) != binary_hashes[mode] for mode, binary in binaries)):
        raise ValueError("input, request, or executable changed during benchmark")
    return {
        "operation": request["operation"], "input_sha256": source,
        "request_sha256": hashlib.sha256(request_bytes).hexdigest(), "binary_sha256": binary_hashes,
        "method": "one warm-up followed by alternating paired sessions; exact stdout and exit parity; GNU time child peak RSS and CPU",
        "samples": samples,
        "medians": {
            mode: {field: statistics.median(pair[mode][field] for pair in samples)
                   for field in ("seconds", "cpu_seconds", "peak_rss_kib")}
            for mode, _ in binaries
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--request", type=Path, required=True)
    parser.add_argument("--repetitions", type=int, default=5)
    parser.add_argument("--max-pages", type=int, default=1000)
    args = parser.parse_args()
    if not 1 <= args.repetitions <= 20 or not 1 <= args.max_pages <= 1000:
        parser.error("repetitions must be 1..20 and max-pages must be 1..1000")
    try:
        report = benchmark(
            (("baseline", args.baseline.resolve()), ("candidate", args.candidate.resolve())),
            args.input.resolve(), args.request, args.repetitions, args.max_pages,
        )
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
