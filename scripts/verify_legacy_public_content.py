#!/usr/bin/env python3
"""Check genuine legacy cell values against the author's independently published HTML.

The expected values are parsed only from hash-pinned, retained public HTML. The
research decoder or production extraction is an observation, never an oracle.
No workbook or formula is executed; formula checks use saved cache values.
"""

from __future__ import annotations

import argparse
from decimal import Decimal, InvalidOperation, ROUND_HALF_UP
import hashlib
from html.parser import HTMLParser
import json
from pathlib import Path
import re
import sys


ROOT = Path(__file__).resolve().parents[1]
PUBLIC = ROOT / "data/legacy-research/public"
HTML_SHA256 = "eb200f130c5eb1e2fb34512217ad57218d89ec46aff0f1e68f87d92996385157"
WORKBOOK_SHA256 = "fd446c1a00e9a6df5a2d79bb6df5e744e76df3efea95e96785e3f65746748dbb"
ITQ_WORKBOOK_SHA256 = "16e1a8d7fc9724c30461f7b8074c00efdce04e4eba502d669a6b34e9f6a1d82b"
ITQ_PDF_SHA256 = "12af64b19006d4618d1722c797acb9057e0a8e01497242c84faaa4278f8a3b1a"
ITQ_PDF_TEXT_SHA256 = "ebca2c63137177a1cb88118afd74f383601039bcdcbb0e8fadc6d39fc37e0ccf"
HEADERS = ["LV", "EXP", "EXP증가량", "EXP증가비율"]
# These identify the workbook's new-data columns. They do not supply cell values.
HEADER_ALIASES = ["LV", "EXP (new)", "EXP증가량 (new)", "EXP증가량 (%,new)"]
MAX_INPUT_BYTES = 16 * 1024 * 1024


def normalize(value: str) -> str:
    return " ".join(value.split())


class Tables(HTMLParser):
    """Retain table cell text without executing scripts or using page metadata."""

    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.tables: list[list[list[str]]] = []
        self.table: list[list[str]] | None = None
        self.row: list[str] | None = None
        self.cell: list[str] | None = None
        self.depth = 0

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        if tag == "table":
            self.depth += 1
            if self.depth != 1:
                raise ValueError("Nested tables are outside this frozen-source parser")
            self.table = []
        elif tag == "tr" and self.table is not None:
            if self.row is not None:
                raise ValueError("Unclosed HTML table row")
            self.row = []
        elif tag in {"td", "th"} and self.row is not None:
            if self.cell is not None:
                raise ValueError("Unclosed HTML table cell")
            self.cell = []

    def handle_data(self, data: str) -> None:
        if self.cell is not None:
            self.cell.append(data)

    def handle_endtag(self, tag: str) -> None:
        if tag in {"td", "th"} and self.cell is not None:
            assert self.row is not None
            self.row.append(normalize("".join(self.cell)))
            self.cell = None
        elif tag == "tr" and self.row is not None:
            assert self.table is not None
            self.table.append(self.row)
            self.row = None
        elif tag == "table" and self.table is not None:
            self.tables.append(self.table)
            self.table = None
            self.depth -= 1


def read_bytes(path: Path) -> bytes:
    if path.stat().st_size > MAX_INPUT_BYTES:
        raise ValueError(f"Input exceeds {MAX_INPUT_BYTES} bytes: {path}")
    return path.read_bytes()


def freeze_html(path: Path) -> dict:
    data = read_bytes(path)
    digest = hashlib.sha256(data).hexdigest()
    if digest != HTML_SHA256:
        raise ValueError(f"Public HTML hash changed: {digest}; expected {HTML_SHA256}")
    parser = Tables()
    parser.feed(data.decode("utf-8"))
    matches = [table for table in parser.tables if table and table[0] == HEADERS]
    if len(matches) != 1:
        raise ValueError(f"Expected exactly one four-column published table; got {len(matches)}")
    table = matches[0]
    if len(table) != 251 or any(len(row) != 4 for row in table):
        raise ValueError("Published table is not the frozen header plus 250 four-cell rows")
    expected = []
    for level, row in enumerate(table[1:], start=1):
        if row[0] != str(level):
            raise ValueError(f"Published level sequence differs at row {level}")
        for column, text in enumerate(row):
            if text != "-":
                number = Decimal(text.replace(",", ""))
                if not number.is_finite() or (column != 3 and number != number.to_integral()):
                    raise ValueError(f"Unexpected published numeric value: {text}")
        expected.append({"level": level, "published_cells": row})
    return {
        "schema_version": 1,
        "expected_value_origin": "Hash-pinned author-published HTML table only; no binary parser data",
        "source_url": "https://maplestory.pe.kr/2436",
        "source_html_sha256": digest,
        "source_page_published_date": "2013-02-03",
        "source_page_modified_date": "2022-09-22",
        "workbook_sha256": WORKBOOK_SHA256,
        "headers": HEADERS,
        "row_count": len(expected),
        "expected_cells_per_region": len(expected) * 4,
        "expected": expected,
        "comparison_rule": {
            "integer_columns": "Exact numeric equality after removing published thousands separators",
            "ratio_column": "Saved numeric value rounded to two decimals using Decimal ROUND_HALF_UP",
            "dash": "Exact literal string '-'",
            "headers": "Identify new-data columns by declared label aliases, independently of values",
            "formula_semantics": "Saved results only; formulas are not evaluated or independently verified",
        },
        "workbook_header_aliases": dict(zip(HEADERS, HEADER_ALIASES)),
    }


def coordinates(address: str) -> tuple[int, int]:
    match = re.fullmatch(r"([A-Z]+)([1-9][0-9]*)", address)
    if not match:
        raise ValueError(f"Invalid cell coordinate: {address}")
    column = 0
    for char in match[1]:
        column = column * 26 + ord(char) - ord("A") + 1
    return int(match[2]), column


def address(row: int, column: int) -> str:
    text = ""
    while column:
        column, remainder = divmod(column - 1, 26)
        text = chr(ord("A") + remainder) + text
    return f"{text}{row}"


def observations(path: Path, research: bool, expected_sha: str = WORKBOOK_SHA256) -> tuple[list[dict], str]:
    data = read_bytes(path)
    document = json.loads(data)
    digest = document.get("sha256") if research else document.get("source", {}).get("sha256")
    if digest != expected_sha:
        raise ValueError(f"Observation belongs to another original workbook: {digest}")
    sheets = []
    for sheet in document["sheets"]:
        cells = {}
        for cell in sheet["cells"]:
            if research:
                coord = (cell["row"], cell["column"])
                value = cell.get("value")
                kind = cell.get("kind")
                formula = bool(cell.get("formula"))
            else:
                coord = coordinates(cell["address"])
                formula = cell.get("formula") is not None
                typed = (cell["formula"].get("cache", {}).get("value") if formula
                         else cell.get("stored", {}).get("value")) or {}
                kind = typed.get("type")
                value = typed.get("value")
            if coord in cells:
                raise ValueError(f"Duplicate observed coordinate: {sheet['name']}!{coord}")
            cells[coord] = {"kind": kind, "value": value, "formula": formula}
        sheets.append({"name": sheet["name"], "cells": cells})
    return sheets, hashlib.sha256(data).hexdigest()


def equal_published(text: str, observed: dict | None, ratio: bool) -> bool:
    if observed is None:
        return False
    if text == "-":
        return observed["kind"] in {"string", "text"} and observed["value"] == "-"
    if observed["kind"] != "number" or isinstance(observed["value"], bool):
        return False
    try:
        number = Decimal(str(observed["value"]))
        expected = Decimal(text.replace(",", ""))
        if not number.is_finite():
            return False
        return (number.quantize(Decimal("0.01"), rounding=ROUND_HALF_UP) == expected
                if ratio else number == expected)
    except (InvalidOperation, ValueError):
        return False


def compare(oracle: dict, path: Path, research: bool) -> dict:
    sheets, digest = observations(path, research)
    regions = []
    for sheet in sheets:
        cells = sheet["cells"]
        header_rows = sorted({row for (row, _), cell in cells.items()
                              if cell["kind"] in {"text", "string"} and cell["value"] == "LV"})
        for header_row in header_rows:
            aliases = {}
            for alias in HEADER_ALIASES:
                matches = [column for (row, column), cell in cells.items()
                           if row == header_row and cell["kind"] in {"text", "string"}
                           and normalize(str(cell["value"])) == alias]
                if len(matches) != 1:
                    break
                aliases[alias] = matches[0]
            if len(aliases) != 4:
                continue
            columns = [aliases[alias] for alias in HEADER_ALIASES]
            failures = []
            checks = 0
            formula_checks = 0
            for expected_row in oracle["expected"]:
                row = header_row + expected_row["level"]
                for index, published in enumerate(expected_row["published_cells"]):
                    coord = (row, columns[index])
                    cell = cells.get(coord)
                    checks += 1
                    formula_checks += int(bool(cell and cell["formula"]))
                    if not equal_published(published, cell, ratio=index == 3):
                        failures.append({"address": address(*coord), "published": published,
                                         "observed": cell})
            regions.append({"sheet": sheet["name"], "header_row": header_row,
                            "column_mapping": {header: address(header_row, column)
                                               for header, column in zip(HEADERS, columns)},
                            "checks": checks, "formula_cache_checks": formula_checks,
                            "passed": checks - len(failures), "failures": failures})
    # Both copies of the author's new-data table are expected; do not silently
    # accept only one discovered range or let an absent table yield a vacuous pass.
    if len(regions) != 2:
        raise ValueError(f"Expected two uniquely labeled new-data regions; got {len(regions)}")
    return {"observation": str(path), "observation_sha256": digest,
            "observation_kind": "independent research record census" if research else "production extraction",
            "regions": regions, "checks": sum(region["checks"] for region in regions),
            "passed": sum(region["passed"] for region in regions),
            "failures": sum(len(region["failures"]) for region in regions)}


def freeze_itq_guide() -> dict:
    """Derive four explicit cell-entry instructions from companion PDF page 33."""
    pdf = PUBLIC / "references/ITQ_2010_hancell_guide_v4.pdf"
    text = pdf.with_suffix(".txt")
    for path, expected in [(pdf, ITQ_PDF_SHA256), (text, ITQ_PDF_TEXT_SHA256)]:
        digest = hashlib.sha256(read_bytes(path)).hexdigest()
        if digest != expected:
            raise ValueError(f"ITQ companion source hash changed: {path}: {digest}")
    section = text.read_text().split("[PDF page 33]\n", 1)[1].split("[PDF page 34]", 1)[0]
    # Remove wrapping whitespace from PDF extraction; do not fill values from
    # workbook observations. The guide explicitly names all four coordinates.
    pattern = (r"①\[B13\]셀은([^,]+),\[C13\]셀은([^,]+),"
               r"\[B14\]셀은\[([^\]]+)\],\[C15\]셀은\[([^\]]+)\]을입력합니다\.")
    matches = re.findall(pattern, "".join(section.split()))
    if len(matches) != 1:
        raise ValueError("Expected exactly one four-cell instruction on ITQ PDF page 33")
    return {
        "expected_value_origin": "Explicit cell-entry instructions in companion guide PDF; no workbook parser data",
        "source_url": "https://t1.daumcdn.net/cfile/tistory/14488E4A515E296331",
        "source_page": "https://ming0211.tistory.com/269",
        "pdf_sha256": ITQ_PDF_SHA256,
        "pdf_text_sha256": ITQ_PDF_TEXT_SHA256,
        "pdf_text_extractor": "pypdf 6.1.1 PdfReader.pages[i].extract_text()",
        "pdf_page_one_based": 33,
        "printed_guide_page": 66,
        "workbook_sha256": ITQ_WORKBOOK_SHA256,
        "sheet": "제2작업",
        "expected": [{"address": coord, "type": "text", "value": value}
                     for coord, value in zip(["B13", "C13", "B14", "C15"], matches[0])],
        "comparison_rule": "Exact text after removing whitespace added by PDF/workbook line wrapping",
        "limit": "The numeric filter threshold is stored as criterion text, not an ordinary numeric cell",
    }


def compare_itq(oracle: dict, path: Path, research: bool) -> dict:
    sheets, digest = observations(path, research, expected_sha=ITQ_WORKBOOK_SHA256)
    matches = [sheet for sheet in sheets if sheet["name"] == oracle["sheet"]]
    if len(matches) != 1:
        raise ValueError("ITQ guide sheet must match exactly once")
    failures = []
    for fact in oracle["expected"]:
        cell = matches[0]["cells"].get(coordinates(fact["address"]))
        if (cell is None or cell["kind"] not in {"text", "string"}
                or "".join(str(cell["value"]).split()) != fact["value"]):
            failures.append({"address": fact["address"], "published": fact["value"], "observed": cell})
    return {"observation": str(path), "observation_sha256": digest,
            "observation_kind": "ITQ research record census" if research else "ITQ production extraction",
            "checks": len(oracle["expected"]), "passed": len(oracle["expected"]) - len(failures),
            "failures": len(failures), "failure_details": failures,
            "source_pdf_page_one_based": oracle["pdf_page_one_based"]}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--html", type=Path, default=PUBLIC / "maplestory_2436.html")
    parser.add_argument("--research-json", type=Path)
    parser.add_argument("--extraction-json", type=Path)
    parser.add_argument("--itq-research-json", type=Path)
    parser.add_argument("--itq-extraction-json", type=Path)
    parser.add_argument("--oracle-output", type=Path, default=PUBLIC / "oracle_maplestory_html.json")
    parser.add_argument("--report", type=Path, default=PUBLIC / "oracle_maplestory_report.json")
    args = parser.parse_args()
    oracle = freeze_html(args.html)
    results = []
    if args.research_json:
        results.append(compare(oracle, args.research_json, research=True))
    if args.extraction_json:
        results.append(compare(oracle, args.extraction_json, research=False))
    itq = None
    if args.itq_research_json or args.itq_extraction_json:
        itq = freeze_itq_guide()
        if args.itq_research_json:
            results.append(compare_itq(itq, args.itq_research_json, research=True))
        if args.itq_extraction_json:
            results.append(compare_itq(itq, args.itq_extraction_json, research=False))
    report = {
        "method": "Expected values independently transcribed by HTMLParser from hash-pinned author HTML",
        "source_html_sha256": oracle["source_html_sha256"],
        "workbook_sha256": WORKBOOK_SHA256,
        "unique_published_expected_values": oracle["expected_cells_per_region"],
        "scope": "250 published rows, four values per row, compared in two independently located new-data regions",
        "limits": ["No native HanCell rendering or open/save oracle", "No formula evaluation or token verification",
                   "Two-decimal comparison of published ratio display; other numeric columns exact",
                   "The source page was published in 2013 and modified in 2022; retained HTML hash pins the actual oracle"],
        "results": results,
    }
    outputs = [(args.oracle_output, oracle), (args.report, report)]
    if itq:
        report["itq_companion_expected_values"] = len(itq["expected"])
        outputs.append((args.oracle_output.parent / "oracle_itq_guide.json", itq))
    for output, value in outputs:
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n")
    print(json.dumps({"oracle_rows": oracle["row_count"],
                      "unique_published_values": oracle["expected_cells_per_region"],
                      "comparisons": [{key: value[key] for key in ["observation_kind", "checks", "passed", "failures"]}
                                      for value in results]}, ensure_ascii=False))
    return int(any(result["failures"] for result in results))


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (ValueError, KeyError, OSError) as error:
        print(f"Legacy public-content verification failed: {error}", file=sys.stderr)
        sys.exit(1)
