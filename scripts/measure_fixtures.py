#!/usr/bin/env python3
"""Measure retained package bytes and sparse XML records without a spreadsheet backend."""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import xml.etree.ElementTree as ET
import zipfile

ROOT = Path(__file__).resolve().parents[1]
M = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
REPRESENTATIVES = {
    "sadari": "983cd9b1479bbf31577a3ef1132657a63c129b8441662b9cb5d96c26b86d102c",
    "random-name-picker": "542caa9a46b94a34f78f9cbf2522b43dfa12dc0e1b9a25188af5f39eadd27da0",
    "2048": "d1f772447c259665bbc45f8ed0ee1e82f0e60de7661deeaed7ab8a16fa73e34d",
    "heritage-date": "01f95dd4c12bd0eb8c892b99b84178661cf8c561ff827014c5ad3038896fb7ac",
    "government-contract": "14e61d5db091195d7c17ec94db0f4bd8347014461d33842a2d72ff69480f3d74",
    "government-field-trip": "3e91685e427633ff51ba369722031a38ec27a9306153e9cad080a3cbf746ea84",
    "olympic-errors": "cdc9f478dcf4876f29a02db6d800c97718ad3f7fc5e4c3cdb38a820287265a56",
}


def measure(path: Path) -> dict:
    result = {"sha256": hashlib.sha256(path.read_bytes()).hexdigest(), "compressed_bytes": path.stat().st_size,
              "explicit_cell_count": 0, "formula_count": 0, "shared_string_count": 0,
              "shared_strings_xml_bytes": 0, "shared_strings_decoded_utf8_bytes": 0,
              "worksheet_inline_and_cache_string_utf8_bytes": 0, "formula_utf8_bytes": 0,
              "largest_single_string_utf8_bytes": 0}
    with zipfile.ZipFile(path) as archive:
        infos = archive.infolist()
        result["zip_entries"] = len(infos)
        result["expanded_bytes"] = sum(part.file_size for part in infos)
        result["largest_part_bytes"] = max(part.file_size for part in infos)
        result["largest_xml_part_bytes"] = max(part.file_size for part in infos if part.filename.endswith(".xml"))
        workbook = ET.fromstring(archive.read("xl/workbook.xml"))
        result["sheet_count"] = len(workbook.findall(f"{M}sheets/{M}sheet"))
        for part in infos:
            if part.filename == "xl/sharedStrings.xml":
                result["shared_strings_xml_bytes"] = part.file_size
                with archive.open(part) as stream:
                    for _, element in ET.iterparse(stream, events=("end",)):
                        if element.tag == M + "si":
                            # OOXML rich strings concatenate t nodes, not all itertext.
                            value = "".join(node.text or "" for node in element.iter(M + "t"))
                            length = len(value.encode("utf-8"))
                            result["shared_string_count"] += 1
                            result["shared_strings_decoded_utf8_bytes"] += length
                            result["largest_single_string_utf8_bytes"] = max(result["largest_single_string_utf8_bytes"], length)
                            element.clear()
            if part.filename.startswith("xl/worksheets/") and part.filename.endswith(".xml"):
                with archive.open(part) as stream:
                    for _, element in ET.iterparse(stream, events=("end",)):
                        if element.tag == M + "c":
                            result["explicit_cell_count"] += 1
                            formula = element.find(M + "f")
                            if formula is not None:
                                result["formula_count"] += 1
                                result["formula_utf8_bytes"] += len((formula.text or "").encode("utf-8"))
                            if element.get("t") == "inlineStr":
                                value = "".join(node.text or "" for node in element.iter(M + "t"))
                            elif element.get("t") == "str":
                                value_node = element.find(M + "v")
                                value = "" if value_node is None else value_node.text or ""
                            else:
                                value = ""
                            length = len(value.encode("utf-8"))
                            result["worksheet_inline_and_cache_string_utf8_bytes"] += length
                            result["largest_single_string_utf8_bytes"] = max(result["largest_single_string_utf8_bytes"], length)
                            element.clear()
                        elif element.tag == M + "row":
                            element.clear()
    result["decoded_string_and_formula_utf8_bytes"] = (result["shared_strings_decoded_utf8_bytes"] +
        result["worksheet_inline_and_cache_string_utf8_bytes"] + result["formula_utf8_bytes"])
    return result


def source_record(record: dict, identifier: str) -> dict:
    source_keys = ["collector", "original_filename", "source_page", "source_url", "retrieved_at", "license_status",
                   "provenance_notes", "repo", "archive_member", "archive_sha256", "source_usage_notice", "source_usage_notice_ko"]
    return {"id": identifier, "kind": "genuine_hancell", "sha256": record["sha256"], "local_path": record["local_path"],
            "producer": record["audit"]["producer"], "workbook_file_version": record["audit"].get("workbook_file_version", []),
            "redistribution_status": record["redistribution_status"], "binaries_distributed": False,
            "sources": [{key: source[key] for key in source_keys if key in source} for source in record["sources"]],
            "expected_format": "ooxml_workbook", "expected_support": "supported_cell_scope_with_inventory_diagnostics",
            "verification": "Original ZIP SHA256 and manually checked package XML; no HanCell runtime comparison",
            "expectations": f"fixtures/expected/genuine-{identifier}.json"}


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--corpus", type=Path, default=ROOT / "data" / "corpus")
    parser.add_argument("--output", type=Path, default=ROOT / "fixtures")
    arguments = parser.parse_args()
    records = [json.loads(line) for line in (arguments.corpus / "manifest.jsonl").read_text(encoding="utf-8").splitlines()]
    by_hash = {item["sha256"]: item for item in records}
    measurements = {}
    for record in records:
        original = arguments.corpus / "files" / f"{record['sha256']}.cell"
        measurement = measure(original)
        if measurement["sha256"] != record["sha256"]:
            raise SystemExit(f"Original input hash changed: {original}")
        measurements[record["sha256"]] = measurement
    fields = [key for key, value in next(iter(measurements.values())).items() if isinstance(value, int)]
    maxima = {}
    for field in fields:
        identity, maximum = max(measurements.items(), key=lambda item: item[1][field])
        maxima[field] = {"value": maximum[field], "sha256": identity}
    arguments.output.mkdir(parents=True, exist_ok=True)
    representatives = [{"id": name, **measurements[identity]} for name, identity in REPRESENTATIVES.items()]
    report = {"measurement_version": "1", "snapshot_date": "2026-10-15", "method": "Python standard-library ZIP metadata and streaming original XML; no spreadsheet backend",
              "string_count_method": "Unique shared strings plus inline/cache strings and formula text; not replicated per shared-string reference",
              "corpus_manifest_sha256": hashlib.sha256((arguments.corpus / "manifest.jsonl").read_bytes()).hexdigest(),
              "corpus_file_count": len(measurements), "corpus_compressed_bytes": sum(item["compressed_bytes"] for item in measurements.values()),
              "corpus_maxima": maxima, "representatives": representatives}
    (arguments.output / "measurements.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    genuine = {"fixture_manifest_version": "1", "snapshot_date": "2026-10-15", "selection": "Three PLAN baselines plus four additional findings, deduplicated to six SHA256 identities (2048 overlaps); one additional saved-error sample",
               "fixtures": [source_record(by_hash[identity], name) for name, identity in REPRESENTATIVES.items()]}
    (arguments.output / "genuine_manifest.json").write_text(json.dumps(genuine, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"Measured {len(measurements)} original packages; retained {len(REPRESENTATIVES)} deduplicated provenance records.")


if __name__ == "__main__":
    main()
