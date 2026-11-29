#!/usr/bin/env python3
"""Check BIFF8 saved values with xlrd and formula bytes with original streams."""
from __future__ import annotations

import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import subprocess

import olefile

from validate_legacy import compare_xlrd, coordinate

ROOT = Path(__file__).resolve().parents[1]


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def formula_bytes(document, original):
    if document["format_version"] != "BIFF8 (0x0600)":
        raise ValueError("This byte check requires BIFF8.")
    counts = Counter()
    with olefile.OleFileIO(original) as compound:
        streams = {}
        for sheet in document["sheets"]:
            for cell in sheet["cells"]:
                formula = cell.get("formula")
                if not formula:
                    continue
                source = cell["binary_source"]
                name = source["stream"]
                if name not in streams:
                    streams[name] = compound.openstream(name).read()
                stream = streams[name]
                offset = source["offset"]
                kind = int.from_bytes(stream[offset:offset + 2], "little")
                size = int.from_bytes(stream[offset + 2:offset + 4], "little")
                payload = stream[offset + 4:offset + 4 + size]
                assert kind == 6 and len(payload) == size >= 22, "FORMULA framing"
                assert bytes.fromhex(source["raw_hex"]) == stream[offset:offset + 4 + size], "record bytes"
                row = int.from_bytes(payload[:2], "little") + 1
                column = int.from_bytes(payload[2:4], "little") + 1
                assert coordinate(cell["address"]) == (row, column), "formula address"
                count = int.from_bytes(payload[20:22], "little")
                assert 22 + count <= size, "token length"
                attributes = formula["attributes"]
                assert bytes.fromhex(attributes["binary_cache_hex"]) == payload[6:14], "cache bytes"
                assert bytes.fromhex(attributes["binary_tokens_hex"]) == payload[22:22 + count], "tokens"
                assert formula["cache"]["freshness"] == "unknown", "cache freshness"
                counts["formula_cache_and_token_records"] += 1
    return dict(counts)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    binary = args.binary.resolve()
    identity = digest(binary)
    manifest_hash = digest(args.manifest)
    entries = json.loads(args.manifest.read_text())["inputs"]
    args.output.mkdir(parents=True, exist_ok=False)
    results = []
    for entry in entries:
        original = ROOT / entry["path"]
        result = {"id": entry["id"], "sha256": entry["sha256"]}
        try:
            assert digest(original) == entry["sha256"], "original hash"
            process = subprocess.run([str(binary), "extract", str(original)],
                                     capture_output=True, timeout=60)
            (args.output / (entry["sha256"] + ".json")).write_bytes(process.stdout)
            assert process.returncode in (0, 2), process.stderr.decode(errors="replace")
            document = json.loads(process.stdout)
            assert document["source"]["sha256"] == entry["sha256"], "source hash"
            result["values"] = compare_xlrd(document, original)
            result["records"] = formula_bytes(document, original)
            assert digest(original) == entry["sha256"], "original changed"
            result["passed"] = True
        except Exception as error:
            result.update(passed=False, error=f"{type(error).__name__}: {error}")
        results.append(result)
    assert digest(binary) == identity and digest(args.manifest) == manifest_hash
    report = {
        "schema": "untack.independent-saved-originals.v1",
        "binary_sha256": identity, "manifest_sha256": manifest_hash,
        "validator_sha256": digest(Path(__file__)),
        "value_oracle_sha256": digest(ROOT / "scripts/validate_legacy.py"),
        "passed": sum(row["passed"] for row in results),
        "failed": sum(not row["passed"] for row in results),
        "saved_values": sum(row.get("values", {}).get("saved_values_compared", 0) for row in results),
        "formula_records": sum(row.get("records", {}).get("formula_cache_and_token_records", 0)
                               for row in results),
        "scope": "Saved values, nonblank coordinates, sheet order, visibility, merges, "
                 "and physical formula cache/token bytes. No formula calculation or native rendering.",
        "documents": results,
    }
    (args.output / "results.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({key: value for key, value in report.items() if key != "documents"}, indent=2))
    return int(bool(report["failed"]))


if __name__ == "__main__":
    raise SystemExit(main())
