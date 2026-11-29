#!/usr/bin/env python3
"""Exhaustively compare compiled decoders with primary vendor codepage maps.

An independent Python codec is a secondary comparator. Historical Macintosh
variants are reported explicitly; primary mapping data are the authority.
No source workbook witnesses for these added IDs have been acquired yet.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import struct

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sources", type=Path, default=ROOT / "data/older-extensions-20261019/codepages/sources")
    parser.add_argument("--output", type=Path, default=ROOT / "data/older-extensions-20261019/codepages/audit.json")
    parser.add_argument("--binary", type=Path, help="Also verify generated BIFF2 fixtures through a frozen CLI")
    parser.add_argument("--baseline", type=Path, help="Optional prior CLI showing the added IDs were rejected")
    args = parser.parse_args()
    args.output.parent.mkdir(parents=True, exist_ok=True)
    records = json.loads((ROOT / "crates/untack-core/src/legacy/codepages_sources.json").read_text())["tables"]
    source = ROOT / "crates/untack-core/src/legacy/codepages.rs"
    harness = args.output.parent / "decoder-harness.rs"
    executable = args.output.parent / "decoder-harness"
    harness.write_text('#[path = ' + json.dumps(str(source)) + ']\nmod codepages;\nfn main() {\n'
                       + 'let pages: &[u16] = &[' + ','.join(str(r["codepage"]) for r in records) + '];\n'
                       + '''for &page in pages { for byte in 0u16..=255 {
    match codepages::decode(page, &[byte as u8]) {
        Some(Ok(value)) => { let values: Vec<_> = value.chars().collect(); assert_eq!(values.len(),1); println!("{page} {byte} {:x}", values[0] as u32); }
        Some(Err(_)) => println!("{page} {byte} -"),
        None => panic!("page unsupported: {page}"),
    }
} } }
''')
    compiler = shutil.which("rustc") or str(Path.home() / ".cargo/bin/rustc")
    command = [compiler, "--edition", "2024", str(harness), "-o", str(executable)]
    linker = os.environ.get("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER")
    if linker:
        command.extend(["-C", "linker=" + linker])
    subprocess.run(command, check=True, capture_output=True)
    result = subprocess.run([str(executable.resolve())], check=True, capture_output=True, text=True)
    observed = {}
    for line in result.stdout.splitlines():
        page, byte, scalar = line.split()
        observed[int(page), int(byte)] = None if scalar == "-" else int(scalar, 16)
    report = {"scope": "21 new single-byte codepages; exhaustive primary-map and independent Python-codec comparisons; synthetic unit fixtures only, no added-codepage original witness yet",
              "decoder_source_sha256": hashlib.sha256(source.read_bytes()).hexdigest(),
              "checks": 0, "tables": [], "primary_mismatches": [], "secondary_variant_differences": [],
              "original_witnesses": [], "original_census": "data/older-extensions-20261019/corpus/codepages.json"}
    expected_maps = {}
    for record in records:
        path = args.sources / record["file"]
        assert hashlib.sha256(path.read_bytes()).hexdigest() == record["sha256"]
        raw = path.read_text()
        expected = {}
        if record["vendor"] == "Apple":
            assert "0x00-0x1F and 0x7F" in raw
            expected.update({b: b for b in range(32)})
            expected[127] = 127
        for line in raw.splitlines():
            fields = line.partition("#")[0].split()
            if len(fields) >= 2:
                expected[int(fields[0], 16)] = int(fields[1], 16)
        expected_maps[record["codepage"]] = expected
        table = {**record, "defined_bytes": len(expected), "undefined_bytes": [], "primary_matches": 0, "secondary_matches": 0}
        for byte in range(256):
            primary = expected.get(byte)
            actual = observed[record["codepage"], byte]
            report["checks"] += 1
            if primary != actual:
                report["primary_mismatches"].append({"codepage": record["codepage"], "byte": byte, "primary": primary, "compiled_decoder": actual})
            else:
                table["primary_matches"] += 1
            if primary is None:
                table["undefined_bytes"].append(byte)
            try:
                secondary = ord(bytes([byte]).decode(record["python_codec"], errors="strict"))
            except UnicodeDecodeError:
                secondary = None
            if primary == secondary:
                table["secondary_matches"] += 1
            else:
                report["secondary_variant_differences"].append({"codepage": record["codepage"], "byte_hex": f"{byte:02x}", "primary_scalar": primary, "python_scalar": secondary, "primary_url": record["url"]})
        report["tables"].append(table)
    if args.binary:
        candidate = (args.output.parent / "candidate-untack").resolve()
        candidate.write_bytes(args.binary.read_bytes())
        candidate.chmod(0o755)
        report["candidate_binary_sha256"] = hashlib.sha256(candidate.read_bytes()).hexdigest()
        if args.baseline:
            report["baseline_binary_sha256"] = hashlib.sha256(args.baseline.read_bytes()).hexdigest()
        report["generated_fixtures"] = []
        fixtures = args.output.parent / "generated-fixtures"
        fixtures.mkdir(exist_ok=True)
        def record_bytes(kind, payload):
            return struct.pack("<HH", kind, len(payload)) + payload
        def fixture(page, payload):
            label = record_bytes(4, bytes(7) + bytes([len(payload)]) + payload)
            data = record_bytes(9, b"\0\0\x10\0") + record_bytes(0x42, struct.pack("<H", page)) + label + record_bytes(10, b"")
            return data, label
        examples = {437: bytes([0x80,0x82]), 850: bytes([0x80,0x82]), 864: b"%", 866: bytes([0x8f,0xe0,0xa8,0xa2,0xa5,0xe2]), 10006: bytes([0x9c,0xaf]), 10010: bytes([0xae,0xaf]), 10029: bytes([0x81]), 10079: bytes([0xbd,0xdb]), 10081: bytes([0xde,0xdf]), 10082: bytes([0xae,0xaf])}
        def run(binary, path):
            result = subprocess.run([str(binary), "extract", str(path)], capture_output=True, text=True, timeout=30)
            return result.returncode, json.loads(result.stdout or result.stderr)
        for record in records:
            page = record["codepage"]
            values = expected_maps[page]
            payload = examples.get(page, bytes([next(b for b in range(128,256) if b in values)]))
            data, label = fixture(page, payload)
            path = (fixtures / f"generated-biff2-cp{page}.bin").resolve()
            path.write_bytes(data)
            status, current = run(candidate, path)
            expected_text = "".join(chr(values[b]) for b in payload)
            assert status in (0,2) and "sheets" in current, current
            cell = current["sheets"][0]["cells"][0]
            assert cell["stored"]["value"] == {"type":"string", "value":expected_text}, page
            assert bytes.fromhex(cell["binary_source"]["raw_hex"]) == label, page
            item = {"fixture_kind":"generated_biff2_bytes_not_original", "codepage":page, "sha256":hashlib.sha256(data).hexdigest(), "text_bytes_hex":payload.hex(), "decoded_text":expected_text, "source_record_preserved":True}
            if args.baseline:
                _, previous = run(args.baseline.resolve(), path)
                assert "error" in previous and "unsupported" in json.dumps(previous), previous
                item["baseline"] = previous["error"]
            report["generated_fixtures"].append(item)
            if len(values) < 256:
                undefined = next(b for b in range(256) if b not in values)
                data, _ = fixture(page, bytes([undefined]))
                path = (fixtures / f"generated-biff2-cp{page}-undefined.bin").resolve()
                path.write_bytes(data)
                _, failure = run(candidate, path)
                assert "error" in failure and "undefined byte" in json.dumps(failure), failure
                item["undefined_byte_rejected"] = undefined
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"tables": len(records), "primary_checks": report["checks"], "primary_mismatches": len(report["primary_mismatches"]), "secondary_variant_differences": len(report["secondary_variant_differences"])}, indent=2))
    return bool(report["primary_mismatches"])


if __name__ == "__main__":
    raise SystemExit(main())
