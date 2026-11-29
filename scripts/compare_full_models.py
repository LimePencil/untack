#!/usr/bin/env python3
"""Compare complete extract responses from two releases on unchanged inputs."""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
VALID = {"ordinary_valid", "password_protected_valid"}


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def extract(binary: Path, source: Path, limits: Path, output: Path,
            password: Path | None, timeout: float, max_output: int) -> dict:
    command = [str(binary), "extract", str(source), "--limits", str(limits),
               "--max-output-bytes", str(max_output)]
    if password is not None:
        command += ["--password-file", str(password)]
    started = time.monotonic()
    with output.open("wb") as stdout, tempfile.TemporaryFile() as stderr:
        try:
            process = subprocess.run(command, stdout=stdout, stderr=stderr, timeout=timeout)
            status = process.returncode
        except subprocess.TimeoutExpired:
            status = None
        stderr.seek(0)
        error = stderr.read(65536)
    # The source object precedes the cell arrays in the canonical model.
    # Decode only that object. Do not load a multi-gigabyte model into Python.
    source_hash = None
    if status in (0, 2):
        with output.open("rb") as stream:
            prefix = stream.read(65536).decode("utf-8", errors="ignore")
        try:
            source_object, _ = json.JSONDecoder().raw_decode(
                prefix.split('"source":', 1)[1].lstrip())
            source_hash = source_object["sha256"]
        except (ValueError, IndexError, KeyError, TypeError):
            pass
    return {
        "exit_code": status, "bytes": output.stat().st_size,
        "model_sha256": digest(output) if status in (0, 2) else None,
        "source_sha256": source_hash,
        "stderr_sha256": hashlib.sha256(error).hexdigest(),
        "elapsed_seconds": round(time.monotonic() - started, 3),
    }


def classify(entry: dict, before: dict, after: dict, password: bool) -> str:
    if entry["validity"] == "password_protected_valid" and not password:
        return "locked" if before["exit_code"] == after["exit_code"] == 1 else "failure"
    if entry["validity"] not in VALID:
        return "rejected" if before["exit_code"] == after["exit_code"] == 1 else "failure"
    if any(result["exit_code"] not in (0, 2)
           or result["source_sha256"] != entry["sha256"] for result in (before, after)):
        return "failure"
    if before["exit_code"] != after["exit_code"]:
        return "changed"
    return "equal" if before["model_sha256"] == after["model_sha256"] else "changed"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--password-files", type=Path,
                        help="Private JSON object: manifest ID to password-file path.")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--timeout", type=float, default=300)
    parser.add_argument("--max-output-bytes", type=int, default=8 * 1024**3)
    args = parser.parse_args()
    if args.timeout <= 0 or args.max_output_bytes <= 0:
        parser.error("Limits must be positive.")
    baseline, binary = args.baseline.resolve(), args.binary.resolve()
    manifest_hash = digest(args.manifest)
    manifest = json.loads(args.manifest.read_text())
    passwords = json.loads(args.password_files.read_text()) if args.password_files else {}
    ids = [entry["id"] for entry in manifest["files"]]
    if len(ids) != len(set(ids)) or set(passwords) - set(ids):
        parser.error("Manifest IDs must be unique. Password IDs must occur in the manifest.")
    args.output.mkdir(parents=True, exist_ok=False)
    limits = args.output / "limits.json"
    limits.write_text(json.dumps({"max_output_bytes": args.max_output_bytes}) + "\n")
    binaries = {"baseline": digest(baseline), "current": digest(binary)}
    records = []
    with tempfile.TemporaryDirectory(dir=args.output) as scratch:
        before_path, after_path = (Path(scratch) / name for name in ("before.json", "after.json"))
        with (args.output / "records.jsonl").open("x") as log:
            for entry in manifest["files"]:
                source = (ROOT / entry["path"]).resolve()
                if digest(source) != entry["sha256"]:
                    raise ValueError(f"Input hash mismatch: {entry['id']}")
                password = Path(passwords[entry["id"]]).resolve() if entry["id"] in passwords else None
                before = extract(baseline, source, limits, before_path, password,
                                 args.timeout, args.max_output_bytes)
                after = extract(binary, source, limits, after_path, password,
                                args.timeout, args.max_output_bytes)
                if digest(source) != entry["sha256"]:
                    raise ValueError(f"Input changed during comparison: {entry['id']}")
                outcome = classify(entry, before, after, password is not None)
                record = {"id": entry["id"], "sha256": entry["sha256"], "outcome": outcome,
                          "password_supplied": password is not None,
                          "baseline": before, "current": after}
                records.append(record)
                log.write(json.dumps(record, ensure_ascii=False) + "\n")
                log.flush()
                if outcome in ("changed", "failure"):
                    # Retain both exact responses for field-level review.
                    before_path.rename(args.output / f"{len(records)}-before.json")
                    after_path.rename(args.output / f"{len(records)}-after.json")
                if len(records) % 50 == 0:
                    print(f"Compared {len(records)} / {len(ids)} paths.", flush=True)
    if binaries != {"baseline": digest(baseline), "current": digest(binary)}:
        raise ValueError("A binary changed during comparison.")
    if digest(args.manifest) != manifest_hash:
        raise ValueError("The manifest changed during comparison.")
    counts = {name: sum(r["outcome"] == name for r in records)
              for name in ("equal", "changed", "failure", "locked", "rejected")}
    summary = {
        "schema": "untack.full-model-comparison.v1", "binary_sha256": binaries,
        "manifest_sha256": manifest_hash, "harness_sha256": digest(Path(__file__)),
        "limits": json.loads(limits.read_text()), "counts": counts,
        "records_sha256": digest(args.output / "records.jsonl"),
        "scope": "Exact complete extract response bytes, exit status, and original source hash. "
                 "Equal partial models do not establish complete format support.",
    }
    (args.output / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps(counts))
    return int(bool(counts["changed"] or counts["failure"]))


if __name__ == "__main__":
    raise SystemExit(main())
