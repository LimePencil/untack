#!/usr/bin/env python3
"""Measure elapsed time and peak RSS in Linux KiB for identical sheet inventories."""

import argparse
import hashlib
import json
from pathlib import Path
import platform

from benchmark_process import TIME_BINARY, measured


def sha256(path):
    digest = hashlib.sha256()
    try:
        with path.open("rb") as stream:
            for block in iter(lambda: stream.read(128 * 1024), b""):
                digest.update(block)
    except OSError as error:
        raise SystemExit(f"cannot hash {path}. {error}") from error
    return digest.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--repetitions", type=int, default=3)
    args = parser.parse_args()
    if platform.system() != "Linux":
        parser.error("Linux is required for GNU time peak-RSS units")
    if not TIME_BINARY.is_file():
        parser.error("GNU time is required at /usr/bin/time or on PATH")
    if args.repetitions < 1:
        parser.error("repetitions must be positive")

    binary = args.binary.resolve()
    workbook = args.input.resolve()
    command = [str(binary), "sheets", str(workbook)]
    binary_hash, input_hash = sha256(binary), sha256(workbook)
    records = []
    first_inventory = None
    for run in range(1, args.repetitions + 1):
        sample, data = measured(command, timeout=None)
        try:
            inventory = json.loads(data)
        except ValueError as error:
            raise SystemExit(f"run {run} produced invalid sheets inventory JSON. {error}") from error
        if not isinstance(inventory, dict) or inventory.get("file_hash") != input_hash:
            raise SystemExit(f"run {run} sheets inventory file_hash does not match the input SHA-256")
        if first_inventory is None:
            first_inventory = data
        elif data != first_inventory:
            raise SystemExit(f"run {run} changed sheets inventory bytes")
        records.append({
            "elapsed_ms": round(sample["seconds"] * 1000, 3),
            "peak_rss_kib": sample["peak_rss_kib"],
            "exit_code": sample["exit_code"],
            "inventory": inventory,
        })

    if (sha256(binary), sha256(workbook)) != (binary_hash, input_hash):
        raise SystemExit("binary or input changed during benchmark")
    report = {"binary_sha256": binary_hash, "input_sha256": input_hash, "runs": records}
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps([
        {key: value for key, value in record.items() if key != "inventory"}
        for record in records
    ]))


if __name__ == "__main__":
    main()
