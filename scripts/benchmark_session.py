#!/usr/bin/env python3
"""Compare identical evidence responses from separate processes and one session."""

import argparse
import hashlib
import json
from pathlib import Path
import statistics
import subprocess

from benchmark_process import check_exit, measured


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--repetitions", type=int, default=3)
    args = parser.parse_args()
    if not 1 <= args.repetitions <= 20:
        parser.error("repetitions must be 1..20")

    binary = str(args.binary.resolve())
    path = str(args.input.resolve())
    binary_hash = sha(args.binary)
    input_hash = sha(args.input)
    inventory = subprocess.run([binary, "sheets", path], capture_output=True, timeout=90)
    check_exit(inventory, "sheets")
    sheet = json.loads(inventory.stdout)["sheets"][0]["id"]
    tasks = [
        ({"operation": "sheets"}, ["sheets"]),
        ({"operation": "inspect", "preview_cells": 0}, ["inspect", "--preview-cells", "0"]),
        ({"operation": "find", "query": "총", "sheet": sheet},
         ["find", "--query", "총", "--sheet", sheet]),
    ]
    for bounds in ("A1:F10", "A11:F20"):
        tasks.append((
            {"operation": "read", "sheet": sheet, "range": bounds, "cells_only": True},
            ["read", "--sheet", sheet, "--range", bounds, "--cells-only"],
        ))
    payload = "".join(json.dumps(request, ensure_ascii=False) + "\n" for request, _ in tasks).encode()
    modes = ("separate", "session")
    samples = []
    for iteration in range(args.repetitions + 1):
        pair = {}
        outputs = {}
        order = modes if iteration % 2 == 0 else reversed(modes)
        for mode in order:
            if mode == "session":
                sample, output = measured([binary, "session", path], payload)
            else:
                runs = []
                parts = []
                for _, (operation, *options) in tasks:
                    run, data = measured([binary, operation, path, *options])
                    runs.append(run)
                    parts.append(data)
                output = b"".join(parts)
                sample = {
                    "seconds": sum(run["seconds"] for run in runs),
                    "peak_rss_kib": max(run["peak_rss_kib"] for run in runs),
                    "processes": runs,
                }
            outputs[mode] = output
            pair[mode] = sample
        if outputs["session"] != outputs["separate"]:
            raise SystemExit("session changed query response bytes")
        pair["output_sha256"] = hashlib.sha256(outputs["session"]).hexdigest()
        pair["output_bytes"] = len(outputs["session"])
        if iteration:
            samples.append(pair)

    if sha(args.binary) != binary_hash or sha(args.input) != input_hash:
        raise SystemExit("binary or input changed during benchmark")
    report = {
        "method": "one warm-up plus alternating sequential paired runs; GNU time child RSS; full five-query stdout byte parity; warm filesystem cache",
        "binary_sha256": binary_hash,
        "input_sha256": input_hash,
        "queries": len(tasks),
        "samples": samples,
        "median_seconds": {
            mode: statistics.median(sample[mode]["seconds"] for sample in samples) for mode in modes
        },
        "median_peak_rss_kib": {
            mode: statistics.median(sample[mode]["peak_rss_kib"] for sample in samples) for mode in modes
        },
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report["median_seconds"]))


if __name__ == "__main__":
    main()
