#!/usr/bin/env python3
"""Audit standard OOXML data-validation metadata against unchanged corpus XML and openpyxl.

Run using a Python environment with openpyxl installed. Source files are never
rewritten. XML is the authority; openpyxl is a secondary semantic cross-check.
"""
import argparse
import hashlib
import json
import pathlib
import re
import subprocess
import warnings
import xml.etree.ElementTree as ET

NS = "http://schemas.openxmlformats.org/spreadsheetml/2006/main"
STRICT_NS = "http://purl.oclc.org/ooxml/spreadsheetml/main"
STANDARD = {NS, STRICT_NS}


def name(element):
    if element.tag.startswith("{"):
        ns, local = element.tag[1:].split("}", 1)
        return ns, local
    return None, element.tag


def children(element, local):
    return [c for c in element if name(c)[0] in STANDARD and name(c)[1] == local]


def assert_ranges(stored, lexical):
    from openpyxl.utils.cell import range_boundaries, get_column_letter
    parsed, invalid = [], []
    for token in re.split(r"[ \t\r\n]+", lexical or ""):
        if not token:
            continue
        try:
            first_col, first_row, last_col, last_row = range_boundaries(token)
            if not (1 <= first_col <= last_col <= 16384 and 1 <= first_row <= last_row <= 1048576):
                raise ValueError(token)
            first = f"{get_column_letter(first_col)}{first_row}"
            last = f"{get_column_letter(last_col)}{last_row}"
            parsed.append(first if first == last else f"{first}:{last}")
        except (ValueError, TypeError):
            invalid.append(token)
    assert stored["sqref"] == lexical
    assert stored["ranges"] == parsed
    assert stored.get("invalid_references", []) == invalid


def source_element(element):
    ns, local = name(element)
    return {"namespace": ns, "name": local, "attributes": dict(element.attrib),
            "text": (element.text or "") + "".join(c.tail or "" for c in element), "children": [source_element(c) for c in element]}


def element_equal(model, source):
    assert model["namespace"] == source["namespace"]
    assert model["name"] == source["name"]
    assert model["attributes"] == source["attributes"]
    # XML tree direct text contains all direct text nodes, not only .text.
    direct = source["text"]
    assert model["text"] == direct
    assert len(model.get("children", [])) == len(source["children"])
    for a, b in zip(model.get("children", []), source["children"]):
        element_equal(a, b)


def extract(binary, path, limits_path):
    result = subprocess.run([str(binary), "extract", str(path), "--max-output-bytes", "268435456", "--limits", str(limits_path)],
                            capture_output=True, timeout=90)
    if result.returncode not in (0, 2):
        raise RuntimeError((result.stderr or result.stdout).decode(errors="replace")[:500])
    decoded = json.loads(result.stdout)
    if "sheets" not in decoded:
        raise RuntimeError(str(decoded)[:500])
    return decoded


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--corpus", type=pathlib.Path, default=pathlib.Path("data/all-spreadsheets-20261019/xlsx"))
    parser.add_argument("--binary", type=pathlib.Path, default=pathlib.Path("target/debug/untack"))
    parser.add_argument("--baseline", type=pathlib.Path, default=pathlib.Path("data/full-features-20261019/baseline-hancell"))
    parser.add_argument("--output", type=pathlib.Path, default=pathlib.Path("data/full-features-20261019/rules/audit.json"))
    args = parser.parse_args()
    args.output.parent.mkdir(parents=True, exist_ok=True)
    limits_path = (args.output.parent / "limits.json").resolve()
    limits_path.write_text(json.dumps({"max_output_bytes": 268435456, "max_processing_millis": 120000}) + "\n")
    current_binary = (args.output.parent / "current-untack").resolve()
    current_binary.write_bytes(args.binary.read_bytes())
    current_binary.chmod(0o755)
    import zipfile
    import openpyxl
    manifest = json.loads((args.corpus / "manifest.json").read_text())
    report = {"scope": "Saved standard SpreadsheetML data-validation metadata; no formula evaluation, rule application, calculation",
              "authorities": ["https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.datavalidation"],
              "openpyxl_version": openpyxl.__version__, "binary_sha256": hashlib.sha256(current_binary.read_bytes()).hexdigest(), "baseline_sha256": hashlib.sha256(args.baseline.read_bytes()).hexdigest(), "corpus_files": len(manifest["files"]), "files": [], "mismatches": []}
    total = {"validation_rules": 0,
             "source_sha256_checked": 0,
             "openpyxl_sheets_compared": 0, "standard_rule_attribute_maps": 0}
    for entry in manifest["files"]:
        path = args.corpus / entry["path"]
        data = path.read_bytes()
        assert hashlib.sha256(data).hexdigest() == entry["sha256"], path
        total["source_sha256_checked"] += 1
        try:
            with zipfile.ZipFile(path) as archive:
                worksheets = {}
                for part in archive.namelist():
                    if not part.endswith(".xml"):
                        continue
                    if "/worksheets/" in part:
                        source = ET.fromstring(archive.read(part))
                        if children(source, "dataValidations"):
                            worksheets[part] = source
        except (zipfile.BadZipFile, ET.ParseError):
            continue
        if not worksheets:
            continue
        item = {**entry, "source_xml_sheets": len(worksheets), "validation_rules": 0, "sheets": []}
        try:
            current = extract(current_binary, path.resolve(), limits_path)
            baseline = extract(args.baseline.resolve(), path.resolve(), limits_path)
            item["baseline_coverage"] = {c["feature"]: c["status"] for c in baseline["coverage"]
                                         if c["feature"] == "data_validation"}
            item["current_coverage"] = {c["feature"]: c["status"] for c in current["coverage"]
                                        if c["feature"] == "data_validation"}
            assert not any(s.get("data_validations") for s in baseline["sheets"])
            for sheet in current["sheets"]:
                if sheet["part"] not in worksheets:
                    continue
                source = worksheets[sheet["part"]]
                proof = {"name": sheet["name"], "part": sheet["part"], "validations": []}
                dvs = children(source, "dataValidations")
                model_dvs = sheet.get("data_validations")
                assert bool(dvs) == bool(model_dvs)
                if dvs:
                    assert len(dvs) == 1
                    assert dvs[0].attrib == model_dvs["attributes"]
                    rules = children(dvs[0], "dataValidation")
                    assert len(rules) == len(model_dvs["rules"])
                    for rule, saved in zip(rules, model_dvs["rules"]):
                        assert rule.attrib == saved["attributes"]
                        assert_ranges(saved["references"], rule.get("sqref"))
                        for key in ("formula1", "formula2"):
                            found = children(rule, key)
                            assert saved[key] == (found[0].text or "" if found else None)
                        total["standard_rule_attribute_maps"] += 1
                    proof["validations"] = [source_element(c) for c in rules]
                    item["validation_rules"] += len(rules)
                item["sheets"].append(proof)
            with warnings.catch_warnings(record=True) as seen:
                warnings.simplefilter("always")
                try:
                    secondary = openpyxl.load_workbook(path, data_only=False, read_only=False, keep_links=False)
                    for sheet in current["sheets"]:
                        if sheet["part"] not in worksheets:
                            continue
                        other = secondary[sheet["name"]]
                        # XML source order and openpyxl insertion order agree for
                        # ordinary rule scopes; compare independent formulas/counts.
                        validations = sheet.get("data_validations")
                        original_dvs = validations["rules"] if validations else []
                        secondary_dvs = other.data_validations.dataValidation
                        assert len(original_dvs) == len(secondary_dvs), f"Original XML has {len(original_dvs)} validation rules; openpyxl retained {len(secondary_dvs)}"
                        for a, b in zip(original_dvs, secondary_dvs):
                            assert a["validation_type"] == b.type
                            assert a["formula1"] == b.formula1
                            assert a["formula2"] == b.formula2
                        total["openpyxl_sheets_compared"] += 1
                    secondary.close()
                    item["openpyxl"] = "agree"
                except Exception as error:
                    item["openpyxl"] = {"unavailable_or_divergent": f"{type(error).__name__}: {error}"}
                item["openpyxl_warnings"] = [str(w.message) for w in seen]
            for key in ("validation_rules",):
                total[key] += item[key]
            assert hashlib.sha256(path.read_bytes()).hexdigest() == entry["sha256"]
            item["source_xml_comparison"] = "agree"
        except Exception as error:
            item["source_xml_comparison"] = f"{type(error).__name__}: {error}"
            report["mismatches"].append({"path": entry["path"], "error": item["source_xml_comparison"]})
        report["files"].append(item)
        print(entry["path"], item["source_xml_comparison"], flush=True)
    report["totals"] = total
    report["feature_workbooks"] = len(report["files"])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print(json.dumps({k: v for k, v in report.items() if k != "files"}, ensure_ascii=False, indent=2))
    return bool(report["mismatches"])


if __name__ == "__main__":
    raise SystemExit(main())
