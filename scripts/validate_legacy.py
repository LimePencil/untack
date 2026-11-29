#!/usr/bin/env python3
"""Independent CLI validation on unchanged public legacy originals.

Requires only research-environment olefile/xlrd; neither is a production reader.
No workbook is executed, recalculated, modified, or converted.
"""
import argparse
import hashlib
from html.parser import HTMLParser
import json
from pathlib import Path
import re
import struct
import subprocess
import sys

from legacy_record_oracle import bof_version, records

ROOT = Path(__file__).resolve().parents[1]
PUBLIC = ROOT / "data/legacy-research/public"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def source_identity():
    paths = [ROOT / "Cargo.toml", ROOT / "Cargo.lock"]
    paths.extend(ROOT.glob("crates/*/Cargo.toml"))
    paths.extend(ROOT.glob("crates/*/src/**/*.rs"))
    files = {str(path.relative_to(ROOT)): sha(path.read_bytes()) for path in sorted(paths)}
    encoded = json.dumps(files, sort_keys=True, separators=(",", ":")).encode()
    return {"production_sources_sha256": sha(encoded), "files_sha256": files,
            "validator_sha256": sha(Path(__file__).read_bytes())}


class Text(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.parts = []

    def handle_data(self, data):
        self.parts.append(data)


def coordinate(address):
    letters, row = re.fullmatch(r"([A-Z]+)([1-9][0-9]*)", address).groups()
    column = 0
    for letter in letters:
        column = column * 26 + ord(letter) - ord("A") + 1
    return int(row), column


def address(row, column):
    letters = ""
    while column:
        column, digit = divmod(column - 1, 26)
        letters = chr(65 + digit) + letters
    return f"{letters}{row}"


def saved(cell):
    return (cell["formula"]["cache"]["value"] if cell.get("formula")
            else cell["stored"]["value"])


def run(binary, args, output):
    command = [str(binary), *map(str, args)]
    result = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            cwd=ROOT, timeout=30)
    output.write_bytes(result.stdout)
    output.with_suffix(output.suffix + ".stderr").write_bytes(result.stderr)
    assert result.returncode == 2, (command, result.returncode, result.stderr.decode(errors="replace"))
    return {"argv": command, "exit": result.returncode, "stdout_bytes": len(result.stdout),
            "stdout_sha256": sha(result.stdout), "stderr_bytes": len(result.stderr)}


def cell8_sheet_records(stream):
    sheet_ids = {}
    substreams = []
    sheet_records = {}
    active_rows = {}
    for offset, kind, payload in records(stream):
        if kind == 0x0809:
            substreams.append(offset)
        elif kind == 0x000a:
            substreams.pop()
        elif substreams == [0] and kind == 0x0085:
            sheet_offset, = struct.unpack_from("<I", payload)
            sheet_ids[sheet_offset] = f"sheet{len(sheet_ids) + 1}"
        elif substreams and substreams[-1] in sheet_ids:
            sheet = sheet_ids[substreams[-1]]
            if kind in (0x0006, 0x00bd, 0x00be, 0x00fd, 0x0201, 0x0203, 0x0204, 0x0205, 0x0208, 0x027e):
                active_rows[sheet], = struct.unpack_from("<I", payload)
            if kind == 0xb002:
                first, last = struct.unpack("<II", payload)
                if active_rows.get(sheet) != first or not first < last < 1_048_576:
                    continue
                active_rows[sheet] = last
            sheet_records[offset] = (sheet, kind)
    return sheet_records


def cited_source(document, sheet, cell_address):
    return {"file_hash": document["source"]["sha256"], "sheet_id": sheet["id"],
            "range": cell_address}


def evidence(document, original):
    import olefile

    with original.open("rb") as source:
        digest = hashlib.sha256()
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
        assert digest.hexdigest() == document["source"]["sha256"]
        source.seek(0)
        with olefile.OleFileIO(source) as compound:
            stream = compound.openstream("Workbook").read()
    cell8 = document["format"] == "han_cell2010_binary"
    proven = repeated = formula_count = same_cell_sources = other_sources = 0
    sheet_records = None
    for sheet in document["sheets"]:
        for cell in sheet["cells"]:
            raw = cell["binary_source"]
            assert raw["stream"] == "Workbook"
            offset = raw["offset"]
            record_id = int.from_bytes(stream[offset:offset + 2], "little")
            low = int.from_bytes(stream[offset + 2:offset + 4], "little")
            header = 6 if cell8 and low & 0x8000 else 4
            length = ((low & 0x7fff) | (int.from_bytes(stream[offset + 4:offset + 6], "little") << 15)
                      if header == 6 else low)
            assert record_id == raw["record_id"]
            value_bytes = bytes.fromhex(raw["raw_hex"])
            local = raw.get("raw_offset")
            payload = stream[offset + header:offset + header + length]
            row_width = 4 if cell8 else 2
            row = int.from_bytes(payload[:row_width], "little")
            if local is None:
                assert stream[offset:offset + header + length] == value_bytes
                column = int.from_bytes(payload[row_width:row_width + 2], "little")
            else:
                assert offset + header <= local <= local + len(value_bytes) <= offset + header + length
                assert stream[local:local + len(value_bytes)] == value_bytes
                stride = 6 if record_id == 0x00bd else 2
                assert record_id in [0x00bd, 0x00be] and len(value_bytes) == stride
                entry_offset = local - offset - header - row_width - 2
                assert entry_offset >= 0 and entry_offset % stride == 0
                column = int.from_bytes(payload[row_width:row_width + 2], "little") + entry_offset // stride
            physical_row, column = row + 1, column + 1
            logical_row, logical_column = coordinate(cell["address"])
            assert logical_column == column
            current_row = physical_row
            repetitions = [item for item in cell.get("derived", [])
                           if item["kind"] == "binary_row_repetition"]
            if repetitions:
                if sheet_records is None:
                    assert cell8 and bof_version(stream) == 0x1001
                    sheet_records = cell8_sheet_records(stream)
                assert sheet_records.get(offset) == (sheet["id"], record_id)
                previous_offset = offset
                for index, item in enumerate(repetitions):
                    repeat = item["value"]
                    repeat_offset = repeat["offset"]
                    assert previous_offset < repeat_offset and repeat_offset in sheet_records
                    owner, kind = sheet_records[repeat_offset]
                    assert owner == sheet["id"]
                    assert kind == repeat["record_id"] == 0xb002 and repeat["stream"] == "Workbook"
                    repeat_header = 6 if stream[repeat_offset + 3] & 0x80 else 4
                    repeat_payload_start = repeat_offset + repeat_header
                    repeat_end = repeat_payload_start + 8
                    assert bytes.fromhex(repeat["raw_hex"]) == stream[
                        repeat_offset:repeat_end]
                    first, last = struct.unpack("<II", stream[repeat_payload_start:repeat_end])
                    assert current_row == repeat["source_row"] == first + 1
                    assert repeat["last_row"] == last + 1 <= 1_048_576
                    source_address = address(current_row, column)
                    assert item["provenance"]["sources"] == [cited_source(document, sheet, source_address)]
                    next_row = (repetitions[index + 1]["value"]["source_row"]
                                if index + 1 < len(repetitions) else logical_row)
                    assert first + 1 < next_row <= last + 1
                    current_row, previous_offset = next_row, repeat_offset
                repeated += 1
            assert logical_row == current_row
            proven += 1
            formula = cell.get("formula")
            if formula:
                formula_count += 1
                assert record_id == 6 and formula["text"] == ""
                h = 8 if cell8 else 6
                tokens_len = int.from_bytes(payload[h + 14:h + 16], "little")
                attrs = formula["attributes"]
                assert bytes.fromhex(attrs["binary_cache_hex"]) == payload[h:h + 8]
                tokens = payload[h + 16:h + 16 + tokens_len]
                assert bytes.fromhex(attrs["binary_tokens_hex"]) == tokens
                assert formula["cache"]["freshness"] == "unknown"
                if formula.get("derived_expression"):
                    sources = formula["derived_expression"]["provenance"]["sources"]
                    physical_address = address(physical_row, column)
                    expected = [cited_source(document, sheet, physical_address)]
                    pointer = None
                    if tokens[:1] == b"\x01":
                        assert len(tokens) == row_width + 3
                        anchor_row = int.from_bytes(tokens[1:1 + row_width], "little") + 1
                        anchor_column = int.from_bytes(tokens[1 + row_width:], "little") + 1
                        pointer = address(anchor_row, anchor_column)
                    anchor = attrs.get("binary_repeat_source_group_anchor" if repetitions else "binary_group_anchor")
                    assert anchor == pointer
                    if anchor and anchor != physical_address:
                        expected.append(cited_source(document, sheet, anchor))
                    assert sources == expected
                    if not repetitions and len(expected) == 1:
                        same_cell_sources += 1
                    else:
                        other_sources += 1
    return {"cells_proven_against_original_workbook_stream": proven,
            "cells_proven_through_row_repetition": repeated,
            "formula_cache_and_token_bytes_proven": formula_count,
            "derived_expressions_with_same_cell_source": same_cell_sources,
            "derived_expressions_with_physical_or_group_sources": other_sources}


def compare_xlrd(document, original):
    import xlrd

    book = xlrd.open_workbook(original, formatting_info=True)
    assert document["date_system"] == ["excel1900", "excel1904"][book.datemode]
    assert book.sheet_names() == [sheet["name"] for sheet in document["sheets"]]
    checks = 0
    for observed, expected in zip(document["sheets"], book.sheets()):
        assert observed["visibility"] == ["visible", "hidden", "very_hidden"][expected.visibility]
        actual = {coordinate(cell["address"]): saved(cell) for cell in observed["cells"]
                  if saved(cell) and saved(cell)["type"] != "blank"}
        values = {}
        for row in range(expected.nrows):
            for col in range(expected.ncols):
                cell = expected.cell(row, col)
                if cell.ctype in [xlrd.XL_CELL_EMPTY, xlrd.XL_CELL_BLANK]:
                    continue
                if cell.ctype in [xlrd.XL_CELL_NUMBER, xlrd.XL_CELL_DATE]:
                    value = {"type": "number", "value": cell.value}
                elif cell.ctype == xlrd.XL_CELL_TEXT:
                    value = {"type": "string", "value": cell.value}
                elif cell.ctype == xlrd.XL_CELL_BOOLEAN:
                    value = {"type": "boolean", "value": bool(cell.value)}
                elif cell.ctype == xlrd.XL_CELL_ERROR:
                    value = {"type": "error", "value": xlrd.error_text_from_code[cell.value]}
                else:
                    raise AssertionError(cell)
                values[(row + 1, col + 1)] = value
        assert actual == values, {"sheet": observed["name"],
                                  "unexpected": {str(k): v for k, v in actual.items() if values.get(k) != v},
                                  "missing": {str(k): v for k, v in values.items() if actual.get(k) != v}}
        checks += len(values)
        merged = sorted((r0 + 1, c0 + 1, r1, c1) for r0, r1, c0, c1 in expected.merged_cells)
        actual_merged = []
        for merge in observed["merges"]:
            first, _, last = merge["range"].partition(":")
            actual_merged.append((*coordinate(first), *coordinate(last or first)))
        assert sorted(actual_merged) == merged
    return {"independent_reader": f"xlrd {xlrd.__version__}", "saved_values_compared": checks,
            "all_nonblank_coordinates_and_typed_values_equal": True, "sheet_visibility_and_merges_equal": True}


def validate(binary, output_dir):
    output_dir.mkdir(parents=True, exist_ok=True)
    initial_binary = sha(binary.read_bytes())
    report = {"binary": str(binary), "binary_sha256": initial_binary,
              "source_identity": source_identity(), "documents": []}
    for line in (PUBLIC / "manifest.jsonl").read_text().splitlines():
        item = json.loads(line)
        original = ROOT / item["path"]
        raw = original.read_bytes()
        assert len(raw) == item["size_bytes"] and sha(raw) == item["sha256"]
        stem = item["sha256"]
        canonical = output_dir / f"{stem}.json"
        extracted = run(binary, ["extract", original, "--format", "json"], canonical)
        document = json.loads(canonical.read_bytes())
        assert document["source"]["sha256"] == item["sha256"]
        assert document["source"]["size_bytes"] == len(raw)
        assert document["extractor"]["backend"] == "sparse-legacy-records"
        assert document["extraction_status"] == "partial"
        assert any(c["feature"] == "legacy_extension_records" and c["status"] == "present_but_unsupported"
                   for c in document["coverage"])
        markdown = output_dir / f"{stem}.md"
        exported = run(binary, ["export", original], markdown)
        md = markdown.read_text()
        assert md and "binary_record_hex" not in md and "legacy_extensions" not in md
        views = []
        for sheet in document["sheets"]:
            values = [coordinate(cell["address"]) for cell in sheet["cells"]
                      if saved(cell) and saved(cell)["type"] != "blank"]
            first = (min(r for r, _ in values), min(c for _, c in values)) if values else (1, 1)
            last = (max(r for r, _ in values), max(c for _, c in values)) if values else (1, 1)
            while True:
                prior = first, last
                for merge in sheet["merges"]:
                    a, _, z = merge["range"].partition(":")
                    a, z = coordinate(a), coordinate(z or a)
                    if not (z[0] < first[0] or z[1] < first[1] or a[0] > last[0] or a[1] > last[1]):
                        first = min(first[0], a[0]), min(first[1], a[1])
                        last = max(last[0], z[0]), max(last[1], z[1])
                if prior == (first, last):
                    break
            table_range = f"{address(*first)}:{address(*last)}"
            html = output_dir / f"{stem}.{sheet['id']}.html"
            receipt = output_dir / f"{stem}.{sheet['id']}.view.json"
            view = run(binary, ["view", original, "--sheet", sheet["id"], "--range", table_range,
                                "--max-rows", "1024", "--max-columns", "64", "--max-output-bytes", "8388608",
                                "--output", html], receipt)
            rendered = html.read_text()
            assert "<!doctype html>" in rendered.lower()
            assert f"sha256:{stem}!{sheet['id']}!" in rendered
            parser = Text()
            parser.feed(rendered)
            html_text = "".join(parser.parts)
            string_checks = 0
            for cell in sheet["cells"]:
                value = saved(cell)
                if value and value["type"] == "string" and value["value"]:
                    expected = value["value"].replace("\r\n", "\n").replace("\r", "\n")
                    assert expected in html_text, (sheet["name"], cell["address"], expected)
                    string_checks += 1
            drawing_checks = 0
            for drawing in sheet.get("drawing_text", []):
                for paragraph in drawing["paragraphs"]:
                    if paragraph:
                        assert paragraph in html_text and paragraph in md
                        drawing_checks += 1
            metadata = json.loads(receipt.read_bytes())
            expected_merges = 0
            for merge in sheet["merges"]:
                a, _, z = merge["range"].partition(":")
                a, z = coordinate(a), coordinate(z or a)
                expected_merges += first[0] <= a[0] <= z[0] <= last[0] and first[1] <= a[1] <= z[1] <= last[1]
            assert metadata["presentation"]["rendered_merges"] == expected_merges
            views.append({"sheet": sheet["name"], "range": table_range, "command": view,
                          "html_bytes": html.stat().st_size, "html_sha256": sha(html.read_bytes()),
                          "saved_strings_verified_in_html": string_checks,
                          "drawing_paragraphs_verified_in_html_and_markdown": drawing_checks,
                          "rendered_merges_verified": expected_merges})
        row = {"sha256": stem, "original_filename": item["original_filename"],
               "sheets": [{"name": s["name"], "cells": len(s["cells"]),
                           "populated": sum(bool(saved(c)) and saved(c)["type"] != "blank" for c in s["cells"]),
                           "formulas": sum(bool(c.get("formula")) for c in s["cells"]),
                           "merges": len(s["merges"]), "drawings": len(s.get("drawing_text", []))} for s in document["sheets"]],
               "extract": extracted, "markdown": exported, "html_views": views,
               "source_evidence": evidence(document, original)}
        if original.suffix == ".nxl":
            row["independent_scalar_comparison"] = compare_xlrd(document, original)
        report["documents"].append(row)
    assert sha(binary.read_bytes()) == initial_binary, "binary changed during validation"
    assert source_identity() == report["source_identity"], "production sources changed during validation"
    public = subprocess.run([sys.executable, str(ROOT / "scripts/verify_legacy_public_content.py"),
                             "--extraction-json", str(output_dir / "fd446c1a00e9a6df5a2d79bb6df5e744e76df3efea95e96785e3f65746748dbb.json"),
                             "--itq-extraction-json", str(output_dir / "16e1a8d7fc9724c30461f7b8074c00efdce04e4eba502d669a6b34e9f6a1d82b.json"),
                             "--oracle-output", str(output_dir / "oracle_maplestory_html.json"),
                             "--report", str(output_dir / "public_oracle_report.json")], cwd=ROOT,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30)
    assert public.returncode == 0, public.stderr.decode(errors="replace")
    report["independent_public_content_oracles"] = json.loads(public.stdout)
    (output_dir / "validation.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print(json.dumps({"binary_sha256": initial_binary, "documents": len(report["documents"]),
                      "public_oracles": report["independent_public_content_oracles"], "report": str(output_dir / "validation.json")}, ensure_ascii=False))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/untack")
    parser.add_argument("--output", "--output-dir", dest="output_dir", type=Path, default=ROOT / "data/legacy-review/debug")
    args = parser.parse_args()
    validate(args.binary.resolve(), args.output_dir.resolve())
