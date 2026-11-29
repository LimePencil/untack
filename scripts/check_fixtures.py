#!/usr/bin/env python3
"""Check authored expectations directly against package XML, without the Rust parser."""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import posixpath
import re
from urllib.parse import unquote
import xml.etree.ElementTree as ET
import zipfile

ROOT = Path(__file__).resolve().parents[1]
M = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
MC = "{http://schemas.openxmlformats.org/markup-compatibility/2006}"
R = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}"
P = "{http://schemas.openxmlformats.org/package/2006/relationships}"
FACTS = 0


def equal(actual, expected, context: str) -> None:
    global FACTS
    if actual != expected:
        raise AssertionError(f"{context}: expected {expected!r}, got {actual!r}")
    FACTS += 1


def text(element: ET.Element) -> str:
    return "".join(child.text or "" for child in element.iter(M + "t"))


def effective_records(parent: ET.Element, kind: str, use_choice: bool = False) -> list[ET.Element]:
    records = []
    for child in parent:
        if child.tag == M + kind:
            records.append(child)
        elif child.tag == MC + "AlternateContent":
            branches = child.findall(MC + "Choice") if use_choice else []
            branch = branches[0] if branches else child.find(MC + "Fallback")
            if branch is not None:
                records.extend(effective_records(branch, kind, use_choice))
    return records


def coordinates(address: str) -> tuple[int, int]:
    match = re.fullmatch(r"([A-Z]+)([1-9][0-9]*)", address)
    if match is None:
        raise AssertionError(f"Invalid author expectation address {address!r}")
    column = 0
    for letter in match[1]:
        column = column * 26 + ord(letter) - ord("A") + 1
    return int(match[2]), column


def column_name(value: int) -> str:
    result = ""
    while value:
        value, remainder = divmod(value - 1, 26)
        result = chr(ord("A") + remainder) + result
    return result


def check_package(path: Path, expected: dict, manifest: dict) -> None:
    equal(hashlib.sha256(path.read_bytes()).hexdigest(), manifest["sha256"], f"{path.name} SHA256")
    if expected.get("sha256"):
        equal(manifest["sha256"], expected["sha256"], "independently pinned original hash")
    if expected["kind"] == "synthetic_non_workbook":
        equal(zipfile.is_zipfile(path), False, "non-workbook does not masquerade as ZIP")
        return
    with zipfile.ZipFile(path) as archive:
        members = archive.namelist()
        for part in expected.get("package", {}).get("parts_present", []):
            equal(part in members, True, f"part present {part}")
        for part in expected.get("package", {}).get("parts_absent", []):
            equal(part in members, False, f"part absent {part}")
        for key, actual in [("zip_entries", len(members)), ("compressed_bytes", path.stat().st_size),
                            ("expanded_bytes", sum(entry.file_size for entry in archive.infolist()))]:
            if key in manifest:
                equal(actual, manifest[key], f"manifest {key}")
            if key in expected:
                equal(actual, expected[key], f"expected {key}")
        if "duplicate_part" in expected:
            equal(members.count(expected["duplicate_part"]), expected["duplicate_count"], "duplicate-part count")
        if "malformed_part" in expected:
            try:
                ET.fromstring(archive.read(expected["malformed_part"]))
            except ET.ParseError:
                equal(True, True, "malformed XML is actually malformed")
            else:
                raise AssertionError("Malformed fixture unexpectedly parses")
        if "relationship" in expected:
            relationship = expected["relationship"]
            root = ET.fromstring(archive.read(relationship["part"]))
            target = next(node.get("Target") for node in root.findall(P + "Relationship") if node.get("Id") == relationship["id"])
            equal(target, relationship["target"], "unsafe relationship raw target")
        workbook = ET.fromstring(archive.read("xl/workbook.xml"))
        sheet_nodes = workbook.findall(f"{M}sheets/{M}sheet")
        if "sheet_names_in_order" in expected:
            equal([sheet.get("name") for sheet in sheet_nodes], expected["sheet_names_in_order"], "sheet names in original order")
        if "workbook" in expected:
            wanted = expected["workbook"]
            if "date1904_attribute" in wanted:
                properties = workbook.find(M + "workbookPr")
                equal(None if properties is None else properties.get("date1904"), wanted["date1904_attribute"], "raw date1904 attribute")
            if "defined_names" in wanted:
                names = workbook.findall(f"{M}definedNames/{M}definedName")
                for target in wanted["defined_names"]:
                    node = next(node for node in names if node.get("name") == target["name"])
                    for key, value in target.items():
                        equal(node.text or "" if key == "text" else node.get(key), value, f"name {target['name']} {key}")
        shared_strings = []
        if "xl/sharedStrings.xml" in members:
            shared = ET.fromstring(archive.read("xl/sharedStrings.xml"))
            shared_strings = [text(item) for item in shared.findall(M + "si")]
            if "shared_strings" in expected:
                wanted = expected["shared_strings"]
                equal(shared.get("count"), wanted["declared_count"], "declared shared-string count")
                equal(shared.get("uniqueCount"), wanted["declared_unique_count"], "declared shared-string uniqueCount")
                equal(len(shared_strings), wanted["actual_count"], "actual shared-string records")
                equal(shared_strings, wanted["texts"], "rich shared-string text")
        style_root = ET.fromstring(archive.read("xl/styles.xml"))
        xfs = style_root.find(M + "cellXfs")
        effective_xfs = [] if xfs is None else effective_records(xfs, "xf")
        global_formats = {node.get("numFmtId"): node.get("formatCode") for node in style_root.findall(f"{M}numFmts/{M}numFmt")}
        if "styles" in expected:
            wanted = expected["styles"]
            cell_styles = style_root.find(M + "cellStyles")
            if "declared_cell_styles_count" in wanted:
                equal(cell_styles.get("count"), wanted["declared_cell_styles_count"], "declared cellStyles count")
                equal(len(cell_styles.findall(M + "cellStyle")), wanted["actual_cell_styles_count"], "actual cellStyles records")
                equal(sum(node.get("name") is None for node in cell_styles.findall(M + "cellStyle")), wanted["unnamed_cell_styles_count"], "unnamed styles")
            if "effective_cell_xfs_count" in wanted:
                equal(xfs.get("count"), wanted["declared_cell_xfs_count"], "declared cellXfs count")
                equal(len(xfs.findall(MC + "AlternateContent")), wanted["record_level_alternate_content_count"], "record-level alternate styles")
                equal(len(list(xfs.iter(M + "xf"))), wanted["raw_cell_xfs_count_if_both_branches_counted"], "raw branch-inclusive style count")
                equal(len(effective_xfs), wanted["effective_cell_xfs_count"], "effective fallback style count")
                for mode in [False, True]:
                    equal([int(node.get("numFmtId", "0")) for node in effective_records(xfs, "xf", mode)], wanted["effective_cell_xfs_num_fmt_ids"], "one chosen style branch preserves indices")
                equal(global_formats, wanted["global_number_formats"], "global number formats exclude dxfs")
                dxfs = style_root.find(M + "dxfs")
                for mode in [False, True]:
                    differential = [node.find(M + "numFmt").attrib for node in effective_records(dxfs, "dxf", mode)]
                    equal(differential, wanted["differential_number_formats_each_branch"], "differential number format context")
            for index, fmt in wanted.get("selected_style_num_fmt_ids", {}).items():
                for mode in [False, True]:
                    equal(int(effective_records(xfs, "xf", mode)[int(index)].get("numFmtId", "0")), fmt, "original selected style branch format")
        total_cells = 0
        expected_sheets = expected.get("sheets", [])
        worksheet_relationships = (
            ET.fromstring(archive.read("xl/_rels/workbook.xml.rels")).findall(P + "Relationship")
            if expected_sheets else []
        )
        for sheet in expected_sheets:
            identity = next(node for node in sheet_nodes if node.get("sheetId") == sheet["sheet_id"])
            equal(identity.get("name"), sheet["name"], "sheet name")
            equal(identity.get("state", "visible"), sheet["visibility"], "sheet visibility")
            relationship_id = identity.get(R + "id")
            matches = [rel for rel in worksheet_relationships
                       if relationship_id and rel.get("Id") == relationship_id]
            equal(len(matches), 1, f"{sheet['name']} worksheet relationship count")
            relationship = matches[0]
            equal(relationship.get("Type"), R[1:-1] + "/worksheet", "worksheet relationship type")
            equal(relationship.get("TargetMode", "Internal"), "Internal", "worksheet relationship mode")
            target = unquote(relationship.attrib["Target"].partition("#")[0], errors="strict")
            part = posixpath.normpath(posixpath.join("/xl", target)).removeprefix("/")
            equal(part, sheet["part"], f"{sheet['name']} worksheet part")
            root = ET.fromstring(archive.read(part))
            cells = {cell.get("r"): cell for cell in root.iter(M + "c")}
            total_cells += len(cells)
            if "explicit_cell_count" in sheet:
                equal(len(cells), sheet["explicit_cell_count"], "sparse explicit-cell count")
            if "declared_dimension" in sheet:
                equal(root.find(M + "dimension").get("ref"), sheet["declared_dimension"], "declared dimension")
            if "observed_dimension" in sheet:
                locations = [coordinates(address) for address in cells]
                min_row, max_row = min(r for r, c in locations), max(r for r, c in locations)
                min_col, max_col = min(c for r, c in locations), max(c for r, c in locations)
                observed = f"{column_name(min_col)}{min_row}:{column_name(max_col)}{max_row}"
                equal(observed, sheet["observed_dimension"], "observed sparse bounds")
            if "hidden_rows" in sheet:
                equal([int(node.get("r")) for node in root.iter(M + "row") if node.get("hidden") in ["1", "true"]], sheet["hidden_rows"], "hidden rows")
            if "hidden_columns" in sheet:
                equal([{"min": int(node.get("min")), "max": int(node.get("max"))} for node in root.iter(M + "col") if node.get("hidden") in ["1", "true"]], sheet["hidden_columns"], "hidden columns")
            if "merged_ranges" in sheet:
                equal([node.get("ref") for node in root.iter(M + "mergeCell")], sheet["merged_ranges"], "merged anchors and ranges")
            for address in sheet.get("absent_cells", []):
                equal(address in cells, False, f"absent cell {address}")
            for address, wanted in sheet.get("cells", {}).items():
                node = cells[address]
                for key, value in wanted.get("attributes", {}).items():
                    equal(node.get(key), value, f"{address} attribute {key}")
                value = node.find(M + "v")
                if "v" in wanted:
                    state = "missing" if value is None else "present_empty" if not value.text else "present"
                    equal(state, wanted["v"]["state"], f"{address} saved value presence")
                    if "text" in wanted["v"]:
                        equal(value.text or "", wanted["v"]["text"], f"{address} original value text")
                if "text" in wanted or "text_repeat" in wanted:
                    actual_text = shared_strings[int(value.text)] if node.get("t") == "s" else text(node)
                    wanted_text = wanted["text"] if "text" in wanted else wanted["text_repeat"]["text"] * wanted["text_repeat"]["count"]
                    equal(actual_text, wanted_text, f"{address} string text")
                    if "utf8_bytes" in wanted:
                        equal(len(actual_text.encode("utf-8")), wanted["utf8_bytes"], f"{address} UTF8 bytes")
                        equal(len(actual_text), wanted["unicode_scalar_count"], f"{address} Unicode scalar count")
                formula = node.find(M + "f")
                if wanted.get("formula_absent"):
                    equal(formula is None, True, f"{address} formula absent")
                if "formula" in wanted:
                    equal(formula is not None, True, f"{address} formula element present")
                    equal(formula.text or "", wanted["formula"]["text"], f"{address} original formula text")
                    for key, target in wanted["formula"]["attributes"].items():
                        equal(formula.get(key), target, f"{address} formula attribute {key}")
                    for key in wanted["formula"].get("absent_attributes", []):
                        equal(formula.get(key), None, f"{address} absent formula attribute {key}")
                if "number_format_id" in wanted or "number_format" in wanted:
                    number_format_id = int(effective_xfs[int(node.get("s", "0"))].get("numFmtId", "0"))
                    if "number_format_id" in wanted:
                        equal(number_format_id, wanted["number_format_id"], f"{address} effective number format ID")
                    if "number_format" in wanted:
                        equal(global_formats[str(number_format_id)], wanted["number_format"], f"{address} original custom number format")
            for hyperlink in sheet.get("hyperlinks", []):
                node = next(node for node in root.iter(M + "hyperlink") if node.get("ref") == hyperlink["ref"])
                for key in ["location", "display", "tooltip"]:
                    if key in hyperlink:
                        equal(node.get(key), hyperlink[key], "hyperlink " + key)
                if "relationship_id" in hyperlink:
                    equal(node.get(R + "id"), hyperlink["relationship_id"], "hyperlink relationship ID")
                    rel_part = "xl/worksheets/_rels/" + Path(sheet["part"]).name + ".rels"
                    relations = ET.fromstring(archive.read(rel_part))
                    relationship = next(node for node in relations if node.get("Id") == hyperlink["relationship_id"])
                    equal(relationship.get("Target"), hyperlink["target"], "hyperlink raw target")
                    equal(relationship.get("TargetMode"), hyperlink["target_mode"], "hyperlink target mode")
            for comment in sheet.get("comments", []):
                comments = ET.fromstring(archive.read(comment["part"]))
                node = next(node for node in comments.iter(M + "comment") if node.get("ref") == comment["ref"])
                equal(text(node), comment["text"], "comment text")
                authors = comments.findall(f"{M}authors/{M}author")
                equal(authors[int(node.get("authorId"))].text, comment["author"], "comment author")
        if "explicit_cell_count" in expected:
            equal(total_cells, expected["explicit_cell_count"], "workbook sparse explicit-cell count")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--genuine", action="store_true", help="Also check available retained originals; report missing files separately")
    parser.add_argument("--require-genuine", action="store_true", help="Fail if any selected original is absent")
    arguments = parser.parse_args()
    synthetic = json.loads((ROOT / "fixtures/synthetic/manifest.json").read_text(encoding="utf-8"))["fixtures"]
    records = synthetic
    if arguments.genuine or arguments.require_genuine:
        records += json.loads((ROOT / "fixtures/genuine_manifest.json").read_text(encoding="utf-8"))["fixtures"]
    verified = []
    unavailable = []
    for record in records:
        path = ROOT / record.get("path", record.get("local_path", ""))
        if not path.is_file():
            if record["kind"].startswith("synthetic"):
                raise SystemExit(f"Required bundled synthetic fixture is missing: {path}")
            unavailable.append(record["id"])
            continue
        expected = json.loads((ROOT / record["expectations"]).read_text(encoding="utf-8"))
        check_package(path, expected, record)
        verified.append(record["id"])
    print(json.dumps({"method": "direct_original_package_xml", "verified_fixture_count": len(verified), "checked_facts": FACTS,
                      "verified_fixtures": verified, "unavailable_genuine_inputs_not_run": unavailable}, ensure_ascii=False, indent=2))
    if arguments.require_genuine and unavailable:
        raise SystemExit("Required genuine fixtures are unavailable")


if __name__ == "__main__":
    main()
