#!/usr/bin/env python3
"""Compare x14/xm rule metadata against hash-pinned, unchanged original XML.

This oracle uses Python's XML parser independently from the Rust implementation.
It compares physical extension records separately from their standard fallbacks.
"""
import argparse
import hashlib
import json
import re
from pathlib import Path
import subprocess
import xml.etree.ElementTree as ET
import zipfile

X14 = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"
XM = "http://schemas.microsoft.com/office/excel/2006/main"
XR = "http://schemas.microsoft.com/office/spreadsheetml/2014/revision"
XMLNS = "http://www.w3.org/2000/xmlns/"


def nodes(parent, namespace, name):
    return parent.findall(f"{{{namespace}}}{name}")


def text(parent, namespace, name):
    child = parent.find(f"{{{namespace}}}{name}")
    return None if child is None else child.text or ""


def expected_ranges(lexical):
    valid, invalid = [], []
    def address(value):
        match = re.fullmatch(r"\$?([A-Za-z]+)\$?([1-9][0-9]*)", value)
        if not match:
            raise ValueError(value)
        column = 0
        for char in match[1].upper():
            column = column * 26 + ord(char) - ord("A") + 1
        row = int(match[2])
        if not (1 <= column <= 16384 and 1 <= row <= 1048576):
            raise ValueError(value)
        return row, column, match[1].upper() + str(row)
    for token in re.split(r"[ \t\r\n]+", lexical or ""):
        if not token:
            continue
        try:
            pieces = token.split(":")
            if len(pieces) not in (1, 2):
                raise ValueError(token)
            first = address(pieces[0])
            last = address(pieces[-1])
            if first[0] > last[0] or first[1] > last[1]:
                raise ValueError(token)
            valid.append(first[2] if first == last else first[2] + ":" + last[2])
        except ValueError:
            invalid.append(token)
    return valid, invalid


def extension_uri(source, parents):
    current = source
    while current in parents:
        current = parents[current]
        if current.tag in ("{http://schemas.openxmlformats.org/spreadsheetml/2006/main}ext", "{http://purl.oclc.org/ooxml/spreadsheetml/main}ext"):
            return current.get("uri")
    return None


def attrs(value):
    return {k: v for k, v in value.items() if not k.startswith("{" + XMLNS + "}") and k != "xmlns"}


def tree(node):
    namespace, local = node.tag[1:].split("}", 1) if node.tag.startswith("{") else (None, node.tag)
    return {"namespace": namespace, "name": local, "attributes": attrs(node.attrib),
            "text": (node.text or "") + "".join(c.tail or "" for c in node), "children": [tree(c) for c in node]}


def normalized_tree(value):
    return {"namespace": value["namespace"], "name": value["name"], "attributes": attrs(value["attributes"]),
            "text": value["text"], "children": [normalized_tree(c) for c in value.get("children", [])]}


def workbook(binary, path, limits):
    result = subprocess.run([str(binary), "extract", str(path), "--limits", str(limits),
                             "--max-output-bytes", "268435456"], capture_output=True, timeout=150)
    if result.returncode not in (0, 2):
        raise RuntimeError((result.stderr or result.stdout).decode(errors="replace")[:500])
    value = json.loads(result.stdout)
    if "sheets" not in value:
        raise RuntimeError(str(value)[:500])
    return value


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inputs", type=Path, default=Path("data/older-extensions-20261019/corpus/routes/sheet_rules.json"))
    parser.add_argument("--binary", type=Path, default=Path("target/debug/untack"))
    parser.add_argument("--baseline", type=Path, default=Path("data/older-extensions-20261019/baseline-hancell"))
    parser.add_argument("--output", type=Path, default=Path("data/validation-audits/x14/audit.json"))
    args = parser.parse_args()
    args.output.parent.mkdir(parents=True, exist_ok=True)
    snapshot = (args.output.parent / "candidate-untack").resolve()
    snapshot.write_bytes(args.binary.read_bytes())
    snapshot.chmod(0o755)
    limits = (args.output.parent / "limits.json").resolve()
    limits.write_text(json.dumps({"max_output_bytes": 268435456, "max_processing_millis": 120000}) + "\n")
    report = {"scope": "Stored x14 data validation and xm formulas/ranges; no rendering, rule application, or calculation",
              "authorities": [
                  "https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/025ea6e4-ad42-43ea-a016-16f4e4688ac8",
                  "https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/15094f93-f587-4f4e-be74-1fbdc93da768",
                  "https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/89029dfc-1ca8-4ff9-afe0-46f9454d09c6",
                  "https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/88c5ca0a-3a34-4fad-8c91-fdb4550d3fe1"],
              "candidate_sha256": hashlib.sha256(snapshot.read_bytes()).hexdigest(),
              "baseline_sha256": hashlib.sha256(args.baseline.read_bytes()).hexdigest(),
              "files": [], "mismatches": [], "checks": 0,
              "totals": {"validation_groups": 0, "validation_rules": 0}}

    def check(location, expected, actual):
        report["checks"] += 1
        if expected != actual:
            report["mismatches"].append({"location": location, "expected": expected, "actual": actual})

    for entry in json.loads(args.inputs.read_text())["inputs"]:
        path = Path(entry["path"]).resolve()
        assert hashlib.sha256(path.read_bytes()).hexdigest() == entry["sha256"], path
        file = {"id": entry["id"], "path": entry["path"], "sha256": entry["sha256"], "sheets": []}
        before = len(report["mismatches"])
        try:
            current = workbook(snapshot, path, limits)
            baseline = workbook(args.baseline.resolve(), path, limits)
            file["baseline_extension_groups"] = sum(len(s.get("data_validation_extensions", [])) for s in baseline["sheets"])
            check(entry["id"] + "/baseline_new_fields", 0, file["baseline_extension_groups"])
            with zipfile.ZipFile(path) as archive:
                for sheet in current["sheets"]:
                    if sheet["part"] not in archive.namelist():
                        continue
                    root = ET.fromstring(archive.read(sheet["part"]))
                    # Original route fixtures contain no AlternateContent rules;
                    # synthetic tests independently exercise selected branches.
                    parents = {child: parent for parent in root.iter() for child in parent}
                    core_ns = root.tag[1:].split("}", 1)[0]
                    validation_ids = {}
                    for container in nodes(root, core_ns, "dataValidations"):
                        for ri, rule in enumerate(nodes(container, core_ns, "dataValidation")):
                            key = rule.get(f"{{{XR}}}uid", "").strip(" \t\r\n").lower()
                            if key:
                                validation_ids.setdefault(key, []).append(ri)
                    source_dvs = root.findall(f".//{{{X14}}}dataValidations")
                    dvs = sheet.get("data_validation_extensions", [])
                    loc = entry["id"] + "/" + sheet["part"]
                    check(loc + "/DV_groups", len(source_dvs), len(dvs))
                    proof = {"part": sheet["part"], "validation_groups": []}
                    for index, (source, stored) in enumerate(zip(source_dvs, dvs)):
                        group = stored["validations"]
                        here = f"{loc}/DV[{index}]"
                        check(here + "/namespace", X14, stored["source_namespace"])
                        check(here + "/extension_uri", extension_uri(source, parents), stored["extension_uri"])
                        check(here + "/attributes", source.attrib, attrs(group["attributes"]))
                        source_rules = nodes(source, X14, "dataValidation")
                        check(here + "/rules", len(source_rules), len(group["rules"]))
                        for ri, (rule, saved, metadata) in enumerate(zip(source_rules, group["rules"], stored["rule_metadata"])):
                            point = f"{here}/rule[{ri}]"
                            check(point + "/attributes", rule.attrib, attrs(saved["attributes"]))
                            check(point + "/uid", rule.get(f"{{{XR}}}uid"), metadata["source_uid"])
                            check(point + "/standard_fallbacks", validation_ids.get(rule.get(f"{{{XR}}}uid", "").strip(" \t\r\n").lower(), []), metadata["standard_fallbacks"])
                            check(point + "/sqref", text(rule, XM, "sqref"), saved["references"]["sqref"])
                            check(point + "/ranges", expected_ranges(text(rule, XM, "sqref")), (saved["references"]["ranges"], saved["references"].get("invalid_references", [])))
                            for formula in ("formula1", "formula2"):
                                wrapper = rule.find(f"{{{X14}}}{formula}")
                                check(point + "/" + formula, None if wrapper is None else text(wrapper, XM, "f"), saved[formula])
                        proof["validation_groups"].append(tree(source))
                        report["totals"]["validation_groups"] += 1
                        report["totals"]["validation_rules"] += len(source_rules)
                    if source_dvs:
                        file["sheets"].append(proof)
            assert hashlib.sha256(path.read_bytes()).hexdigest() == entry["sha256"]
            file["mismatch_count"] = len(report["mismatches"]) - before
        except Exception as error:
            file["error"] = f"{type(error).__name__}: {error}"
            report["mismatches"].append({"location": entry["id"], "error": file["error"]})
        report["files"].append(file)
        print(entry["id"], file.get("error", file.get("mismatch_count")), flush=True)
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print(json.dumps({"files": len(report["files"]), "checks": report["checks"], "totals": report["totals"], "mismatches": len(report["mismatches"])}, indent=2))
    return bool(report["mismatches"])


if __name__ == "__main__":
    raise SystemExit(main())
