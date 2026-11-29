#!/usr/bin/env python3
"""Score the predeclared 13 x 3 agent experiment, independently of the Rust reader.

Declared before collection on 2026-10-15. Agent pass flags are never consumed.
Each answer needs a separate grader-authored review, bound to answer/transcript
SHA256s. Reviews normalize equivalent Korean/English statements and record the
answer JSON pointer or exact answer-text excerpt supporting each normalized fact.
The grader then checks those facts against original XML and recorded CLI ranges.
All answer citations, including extras, must resolve. Calculations are recomputed
from original cited cells, with inclusion/exclusion rules checked separately.
Missing runs, harness errors, and awaiting-review runs remain separate outcomes.
No incomplete experiment can pass its release gate. Table tasks are not included.
"""
from __future__ import annotations

import argparse
import base64
from collections import Counter
from datetime import date, datetime, timedelta, timezone
from decimal import Decimal, InvalidOperation
import hashlib
import json
from pathlib import Path
import posixpath
import re
import xml.etree.ElementTree as ET
import zipfile

ROOT = Path(__file__).resolve().parents[1]
M = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
R = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}"
MC = "{http://schemas.openxmlformats.org/markup-compatibility/2006}"
P = "{http://schemas.openxmlformats.org/package/2006/relationships}"
GRADING_VERSION = "1"


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def load(path: Path):
    return json.loads(path.read_text(encoding="utf-8"))


def coordinate(value: str) -> tuple[int, int]:
    match = re.fullmatch(r"\$?([A-Za-z]+)\$?([1-9][0-9]*)", value)
    if match is None:
        raise ValueError("invalid A1 coordinate")
    column = 0
    for letter in match[1].upper():
        column = column * 26 + ord(letter) - 64
    row = int(match[2])
    if row > 1048576 or column > 16384:
        raise ValueError("coordinate exceeds OOXML bounds")
    return row, column


def bounds(value: str) -> tuple[int, int, int, int]:
    parts = value.split(":")
    if len(parts) not in (1, 2):
        raise ValueError("invalid range")
    first = coordinate(parts[0]); last = coordinate(parts[-1])
    if first[0] > last[0] or first[1] > last[1]:
        raise ValueError("reversed range")
    return first[0], first[1], last[0], last[1]


def contains(outer: str, inner: str) -> bool:
    a, b = bounds(outer), bounds(inner)
    return a[0] <= b[0] <= b[2] <= a[2] and a[1] <= b[1] <= b[3] <= a[3]


def sources(value):
    """Collect every explicit citation, not just the selected correct ones."""
    if isinstance(value, dict):
        if all(key in value for key in ("file_hash", "sheet_id", "range")):
            yield {key: value[key] for key in ("file_hash", "sheet_id", "range")}
        if isinstance(value.get("citation"), str):
            match = re.fullmatch(r"sha256:([0-9a-fA-F]{64})!([^!]+)!([^!]+)", value["citation"])
            if match is None:
                yield {"invalid_citation": value["citation"]}
            else:
                yield {"file_hash": match[1], "sheet_id": match[2].replace("%21", "!").replace("%25", "%"), "range": match[3]}
        for child in value.values():
            yield from sources(child)
    elif isinstance(value, list):
        for child in value:
            yield from sources(child)


def numeric(value) -> Decimal:
    if isinstance(value, bool) or value is None:
        raise ValueError("boolean/null is not numeric evidence")
    try:
        parsed = Decimal(str(value))
    except InvalidOperation as error:
        raise ValueError("not numeric") from error
    if not parsed.is_finite():
        raise ValueError("nonfinite numeric claim")
    return parsed


def normalize(field: str, value):
    if field in ("number", "duration_hours", "style_index", "number_format_id", "shared_index"):
        return numeric(value)
    if field == "cache":
        if isinstance(value, dict):
            value = value.get("state", value.get("cache"))
        return {"empty": "present_empty", "present-empty": "present_empty", "text": "present", "absent": "missing"}.get(value, value)
    if field == "storage_type":
        return {"string": "str", "numeric": "n", "number": "n"}.get(value, value)
    if field == "date_system":
        return {"excel1900": "1900", "excel_1900": "1900", "excel1904": "1904", "excel_1904": "1904"}.get(str(value), str(value))
    if field == "visibility":
        return {"veryHidden": "very_hidden", "very hidden": "very_hidden"}.get(value, value)
    if field == "formula" and isinstance(value, str) and value.startswith("="):
        # Conventional answer notation; original XML text is checked separately.
        return value[1:]
    return value


def same(field: str, actual, expected) -> bool:
    try:
        return normalize(field, actual) == normalize(field, expected)
    except (TypeError, ValueError):
        return False


def xml_text(node) -> str:
    if node is None:
        return ""
    result = []
    for child in node:
        if child.tag == M + "t":
            result.append(child.text or "")
        elif child.tag == M + "r":
            result.extend(n.text or "" for n in child.findall(M + "t"))
    return "".join(result)


def records(parent, kind):
    if parent is None:
        return []
    output = []
    for child in parent:
        if child.tag == M + kind:
            output.append(child)
        elif child.tag == MC + "AlternateContent":
            branch = child.find(MC + "Fallback")
            if branch is not None:
                output.extend(records(branch, kind))
    return output


class Oracle:
    """Independent original-byte/XML oracle; never invokes production extraction."""

    def __init__(self, assignment):
        self.path = Path(assignment["workbook_path"])
        self.hash = digest(self.path)
        if self.hash != assignment["input_sha256"]:
            raise ValueError("assigned original input changed")
        self.zip = zipfile.ZipFile(self.path)
        workbook = ET.fromstring(self.zip.read("xl/workbook.xml"))
        rels = ET.fromstring(self.zip.read("xl/_rels/workbook.xml.rels"))
        targets = {n.get("Id"): n.get("Target") for n in rels.findall(P + "Relationship")}
        self.sheets = {}
        self.names = {}
        for order, node in enumerate(workbook.findall(f"{M}sheets/{M}sheet"), 1):
            identifier = f"sheet:{order}"
            target = targets[node.get(R + "id")]
            part = target.lstrip("/") if target.startswith("/") else posixpath.normpath("xl/" + target)
            self.sheets[identifier] = {"name": node.get("name"), "visibility": node.get("state", "visible"), "part": part}
            self.names[node.get("name")] = identifier
        properties = workbook.find(M + "workbookPr")
        self.date_system = "1904" if properties is not None and properties.get("date1904", "0").lower() in ("1", "true") else "1900"
        style_root = ET.fromstring(self.zip.read("xl/styles.xml"))
        self.xfs = records(style_root.find(M + "cellXfs"), "xf")
        self.formats = {n.get("numFmtId"): n.get("formatCode") for n in style_root.findall(f"{M}numFmts/{M}numFmt")}
        self.strings = None
        self.cells = {}
        self.hidden_rows = {}
        self.hidden_columns = {}

    def close(self):
        self.zip.close()

    def source_valid(self, source) -> bool:
        try:
            return str(source["file_hash"]).lower() == self.hash and source["sheet_id"] in self.sheets and bool(bounds(source["range"]))
        except (KeyError, TypeError, ValueError):
            return False

    def scan(self, sheet_id, addresses):
        key = (sheet_id, tuple(sorted(addresses)))
        if key in self.cells:
            return self.cells[key]
        cells, rows, columns = {}, set(), []
        with self.zip.open(self.sheets[sheet_id]["part"]) as stream:
            for _, node in ET.iterparse(stream, events=("end",)):
                if node.tag == M + "c":
                    address = node.get("r")
                    if address in addresses:
                        cells[address] = ET.fromstring(ET.tostring(node))
                    node.clear()
                elif node.tag == M + "row":
                    if node.get("hidden") in ("1", "true"):
                        rows.add(int(node.get("r")))
                    node.clear()
                elif node.tag == M + "col":
                    if node.get("hidden") in ("1", "true"):
                        columns.append((int(node.get("min")), int(node.get("max"))))
                    node.clear()
        self.cells[key] = cells
        self.hidden_rows[sheet_id] = rows; self.hidden_columns[sheet_id] = columns
        return cells

    def fact(self, sheet_id: str, address: str, field: str):
        cell = self.scan(sheet_id, {address}).get(address)
        if field == "visibility":
            return normalize(field, self.sheets[sheet_id]["visibility"])
        if field == "date_system":
            return self.date_system
        if cell is None:
            if field == "classification":
                return "absent"
            raise ValueError("claim invents data in an absent cell")
        v, f = cell.find(M + "v"), cell.find(M + "f")
        raw = None if v is None else v.text or ""
        kind = cell.get("t", "n")
        if field == "number":
            if kind != "n" or raw in (None, ""):
                raise ValueError("no stored numeric result")
            return numeric(raw)
        if field == "text":
            if kind == "inlineStr":
                return xml_text(cell.find(M + "is"))
            if kind == "s":
                if self.strings is None:
                    root = ET.fromstring(self.zip.read("xl/sharedStrings.xml"))
                    self.strings = [xml_text(node) for node in root.findall(M + "si")]
                return self.strings[int(raw)]
            if kind == "str":
                return raw
            raise ValueError("cell has no stored string")
        if field == "classification":
            if kind in ("str", "s", "inlineStr") and self.fact(sheet_id, address, "text") == "":
                return "empty_string"
            if kind == "n" and f is None and v is None:
                return "explicit_blank"
            if kind == "n" and raw not in (None, "") and numeric(raw) == 0:
                return "numeric_zero"
            return "other"
        if field == "formula":
            return None if f is None else f.text or ""
        if field == "formula_type":
            return None if f is None else f.get("t", "normal")
        if field == "formula_range":
            return None if f is None else f.get("ref")
        if field == "shared_index":
            return None if f is None or f.get("si") is None else int(f.get("si"))
        if field == "cache":
            if f is None:
                raise ValueError("cache claim on nonformula cell")
            return "missing" if v is None else "present_empty" if raw == "" else "present"
        if field == "freshness":
            if f is None:
                raise ValueError("freshness claim on nonformula cell")
            return "unknown"
        if field == "storage_type":
            return kind
        if field == "error":
            if kind != "e":
                raise ValueError("error-like text is not a typed error")
            return raw
        if field == "style_index":
            return int(cell.get("s")) if cell.get("s") is not None else None
        if field in ("number_format_id", "number_format"):
            xf = self.xfs[int(cell.get("s", "0"))]
            identifier = xf.get("numFmtId", "0")
            return int(identifier) if field == "number_format_id" else self.formats.get(identifier, {"14": "m/d/yy", "0": "General"}.get(identifier))
        if field == "column_hidden":
            column = coordinate(address)[1]
            return any(first <= column <= last for first, last in self.hidden_columns[sheet_id])
        if field == "row_hidden":
            return coordinate(address)[0] in self.hidden_rows[sheet_id]
        if field == "duration_hours":
            pattern = self.fact(sheet_id, address, "number_format") or ""
            if not re.search(r"\[[hms]+\]", pattern, re.IGNORECASE):
                raise ValueError("duration interpretation lacks elapsed-time format evidence")
            return self.fact(sheet_id, address, "number") * 24
        if field == "generated_text":
            pattern = self.fact(sheet_id, address, "number_format")
            if not pattern or set(pattern) != {"0"}:
                raise ValueError("unsupported independently generated display")
            return str(int(self.fact(sheet_id, address, "number"))).zfill(len(pattern))
        if field == "generated_date":
            if self.fact(sheet_id, address, "number_format_id") != 14:
                raise ValueError("date interpretation needs a separately checked date format")
            serial = int(self.fact(sheet_id, address, "number"))
            if self.date_system == "1900" and serial == 60:
                raise ValueError("fictitious serial60 has no Gregorian date")
            base = date(1904, 1, 1) if self.date_system == "1904" else date(1899, 12, 31)
            return (base + timedelta(days=serial if self.date_system == "1904" or serial < 60 else serial - 1)).isoformat()
        raise ValueError("unrecognized normalized fact field")


def requirements(task):
    result = []
    ref = task["reference"]
    def add(sheet, address, field, value):
        result.append((sheet, address, {"saved_result_freshness": "freshness"}.get(field, field), value))
    if "sheet" in ref:
        sheet = ref["sheet"]
        if "label" in ref:
            add(sheet, ref["label"]["address"], "text", ref["label"]["text"])
        for address, facts in ref.get("cells", {}).items():
            if isinstance(facts, str):
                add(sheet, address, "classification", facts)
            else:
                for field, value in facts.items():
                    add(sheet, address, field, value)
                if ref.get("saved_result_freshness") and "formula" in facts:
                    add(sheet, address, "freshness", ref["saved_result_freshness"])
    for sheet, facts in ref.get("sheets", {}).items():
        for address, value in facts.items():
            if address == "visibility":
                continue
            if isinstance(value, dict):
                for field, observed in value.items():
                    add(sheet, address, field, observed)
                if ref.get("saved_result_freshness"):
                    add(sheet, address, "freshness", ref["saved_result_freshness"])
            else:
                add(sheet, address, "number", value)
            if "visibility" in facts:
                add(sheet, address, "visibility", facts["visibility"])
    if task["id"] in ("S02", "S03"):
        for offset, value in enumerate(ref["operands"], 4):
            add(ref["sheet"], f"B{offset}", "number", value)
        for row in ref.get("hidden_rows", []):
            add(ref["sheet"], f"B{row}", "row_hidden", True)
    return result


def pointer(value, path):
    if path == "":
        return value
    if not isinstance(path, str) or not path.startswith("/"):
        raise ValueError("expected JSON pointer")
    for part in path[1:].split("/"):
        part = part.replace("~1", "/").replace("~0", "~")
        value = value[int(part)] if isinstance(value, list) else value[part]
    return value


def bound_to_answer(answer, claim):
    """A normalization must point at agent content, not a grader's desired value."""
    if "answer_pointer" in claim:
        actual = pointer(answer, claim["answer_pointer"])
        return same(claim.get("field", ""), actual, claim["value"])
    excerpt = claim.get("answer_excerpt")
    return isinstance(excerpt, str) and bool(excerpt) and excerpt in answer["answer_text"]


def transcript(assignment, plan):
    path = Path(assignment["transcript_path"])
    if not path.is_file():
        raise ValueError("missing logged CLI transcript")
    lines = [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]
    if not lines:
        raise ValueError("empty CLI transcript")
    observed, payloads = [], []
    for index, line in enumerate(lines, 1):
        if line.get("run_id") != assignment["run_id"] or line.get("sequence") != index:
            raise ValueError("transcript identity/sequence mismatch")
        tool = line.get("tool", {})
        if tool.get("changed_during_command") or tool.get("sha256") != tool.get("sha256_after"):
            raise ValueError("CLI binary changed during command")
        if plan.get("tool", {}).get("sha256") != tool.get("sha256"):
            raise ValueError("CLI binary differs from frozen plan")
        inputs = [item for item in line.get("inputs", []) if item.get("assigned_workbook")]
        if len(inputs) != 1 or inputs[0].get("sha256") != assignment["input_sha256"] or inputs[0].get("sha256_after") != assignment["input_sha256"]:
            raise ValueError("logged original input identity mismatch")
        for name in ("stdout", "stderr"):
            raw = line.get(name + "_raw_base64")
            data = base64.b64decode(raw, validate=True) if raw else line.get(name, "").encode("utf-8")
            if len(data) != line.get(name + "_bytes") or hashlib.sha256(data).hexdigest() != line.get(name + "_sha256"):
                raise ValueError("logged output hash/length mismatch")
        if line.get("returncode") in (0, 2):
            try:
                response = json.loads(line["stdout"])
            except json.JSONDecodeError:
                continue  # Help/version is valid operational output, not cell evidence.
            if response.get("file_hash") == assignment["input_sha256"]:
                observed.extend(sources(response))
                payloads.append(response)
            elif response.get("source", {}).get("sha256") == assignment["input_sha256"]:
                payloads.append(response)
                for sheet in response.get("sheets", []):
                    # A canonical sparse sheet is a complete record listing for
                    # its extracted cell scope; absence is not a fabricated cell.
                    observed.append({"file_hash": assignment["input_sha256"], "sheet_id": sheet["id"], "range": "A1:XFD1048576"})
    if not observed:
        raise ValueError("no successful logged workbook evidence")
    return lines, observed, digest(path), payloads


def supported(source, observed):
    return any(item.get("file_hash") == source.get("file_hash") and item.get("sheet_id") == source.get("sheet_id")
               and "range" in item and contains(item["range"], source["range"]) for item in observed)


def cli_observations(payloads, oracle):
    cells, metadata = {}, {"rows": {}, "columns": {}}
    def walk(value, sheet_id=None):
        if isinstance(value, dict):
            source = value.get("source")
            if isinstance(source, dict) and source.get("sheet_id") in oracle.sheets:
                sheet_id = source["sheet_id"]
            if isinstance(value.get("id"), str) and value["id"] in oracle.sheets:
                sheet_id = value["id"]
            if isinstance(value.get("sheet_id"), str) and value["sheet_id"] in oracle.sheets:
                sheet_id = value["sheet_id"]
            if sheet_id and "address" in value and "stored" in value:
                cells.setdefault((sheet_id, value["address"]), []).append(value)
            if sheet_id and "visibility" in value:
                metadata[(sheet_id, "visibility")] = value["visibility"]
            if sheet_id and "sheet_visibility" in value:
                metadata[(sheet_id, "visibility")] = value["sheet_visibility"]
            if "date_system" in value:
                metadata["date_system"] = value["date_system"]
            if sheet_id and "row" in value and "hidden" in value:
                metadata["rows"][(sheet_id, value["row"])] = value["hidden"]
            if sheet_id and all(key in value for key in ("first", "last", "hidden")):
                metadata["columns"].setdefault(sheet_id, []).append(value)
            for child in value.values():
                walk(child, sheet_id)
        elif isinstance(value, list):
            for child in value:
                walk(child, sheet_id)
    for payload in payloads:
        walk(payload)
    return cells, metadata


def retrieved_fact(fact, cli, oracle):
    """Stored fields must be observed; interpretations use observed dependencies."""
    cells, metadata = cli
    source, address, field = fact["source"], fact["address"], fact["field"]
    sheet_id = source["sheet_id"]
    if field == "visibility":
        return same(field, metadata.get((sheet_id, field)), fact["value"])
    if field == "date_system":
        return same(field, metadata.get(field), fact["value"])
    if field == "row_hidden":
        return metadata["rows"].get((sheet_id, coordinate(address)[0])) == fact["value"]
    if field == "column_hidden":
        column = coordinate(address)[1]
        return any(meta["first"] <= column <= meta["last"] and meta["hidden"] == fact["value"] for meta in metadata["columns"].get(sheet_id, []))
    found = cells.get((sheet_id, address), [])
    if field == "classification" and fact["value"] == "absent":
        # Citation scope was already checked against the successful logged read.
        return not found and oracle.fact(sheet_id, address, field) == "absent"
    for cell in found:
        stored, formula, style = cell.get("stored", {}), cell.get("formula"), cell.get("style") or {}
        typed = (formula.get("cache", {}).get("value") if formula else stored.get("value")) or {}
        raw = stored.get("raw_value", {})
        observed = None
        if field == "number" and typed.get("type") == "number":
            observed = typed.get("value")
        elif field == "text" and typed.get("type") == "string":
            observed = typed.get("value")
        elif field == "error" and typed.get("type") == "error":
            observed = typed.get("value")
        elif field == "formula" and formula:
            observed = formula.get("text")
        elif field == "formula_type" and formula:
            observed = formula.get("kind")
        elif field == "formula_range" and formula:
            observed = formula.get("reference")
        elif field == "shared_index" and formula:
            observed = formula.get("shared_index")
        elif field == "freshness" and formula:
            observed = formula.get("cache", {}).get("freshness")
        elif field == "cache" and formula:
            observed = formula.get("cache", {}).get("raw", {}).get("state")
        elif field == "storage_type":
            observed = stored.get("type_attribute") or {"number": "n", "string": "str", "shared_string": "s", "inline_string": "inlineStr", "boolean": "b", "error": "e", "date": "d"}.get(stored.get("storage_type"))
        elif field == "classification":
            if typed.get("type") == "blank": observed = "explicit_blank"
            elif typed.get("type") == "string" and typed.get("value") == "": observed = "empty_string"
            elif typed.get("type") == "number" and same("number", typed.get("value"), 0): observed = "numeric_zero"
        elif field == "style_index":
            observed = style.get("style_index")
        elif field == "number_format_id":
            observed = style.get("number_format_id")
        elif field == "number_format":
            observed = style.get("number_format_code")
        elif field in ("generated_date", "generated_text", "duration_hours"):
            number = typed.get("value") if typed.get("type") == "number" else None
            if number is None or not same("number", number, oracle.fact(sheet_id, address, "number")):
                continue
            if field == "generated_date":
                ready = same("number_format_id", style.get("number_format_id"), 14) and same("date_system", metadata.get("date_system"), oracle.date_system)
            else:
                ready = style.get("number_format_code") == oracle.fact(sheet_id, address, "number_format")
            if ready:
                return same(field, fact["value"], oracle.fact(sheet_id, address, field))
        if observed is not None and same(field, observed, fact["value"]):
            return True
    return False


def check_calculation(task, calculation, oracle):
    if task["id"] not in ("S02", "S03", "G03"):
        raise ValueError("extra calculation requires separate manual source audit")
    expected_addresses = {"S02": ["B4", "B5"], "S03": ["B4", "B5", "B6"], "G03": ["E6", "E5"]}[task["id"]]
    sheet_id = oracle.names[task["reference"]["sheet"]]
    if calculation.get("sheet_id") != sheet_id or calculation.get("addresses") != expected_addresses:
        raise ValueError("calculation selection does not match requested records")
    original = [oracle.fact(sheet_id, address, "number") for address in expected_addresses]
    if [numeric(value) for value in calculation.get("operands", [])] != original:
        raise ValueError("operands differ from original cited cells")
    expected_result = original[0] - original[1] if task["id"] == "G03" else sum(original, Decimal(0))
    if numeric(calculation.get("result")) != expected_result:
        raise ValueError("incorrect deterministic arithmetic")
    if not set(task["reference"].get("excluded_rows", [])).issubset(set(calculation.get("excluded_rows", []))):
        raise ValueError("requested exclusions missing")


def calculation_bound(answer, calculation):
    """Check the agent's actual operands/result/exclusions, not review flags."""
    if "answer_calculation_excerpt" in calculation:
        excerpt = calculation["answer_calculation_excerpt"]
        selection = calculation.get("selection_excerpt", "")
        # Prose is permitted by the frozen contract. The separate full manual
        # audit interprets the verbatim excerpts; XML arithmetic remains checked.
        return isinstance(excerpt, str) and bool(excerpt) and excerpt in answer["answer_text"] and bool(selection) and selection in answer["answer_text"]
    original = pointer(answer, calculation["answer_calculation_pointer"])
    operands = original["operands"]
    extracted = [value.get("value", value.get("number")) if isinstance(value, dict) else value for value in operands]
    if [numeric(value) for value in extracted] != [numeric(value) for value in calculation["operands"]]:
        return False
    if numeric(original["result"]) != numeric(calculation["result"]):
        return False
    if not set(calculation.get("excluded_rows", [])).issubset(set(original.get("excluded_rows", []))):
        return False
    # Selection can be explicit rows, operand addresses, or a recorded citation.
    addresses = calculation["addresses"]
    address_rows = {coordinate(address)[0] for address in addresses}
    operand_addresses = [value.get("address") for value in operands if isinstance(value, dict)]
    explicit_rows = original.get("included_rows", [])
    cited = list(sources(original))
    return (operand_addresses == addresses or set(explicit_rows) == address_rows or
            any(source.get("sheet_id") == calculation["sheet_id"] and all(contains(source["range"], address) for address in addresses) for source in cited))


def grade(assignment, task, plan, review):
    result = {"run_id": assignment["run_id"], "task_id": task["id"], "kind": task["kind"], "category": task["category"],
              "status": "not_run", "factual_pass": None, "citation_pass": None, "valid_citations": 0, "total_citations": 0,
              "invented_missing_results": 0, "failures": []}
    answer_path = Path(assignment["answer_path"])
    if not answer_path.is_file():
        if Path(assignment["transcript_path"]).is_file():
            result["status"] = "answer_missing"
        return result
    try:
        answer = load(answer_path)
        if answer.get("run_id") != assignment["run_id"] or answer.get("task_id") != task["id"] or not answer.get("answer_text", "").strip():
            raise ValueError("answer identity or answer text missing")
        _, observed, transcript_hash, payloads = transcript(assignment, plan)
        result.update(answer_sha256=digest(answer_path), transcript_sha256=transcript_hash)
        oracle = Oracle(assignment)
        cli = cli_observations(payloads, oracle)
    except (OSError, ValueError, KeyError, TypeError, zipfile.BadZipFile) as error:
        result.update(status="evidence_error", factual_pass=False, citation_pass=False)
        result["failures"].append(str(error)); return result
    try:
        cited = list(sources(answer))
        result["total_citations"] = len(cited)
        valid = [source for source in cited if oracle.source_valid(source) and supported(source, observed)]
        result["valid_citations"] = len(valid)
        result["citation_pass"] = bool(cited) and len(valid) == len(cited)
        if review is None:
            result["status"] = "awaiting_manual_review"; return result
        if review.get("answer_sha256") != result["answer_sha256"] or review.get("transcript_sha256") != transcript_hash or not review.get("reviewer"):
            raise ValueError("manual review not bound to current answer/transcript")
        normalized = review.get("facts", [])
        verified = []
        for fact in normalized:
            source = fact["source"]
            if source not in cited or not oracle.source_valid(source) or not supported(source, observed) or not contains(source["range"], fact["address"]):
                result["failures"].append("normalized fact lacks an observed answer citation"); continue
            if not bound_to_answer(answer, fact):
                result["failures"].append("normalized fact is not grounded in the actual answer"); continue
            if not retrieved_fact(fact, cli, oracle):
                result["failures"].append(f"fact not grounded in logged CLI data {fact['address']} {fact['field']}")
                if fact["field"] in ("number", "error", "text"):
                    cell = oracle.scan(source["sheet_id"], {fact["address"]}).get(fact["address"])
                    if cell is not None and cell.find(M + "f") is not None and cell.find(M + "v") is None and fact["value"] is not None:
                        result["invented_missing_results"] += 1
                continue
            try:
                original = oracle.fact(source["sheet_id"], fact["address"], fact["field"])
            except ValueError as error:
                result["failures"].append(str(error))
                if fact["field"] in ("number", "error", "text"):
                    cell = oracle.scan(source["sheet_id"], {fact["address"]}).get(fact["address"])
                    if cell is not None and cell.find(M + "f") is not None and cell.find(M + "v") is None and fact["value"] is not None:
                        result["invented_missing_results"] += 1
                continue
            if not same(fact["field"], fact["value"], original):
                result["failures"].append(f"incorrect {source['sheet_id']}!{fact['address']} {fact['field']}"); continue
            verified.append(fact)
        for sheet_name, address, field, expected in requirements(task):
            sheet_id = oracle.names[sheet_name]
            if not any(fact["source"]["sheet_id"] == sheet_id and fact["address"] == address and fact["field"] == field and same(field, fact["value"], expected) for fact in verified):
                result["failures"].append(f"missing required fact {sheet_id}!{address} {field}")
        calculations = review.get("calculations", [])
        if task["id"] in ("S02", "S03", "G03") and len(calculations) != 1:
            result["failures"].append("one fully grounded requested calculation required")
        for calculation in calculations:
            try:
                if not calculation_bound(answer, calculation):
                    raise ValueError("calculation operands/selection/result/exclusions not grounded in actual answer")
                check_calculation(task, calculation, oracle)
            except (ValueError, KeyError, TypeError) as error:
                result["failures"].append(str(error))
        for failure in review.get("material_answer_errors", []):
            result["failures"].append("manual answer audit: " + failure)
        if not review.get("entire_answer_audited"):
            result["failures"].append("complete narrative/extra-claim audit missing")
        if review.get("blind_run_breach"):
            result["failures"].append("blind-run protocol breach")
        result["invented_missing_results"] += len(review.get("invented_missing_result_excerpts", []))
        result["status"] = "reviewed"
        result["reviewer"] = review["reviewer"]
        result["factual_pass"] = not result["failures"] and result["invented_missing_results"] == 0
    except (ValueError, KeyError, TypeError) as error:
        result.update(status="review_error", factual_pass=False)
        result["failures"].append(str(error))
    finally:
        oracle.close()
    return result


def aggregate(rows, minimum):
    counts = Counter(row["status"] for row in rows)
    reviewed = [row for row in rows if row["status"] == "reviewed"]
    passes = sum(row["factual_pass"] is True for row in rows)
    total_refs = sum(row["total_citations"] for row in rows)
    valid_refs = sum(row["valid_citations"] for row in rows)
    invented = sum(row["invented_missing_results"] for row in rows)
    return {"planned_runs": len(rows), "reviewed_runs": len(reviewed), "status_counts": dict(counts), "factual_passes": passes,
            "planned_pair_factual_pass_fraction": passes / len(rows) if rows else None,
            "reviewed_factual_pass_fraction": passes / len(reviewed) if reviewed else None,
            "valid_citations": valid_refs, "total_citations": total_refs, "valid_citation_fraction": valid_refs / total_refs if total_refs else None,
            "invented_missing_results": invented,
            "release_gate_pass": bool(rows) and len(reviewed) == len(rows) and passes / len(rows) >= minimum and all(row["citation_pass"] for row in rows) and invented == 0}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plan", type=Path, default=ROOT / "artifacts/evaluation/run_plan.json")
    parser.add_argument("--reviews", type=Path, default=ROOT / "artifacts/evaluation/manual_reviews.json")
    parser.add_argument("--output", type=Path, help="Write a report only when explicitly selected; stdout otherwise")
    args = parser.parse_args()
    plan = load(args.plan)
    protocol = load(ROOT / "fixtures/agent_tasks.json")
    if digest(ROOT / "fixtures/agent_tasks.json") != plan["protocol_sha256"]:
        raise SystemExit("Frozen scoring protocol changed")
    tasks = {task["id"]: task for task in protocol["tasks"] if not task["id"].startswith("T")}
    assignments = plan["runs"]
    if len(assignments) != 39 or len(tasks) != 13 or Counter(item["task_id"] for item in assignments) != Counter({task: 3 for task in tasks}):
        raise SystemExit("Expected unchanged13tasks x3repetitions")
    raw_reviews = load(args.reviews) if args.reviews.is_file() else {"reviews": []}
    reviews = {review["run_id"]: review for review in raw_reviews["reviews"]}
    if len(reviews) != len(raw_reviews["reviews"]):
        raise SystemExit("Duplicate manual reviews")
    rows = [grade(item, tasks[item["task_id"]], plan, reviews.get(item["run_id"])) for item in assignments]
    summary = aggregate(rows, protocol["model_agent_protocol"]["factual_pass_fraction_minimum"])
    report = {"evaluation_result_schema_version": "1", "grading_version": GRADING_VERSION,
              "scored_at_utc": datetime.now(timezone.utc).isoformat(), "protocol_sha256": plan["protocol_sha256"],
              "plan_sha256": digest(args.plan), "review_file_sha256": digest(args.reviews) if args.reviews.is_file() else None,
              "status": "completed" if summary["reviewed_runs"] == 39 else "not_run" if all(row["status"] == "not_run" for row in rows) else "incomplete",
              "model_metadata": plan["model_metadata"], "tool": plan["tool"], "thresholds": plan["thresholds"],
              "summary": summary, "by_kind": {kind: aggregate([row for row in rows if row["kind"] == kind], .9) for kind in ("synthetic", "genuine")},
              "by_category": {kind: aggregate([row for row in rows if row["category"] == kind], .9) for kind in sorted({row["category"] for row in rows})},
              "rows": rows,
              "limitations": [plan["model_metadata"].get("observation_limit"), "Citations are validated against original XML and recorded CLI output; narrative normalization requires a separately recorded complete manual audit."]}
    output = json.dumps(report, ensure_ascii=False, indent=2) + "\n"
    if args.output:
        args.output.write_text(output, encoding="utf-8")
    else:
        print(output, end="")


if __name__ == "__main__":
    main()
