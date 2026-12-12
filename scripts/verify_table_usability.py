#!/usr/bin/env python3
"""Check compact reads, populated previews and export receipts on genuine inputs.

Original ZIP/XML supplies the formula/merge oracle. This is a scripted check,
not an agent-answer evaluation or a native rendering comparison.
"""
import argparse
import hashlib
import json
import subprocess
from html.parser import HTMLParser
from pathlib import Path
from zipfile import ZipFile
import xml.etree.ElementTree as ET

from measure_genuine_tables import contains, oracle

ROOT = Path(__file__).resolve().parents[1]
NS = {"s": "http://schemas.openxmlformats.org/spreadsheetml/2006/main"}


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class Presentation(HTMLParser):
    def __init__(self):
        super().__init__()
        self.dates = 0
        self.merges = 0
        self.values = []
        self.in_value = False

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "details" and attrs.get("class") == "date-evidence":
            self.dates += 1
        if tag == "td" and ("rowspan" in attrs or "colspan" in attrs):
            self.merges += 1
        if tag == "span" and attrs.get("class") == "value":
            self.in_value = True

    def handle_endtag(self, tag):
        if tag == "span":
            self.in_value = False

    def handle_data(self, data):
        if self.in_value:
            self.values.append(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    manifest = {r["id"]: r for r in json.loads(
        (ROOT / "fixtures/genuine_manifest.json").read_text())["fixtures"]}
    commands = []

    def run(binary, operation, path, *extra):
        argv = [str(binary.resolve()), operation, str(path), *extra]
        result = subprocess.run(argv, capture_output=True, timeout=90)
        assert result.returncode in (0, 2), result.stderr.decode()
        assert not result.stderr
        response = json.loads(result.stdout)
        commands.append({"argv": argv, "exit_code": result.returncode,
                         "stdout_bytes": len(result.stdout), "response": response})
        return response, result.stdout, result.returncode

    checks = []
    cases = [
        ("heritage-date", "대한민국 문화유산", "C2:I9", "xl/worksheets/sheet1.xml"),
        ("government-contract", "입력하기", "B6:O9", "xl/worksheets/sheet1.xml"),
        ("government-field-trip", "기초자료", "A1:K29", "xl/worksheets/sheet3.xml"),
    ]
    for fixture, sheet, region, part in cases:
        record = manifest[fixture]
        path = ROOT / record["local_path"]
        assert digest(path) == record["sha256"]
        sid, original, _ = oracle(path, sheet)
        flags = ("--sheet", sheet, "--range", region)
        full, full_bytes, status = run(args.binary, "read", path, *flags, "--page-size", "1000")
        _, old_bytes, old_status = run(args.baseline, "read", path, *flags, "--page-size", "1000")
        assert full_bytes == old_bytes and status == old_status
        compact, compact_bytes, _ = run(args.binary, "read", path, *flags, "--page-size", "1000", "--cells-only")
        assert compact["items"] == [i for i in full["items"] if i["kind"] == "cell"]
        assert compact["continuation"] is None
        assert compact["read_scope"]["sheet_id"] == sid
        assert compact["read_scope"]["range"] == region
        for key in ("file_hash", "coverage", "include_hidden", "extraction_status"):
            assert compact[key] == full[key]
        for item in compact["items"]:
            node = original[item["data"]["address"]]
            formula = node.find("s:f", NS)
            if formula is not None:
                assert item["data"]["formula"]["text"] == (formula.text or "")
            else:
                assert item["data"]["formula"] is None
            assert item["source"]["file_hash"] == record["sha256"]
        target = args.output / (fixture + ".html")
        receipt, _, code = run(args.binary, "read-table", path, *flags,
                              "--format", "html", "--formula-view", "saved-values",
                              "--max-output-bytes", str(256 * 1024),
                              "--output", str(target.resolve()))
        assert receipt["saved"] is True and receipt["bytes"] == target.stat().st_size
        assert code == 2 and receipt["exit_status_reason"] == "partial_workbook_extraction"
        assert receipt["source"] == {"file_hash": record["sha256"], "sheet_id": sid, "range": region}
        document = Presentation()
        document.feed(target.read_text())
        summary = receipt["presentation"]
        assert summary["normalized_date_cells"] == document.dates
        assert summary["rendered_merges"] == document.merges
        assert summary["formulas_evaluated"] is False
        assert summary["date_display"] == "normalized_calendar_where_supported"
        formulas = sum(c.find("s:f", NS) is not None for a, c in original.items() if contains(region, a))
        assert summary["original_formula_records"] == formulas
        with ZipFile(path) as archive:
            tree = ET.fromstring(archive.read(part))
        merges = [m.get("ref") for m in tree.findall("s:mergeCells/s:mergeCell", NS)
                  if contains(region, m.get("ref").split(":")[0])]
        assert summary["rendered_merges"] == len(merges)
        covered = sum(any(contains(m, a) and a != m.split(":")[0] for m in merges)
                      for a in original if contains(region, a))
        assert summary["covered_stored_cells"] == covered
        if fixture == "heritage-date":
            assert "1948-08-15" in document.values and "2016-10-20" in document.values
            assert "24903" in document.values and document.dates == 2
            assert original["E5"].find("s:v", NS).text == "17760"
            assert original["E6"].find("s:v", NS).text == "42663"
        preview_check = None
        if fixture == "government-contract":
            discovery, _, _ = run(args.binary, "tables", path, "--sheet", sheet)
            candidate = next(c for c in discovery["candidates"] if c["source"]["range"] == "B6:O506")
            assert candidate["preview_range"]["range"] == "B6:O9"
            outside = [c for a, c in original.items()
                       if contains("B6:O506", a) and not contains("B6:O9", a)]
            assert candidate["preview_omitted_stored_cells"] == len(outside)
            assert candidate["preview_omitted_formulas"] == sum(c.find("s:f", NS) is not None for c in outside)
            preview_check = {key: candidate[key] for key in (
                "source", "preview_range", "preview_omitted_stored_cells", "preview_omitted_formulas")}
        checks.append({"fixture": fixture, "source_sha256": record["sha256"],
                       "range": region, "ordinary_read_identical_to_baseline": True,
                       "cells_verified": len(compact["items"]), "full_read_bytes": len(full_bytes),
                       "cells_only_bytes": len(compact_bytes), "presentation": summary,
                       "export_sha256": digest(target), "preview_check": preview_check})
    report = {"method": __doc__, "binary_sha256": digest(args.binary),
              "baseline_sha256": digest(args.baseline), "checks": checks}
    (args.output / "commands.json").write_text(json.dumps(commands, ensure_ascii=False, indent=2) + "\n")
    (args.output / "results.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
