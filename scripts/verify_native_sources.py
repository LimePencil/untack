#!/usr/bin/env python3
"""Check native comment text framing against unchanged Cell8 record bytes."""
from __future__ import annotations

import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import struct
import subprocess

import olefile

ROOT = Path(__file__).resolve().parents[1]


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()




WITNESSES = {
    "27c2190002bf1e04d89bf3c27a908123c32ebb06437ce2cb12299982119ce40a": [6238, 6565],
    "e94f403619ffc8a8cfcf729a8b74aaa6fa486c00b533c2913c019296605d1a2e": [6276],
    "84a97b7a90d42f8946e150cf469989f62fb494c4e6017c94409193709ed5c0cb": [6943],
}


def check_witnesses(document, stream, source_hash):
    """Require all known genuine comments and their source-derived references."""
    rich_texts = []

    def visit(value):
        if isinstance(value, list):
            for child in value:
                visit(child)
        elif isinstance(value, dict):
            if "runs" in value and "binary_metadata" in value:
                rich_texts.append(value)
            for child in value.values():
                visit(child)
    visit(document)
    for offset in WITNESSES.get(source_hash, []):
        kind, size = struct.unpack_from("<HH", stream, offset)
        assert kind == 0x1b6 and size < 0x8000
        payload = stream[offset + 4:offset + 4 + size]
        first, second, units = struct.unpack_from("<HHH", payload, 6)
        start = 13 + 2 * units
        positions = [item[0] for item in struct.iter_unpack("<HH", payload[start:start + first * 4])]
        start += first * 4
        refs = [item[0] for item in struct.iter_unpack("<I", payload[start:start + second * 4])]
        matches = [rich for rich in rich_texts if any(
            prop.get("name") == "cell8_txo" and
            prop["attributes"]["raw_data_hex"] == payload.hex()
            for prop in rich["binary_metadata"])]
        assert len(matches) == 1, "missing or repeated genuine comment"
        rich = matches[0]
        actual_positions = [int(run["attributes"]["ich"])
                        for run in rich["runs"] if run["kind"] == "cell8_txo_run"]
        assert actual_positions == positions, "comment text boundaries changed"
        assert all("ifnt" not in run["attributes"] for run in rich["runs"])
        actual_refs = [int(ref["attributes"]["value"])
                       for prop in rich["binary_metadata"] for table in prop.get("children", [])
                       if table["name"] == "cell8_txo_u32_references"
                       for ref in table.get("children", [])]
        assert actual_refs == refs, "comment secondary reference identities changed"
    return len(WITNESSES.get(source_hash, []))












def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    binary = args.binary.resolve()
    binary_hash = digest(binary)
    manifest_hash = digest(args.manifest)
    manifest = json.loads(args.manifest.read_text())
    args.output.mkdir(parents=True, exist_ok=False)
    limits = args.output / "limits.json"
    limits.write_text('{"max_output_bytes":268435456}\n')
    seen = set()
    rows = []
    for entry in manifest.get("files", manifest.get("inputs", [])):
        if entry["sha256"] in seen:
            continue
        seen.add(entry["sha256"])
        original = ROOT / entry["path"]
        assert digest(original) == entry["sha256"]
        if not olefile.isOleFile(original):
            continue
        with olefile.OleFileIO(original) as container:
            name = next((name for name in ("Workbook", "Book") if container.exists(name)), None)
            if name is None:
                continue
            stream = container.openstream(name).read()
        if stream[:2] != b"\x09\x08" or stream[4:6] != b"\x01\x10":
            continue
        process = subprocess.run([
            str(binary), "extract", str(original), "--limits", str(limits),
            "--max-output-bytes", "268435456",
        ], capture_output=True, timeout=60)
        assert process.returncode in (0, 2), process.stderr.decode(errors="replace")
        document = json.loads(process.stdout)
        assert document["source"]["sha256"] == entry["sha256"]
        counts = {}
        counts["genuine_comment_witnesses"] = check_witnesses(document, stream, entry["sha256"])
        assert digest(original) == entry["sha256"]
        rows.append({"id": entry["id"], "sha256": entry["sha256"], **counts})
    assert digest(binary) == binary_hash and digest(args.manifest) == manifest_hash
    totals = Counter()
    for row in rows:
        totals.update({key: value for key, value in row.items() if key not in ("id", "sha256")})
    assert totals["genuine_comment_witnesses"] == 4, "manifest must include all genuine witnesses"
    report = {
        "schema": "untack.native-comment-framing.v1",
        "binary_sha256": binary_hash, "manifest_sha256": manifest_hash,
        "validator_sha256": digest(Path(__file__)), "originals": len(rows),
        "totals": dict(totals), "files": rows,
    }
    (args.output / "results.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"originals": len(rows), "totals": dict(totals)}))


if __name__ == "__main__":
    main()
