#!/usr/bin/env python3
"""Fixed synthetic table tasks; scripted workflow measurement, never agent scoring."""
from __future__ import annotations

import argparse
import hashlib
import html
import json
from pathlib import Path
import re
import subprocess
import time
from zipfile import ZipFile
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "fixtures/synthetic/agent-tables.cell"
RESULT = ROOT / "docs/TABLE_EVALUATION_RESULTS.json"
LOG_ROOT = ROOT / "docs/table-task-logs"
NS = {"s": "http://schemas.openxmlformats.org/spreadsheetml/2006/main"}
QUERIES = {"T01": "사업비", "T02": "소계", "T03": "단위"}


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def address(value: str) -> tuple[int, int]:
    match = re.fullmatch(r"([A-Z]+)([1-9][0-9]*)", value)
    if not match:
        raise ValueError(f"Invalid original coordinate: {value}")
    column = 0
    for letter in match[1]:
        column = column * 26 + ord(letter) - ord("A") + 1
    row = int(match[2])
    if row > 1_048_576 or column > 16_384:
        raise ValueError(f"Coordinate outside OOXML bounds: {value}")
    return row, column


def label(row: int, column: int) -> str:
    letters = ""
    while column:
        column, remainder = divmod(column - 1, 26)
        letters = chr(ord("A") + remainder) + letters
    return f"{letters}{row}"


def bounds(value: str) -> tuple[int, int, int, int]:
    pieces = value.split(":")
    if len(pieces) not in (1, 2):
        raise ValueError(f"Invalid range: {value}")
    start = address(pieces[0])
    end = address(pieces[-1])
    if start[0] > end[0] or start[1] > end[1]:
        raise ValueError(f"Reversed range: {value}")
    return *start, *end


def oracle() -> dict:
    # These paths are checked author-known fixture parts, not parser output.
    with ZipFile(FIXTURE) as archive:
        sheet = ET.fromstring(archive.read("xl/worksheets/sheet1.xml"))
        workbook = ET.fromstring(archive.read("xl/workbook.xml"))
    cells = {}
    for cell in sheet.findall("s:sheetData/s:row/s:c", NS):
        if cell.get("t") == "inlineStr":
            value = "".join(node.text or "" for node in cell.findall("s:is/s:t", NS))
            kind = "string"
        else:
            scalar = cell.find("s:v", NS)
            value = scalar.text if scalar is not None else None
            kind = "number"
        cells[cell.attrib["r"]] = {"kind": kind, "value": value}
    return {
        "file_hash": sha256(FIXTURE.read_bytes()),
        "sheet_id": f"sheet:{workbook.find('s:sheets/s:sheet', NS).attrib['sheetId']}",
        "sheet_name": workbook.find("s:sheets/s:sheet", NS).attrib["name"],
        "cells": cells,
        "hidden_rows": {int(row.attrib["r"]) for row in sheet.findall("s:sheetData/s:row", NS) if row.get("hidden") == "1"},
        "merges": {merge.attrib["ref"] for merge in sheet.findall("s:mergeCells/s:mergeCell", NS)},
    }


def display_path(path: Path) -> str:
    try:
        return str(path.resolve().relative_to(ROOT))
    except ValueError:
        return str(path.resolve())


def run(binary: Path, task: str, arm: str, ordinal: int, args: list[str]) -> tuple[dict, dict]:
    argv = [str(binary), args[0], str(FIXTURE), *args[1:]]
    began = time.monotonic()
    completed = subprocess.run(argv, cwd=ROOT, capture_output=True, check=False)
    elapsed_ms = round((time.monotonic() - began) * 1000, 3)
    directory = LOG_ROOT / task
    directory.mkdir(parents=True, exist_ok=True)
    prefix = directory / f"{arm}-{ordinal:02d}-{args[0]}"
    stdout_path = prefix.with_suffix(".stdout.json")
    stderr_path = prefix.with_suffix(".stderr.txt")
    stdout_path.write_bytes(completed.stdout)
    stderr_path.write_bytes(completed.stderr)
    log = {
        "argv": [display_path(binary), args[0], display_path(FIXTURE), *args[1:]],
        "exit_status": completed.returncode,
        "elapsed_ms": elapsed_ms,
        "stdout_bytes": len(completed.stdout),
        "stderr_bytes": len(completed.stderr),
        "stdout_sha256": sha256(completed.stdout),
        "stderr_sha256": sha256(completed.stderr),
        "stdout_log": display_path(stdout_path),
        "stderr_log": display_path(stderr_path),
    }
    if completed.returncode not in (0, 2):
        raise RuntimeError(f"Task command failed: {log}; {completed.stderr.decode(errors='replace')}")
    decoded = json.loads(completed.stdout)
    if "response_status" in decoded and decoded["response_status"] != "complete":
        raise RuntimeError(f"Default fixed task unexpectedly truncated: {log}")
    return decoded, log


def sources(document: object) -> list[dict]:
    found = []
    if isinstance(document, dict):
        if {"file_hash", "sheet_id", "range"} <= document.keys():
            found.append(document)
        for value in document.values():
            found.extend(sources(value))
    elif isinstance(document, list):
        for value in document:
            found.extend(sources(value))
    return found


def valid_source(source: dict, expected: dict) -> bool:
    if source["file_hash"] != expected["file_hash"]:
        return False
    if source["sheet_id"] is None:
        return source["range"] is None  # Document-level query evidence.
    if source["sheet_id"] != expected["sheet_id"]:
        return False
    if source["range"] is not None:
        try:
            bounds(source["range"])
        except (TypeError, ValueError):
            return False
    return True


def read_cells(document: dict, expected: dict) -> dict:
    observed = {}
    for item in document["items"]:
        if item["kind"] != "cell":
            continue
        cell = item["data"]
        coordinate = cell["address"]
        assert item["source"]["range"] == coordinate
        assert coordinate in expected["cells"], f"Fabricated stored cell {coordinate}"
        value = cell["stored"]["value"]
        if expected["cells"][coordinate]["kind"] == "string":
            assert value["type"] == "string"
            observed[coordinate] = value["value"]
        else:
            assert value["type"] == "number"
            assert cell["stored"]["raw_value"]["state"] == "text"
            observed[coordinate] = cell["stored"]["raw_value"]["text"]
    return observed


def markdown_cells(document: dict, expected: dict) -> tuple[dict, set[int]]:
    assert document["complete_for_requested_range"] is True
    top, left, bottom, right = bounds(document["source"]["range"])
    observed = {}
    hidden = set()
    coordinates = set()
    for line in document["markdown"].splitlines():
        if not re.match(r"^\| [0-9]", line):
            continue
        fields = line.split("|")[1:-1]
        row = int(re.match(r"\s*([0-9]+)", fields[0])[1])
        if "(hidden)" in fields[0]:
            hidden.add(row)
        assert len(fields) == right - left + 2
        for column, field in enumerate(fields[1:], left):
            coordinate = label(row, column)
            marker = f" [{coordinate}]"
            assert marker in field
            value = html.unescape(field.strip().rsplit(marker, 1)[0].replace("<br>", "\n"))
            coordinates.add(coordinate)
            if coordinate in expected["cells"]:
                observed[coordinate] = value
            else:
                assert value == "[absent]", f"Fabricated merged/absent content at {coordinate}: {value}"
    assert coordinates == {label(row, column) for row in range(top, bottom + 1) for column in range(left, right + 1)}
    assert {source["range"] for source in document["cell_sources"]} == coordinates
    return observed, hidden


def score(task: str, arm: str, responses: list[dict], expected: dict) -> dict:
    references = [source for response in responses for source in sources(response)]
    valid = sum(valid_source(source, expected) for source in references)
    assert references and valid == len(references)
    if arm == "baseline":
        observed = read_cells(responses[-1], expected)
        assert responses[-1]["include_hidden"] is True
        hidden = {item["data"]["row"] for item in responses[-1]["items"] if item["kind"] == "row" and item["data"]["hidden"]}
        # Original coordinates carry no logical table boundaries or unit scope;
        # the baseline leaves those interpretations unset.
        sheet_metadata = [item["data"] for item in responses[-1]["items"] if item["kind"] == "sheet"]
        ambiguity = (responses[-1]["operation"] == "read"
            and len(sheet_metadata) == 1
            and sheet_metadata[0]["absent_records"] == "not_materialized; only explicit stored cells are returned"
            and not any(item["kind"] in ("table", "table_candidate", "suggestion") for response in responses for item in response["items"]))
        ambiguity_basis = "No logical table boundary or effective unit is asserted; original absent-record policy and missing row 6 remain inspectable."
    else:
        table_response, rendered = responses
        assert table_response["includes_hidden_sheets_rows_columns"] is True
        observed, hidden = markdown_cells(rendered, expected)
        candidates = table_response["candidates"]
        assert len(candidates) == 4
        assert all(candidate["uncertainty"] for candidate in candidates)
        for candidate in candidates:
            top, left, bottom, right = bounds(candidate["source"]["range"])
            assert candidate["contains_hidden_rows"] == any(top <= row <= bottom for row in expected["hidden_rows"])
            assert candidate["contains_hidden_columns"] is False
            assert candidate["stored_cell_count"] == sum(top <= address(coordinate)[0] <= bottom and left <= address(coordinate)[1] <= right for coordinate in expected["cells"])
            for merge in candidate["merged_headers"]:
                assert merge["range"]["range"] in expected["merges"]
                assert merge["anchor"]["range"] == merge["range"]["range"].split(":")[0]
        ambiguity = all(any("spacers" in message for message in candidate["uncertainty"]) for candidate in candidates)
        ambiguity_basis = "Every proposed region carries explicit spacer uncertainty; unit scopes remain unverified."
        annotations = [item for candidate in candidates for field in ("headers", "repeated_headers", "titles", "units", "totals", "notes") for item in candidate[field]]
        for item in annotations:
            assert item["uncertainty"] and item["sources"]
            first = item["sources"][0]["range"]
            assert first in expected["cells"]
            assert item["text"] == expected["cells"][first]["value"]
            assert all(source["range"] in expected["cells"] for source in item["sources"])
        if task == "T01":
            for kind, coordinate in (("titles", "A1"), ("units", "A2"), ("notes", "A10")):
                assert any(item["sources"][0]["range"] == coordinate for candidate in candidates for item in candidate[kind])
            assert any(merge["range"]["range"] == "A1:C1" and merge["anchor"]["range"] == "A1" for candidate in candidates for merge in candidate["merged_headers"])
        elif task == "T02":
            assert {(bounds(candidate["source"]["range"])[1], bounds(candidate["source"]["range"])[3]) for candidate in candidates} == {(1, 3), (5, 7)}
            assert {item["sources"][0]["range"] for candidate in candidates for item in candidate["repeated_headers"]} == {"A7", "B7", "C7", "E7", "F7", "G7"}
            assert {address(item["sources"][0]["range"])[0] for candidate in candidates for item in candidate["totals"]} == {5, 9}
        else:
            conflict = [candidate for candidate in candidates if candidate["conflicting_units"]]
            assert conflict and any({"A2", "B11"} <= {item["sources"][0]["range"] for item in candidate["units"]} for candidate in conflict)
            assert any("ambiguous" in message for candidate in conflict for message in candidate["uncertainty"])
    assert observed == {coordinate: cell["value"] for coordinate, cell in expected["cells"].items()}
    assert hidden == expected["hidden_rows"]
    assert ambiguity
    return {
        "valid_source_references": valid,
        "total_source_references": len(references),
        "source_reference_resolvability_fraction": valid / len(references),
        "original_cells_retained": len(observed),
        "original_cells_expected": len(expected["cells"]),
        "original_cell_retention_fraction": len(observed) / len(expected["cells"]),
        "hidden_rows_retained": sorted(hidden),
        "ambiguity_pass": ambiguity,
        "ambiguity_basis": ambiguity_basis,
        "factual_evidence_pass": True,
    }


def main() -> None:
    global RESULT, LOG_ROOT
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=ROOT / "target/debug/untack")
    parser.add_argument("--result", type=Path, default=RESULT)
    parser.add_argument("--log-root", type=Path, default=LOG_ROOT)
    args = parser.parse_args()
    RESULT = args.result.resolve()
    LOG_ROOT = args.log_root.resolve()
    RESULT.parent.mkdir(parents=True, exist_ok=True)
    binary = args.binary.resolve()
    binary_hash = sha256(binary.read_bytes())
    source_paths = sorted((ROOT / "crates").glob("*/src/**/*.rs")) + [ROOT / "Cargo.toml", ROOT / "Cargo.lock", Path(__file__).resolve()]
    source_hashes = {display_path(path): sha256(path.read_bytes()) for path in source_paths}
    expected = oracle()
    tasks = json.loads((ROOT / "fixtures/agent_tasks.json").read_text())
    outcomes = []
    for task, query in QUERIES.items():
        question = next(item["question"] for item in tasks["tasks"] if item["id"] == task)
        arms = {}
        for arm in ("baseline", "intervention"):
            responses = []
            logs = []
            if arm == "baseline":
                inspected, log = run(binary, task, arm, 1, ["inspect"])
                responses.append(inspected)
                logs.append(log)
                sheets = [item["data"] for item in inspected["items"] if item["kind"] == "sheet"]
                assert len(sheets) == 1
                requested = sheets[0]["observed_bounds"]
                selector = sheets[0]["id"]
                found, log = run(binary, task, arm, 2, ["find", "--sheet", selector, "--query", query])
                responses.append(found)
                logs.append(log)
                final, log = run(binary, task, arm, 3, ["read", "--sheet", selector, "--range", requested])
            else:
                suggestions, log = run(binary, task, arm, 1, ["tables"])
                responses.append(suggestions)
                logs.append(log)
                sheet_ids = {candidate["source"]["sheet_id"] for candidate in suggestions["candidates"]}
                assert len(sheet_ids) == 1
                selector = sheet_ids.pop()
                regions = [bounds(candidate["source"]["range"]) for candidate in suggestions["candidates"]]
                requested = f"{label(min(item[0] for item in regions), min(item[1] for item in regions))}:{label(max(item[2] for item in regions), max(item[3] for item in regions))}"
                final, log = run(binary, task, arm, 2, ["read-table", "--sheet", selector, "--range", requested])
            responses.append(final)
            logs.append(log)
            checks = score(task, arm, responses, expected)
            arms[arm] = {
                "requested_original_range": requested,
                "tool_calls": len(logs),
                "response_utf8_bytes": sum(log["stdout_bytes"] for log in logs),
                "commands": logs,
                "checks": checks,
            }
        baseline = arms["baseline"]
        intervention = arms["intervention"]
        outcomes.append({"task_id": task, "question": question, **arms, "comparison": {
            "tool_calls_saved": baseline["tool_calls"] - intervention["tool_calls"],
            "response_bytes_saved": baseline["response_utf8_bytes"] - intervention["response_utf8_bytes"],
            "scripted_improvement_pass": all(arm["checks"]["factual_evidence_pass"] for arm in arms.values()) and (intervention["tool_calls"] < baseline["tool_calls"] or intervention["response_utf8_bytes"] < baseline["response_utf8_bytes"]),
        }})
    version = subprocess.run([str(binary), "--version"], cwd=ROOT, capture_output=True, check=True).stdout.decode().strip()
    if sha256(binary.read_bytes()) != binary_hash:
        raise RuntimeError("CLI executable changed during measurement; do not mix executable versions.")
    if any(sha256(path.read_bytes()) != source_hashes[display_path(path)] for path in source_paths):
        raise RuntimeError("Working source changed during measurement; repeat when the source snapshot is stable.")
    result = {
        "evaluation_kind": "scripted_synthetic_workflow_comparison",
        "date": "2026-10-15",
        "protocol": "docs/TABLES.md#scripted-comparison-protocol",
        "repeat_count": 1,
        "binary": display_path(binary),
        "binary_sha256": binary_hash,
        "cli_version": version,
        "fixture": display_path(FIXTURE),
        "fixture_sha256": expected["file_hash"],
        "oracle": "author_known_fixture_package_xml",
        "source_hashes": source_hashes,
        "tasks": outcomes,
        "overall_scripted_improvement_pass": all(task["comparison"]["scripted_improvement_pass"] for task in outcomes),
        "model_agent_accuracy": {"status": "not_run", "accuracy": None},
        "genuine_hancell_table_quality": {"status": "unmeasured", "quality": None},
        "scope": "Three fixed synthetic questions, default budgets, deterministic known operations. Does not establish autonomous agent improvement or genuine HanCell table quality.",
    }
    RESULT.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n")
    print(json.dumps({"result": display_path(RESULT), "tasks": [{"id": task["task_id"], "calls": [task["baseline"]["tool_calls"], task["intervention"]["tool_calls"]], "bytes": [task["baseline"]["response_utf8_bytes"], task["intervention"]["response_utf8_bytes"]], "pass": task["comparison"]["scripted_improvement_pass"]} for task in outcomes]}, ensure_ascii=False))


if __name__ == "__main__":
    main()
