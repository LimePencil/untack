#!/usr/bin/env python3
"""Reproduce the 19 grader checks completed before any agent answer was read.

Only reads authored fixtures and the frozen grader.
"""
from contextlib import closing
import json
from pathlib import Path

import score_evaluation as grader

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts/score_evaluation.py"


def main():
    protocol = json.loads((ROOT / "fixtures/agent_tasks.json").read_text())
    tasks = {task["id"]: task for task in protocol["tasks"] if not task["id"].startswith("T")}
    if len(tasks) != 13 or not all(grader.requirements(task) for task in tasks.values()):
        raise AssertionError("Expected grading requirements for all 13 tasks")
    manifest = json.loads((ROOT / "fixtures/synthetic/manifest.json").read_text())
    fixtures = {item["id"]: item for item in manifest["fixtures"]}

    def oracle(name):
        fixture = fixtures[name]
        return grader.Oracle({
            "workbook_path": str(ROOT / fixture["path"]),
            "input_sha256": fixture["sha256"],
        })

    checks = 0

    def check(condition, message):
        nonlocal checks
        if not condition:
            raise AssertionError(message)
        checks += 1

    def check_rejected(action, message):
        nonlocal checks
        try:
            action()
        except ValueError:
            checks += 1
        else:
            raise AssertionError(message)

    with closing(oracle("agent-report")) as report, closing(oracle("cell-semantics")) as semantics:
        check(report.fact("sheet:1", "B8", "number") == 3000, "Unexpected saved total in B8")
        check(semantics.fact("sheet:1", "B1", "cache") == "missing", "Expected missing cache in B1")
        check_rejected(lambda: semantics.fact("sheet:1", "B1", "number"),
                       "Missing cache became a number")
        for address, expected in [("A1", "absent"), ("A2", "explicit_blank"), ("A3", "empty_string")]:
            check(semantics.fact("sheet:1", address, "classification") == expected,
                  f"Expected {address} to be {expected}")
        check(not grader.same("number", True, 1), "Boolean true matched the number 1")
        source = {"file_hash": fixtures["agent-report"]["sha256"], "sheet_id": "sheet:1", "range": "B8"}
        check(report.source_valid(source) and not report.source_valid({**source, "file_hash": "0" * 64}),
              "Expected only the original source hash to validate")
        check(not report.source_valid({**source, "range": "XFE1"}), "Accepted an out-of-bounds source")
        answer = {"answer_text": "", "claims": [{"value": 3001}]}
        claim = {"field": "number", "value": 3000, "answer_pointer": "/claims/0/value"}
        check(not grader.bound_to_answer(answer, claim), "Bound a number to a different answer value")

        fact = {"source": source, "address": "B8", "field": "number", "value": 3000}
        metadata = {"rows": {}, "columns": {}}
        check(not grader.retrieved_fact(fact, ({}, metadata), report),
              "Accepted a fact without retrieved evidence")
        cell = {
            "address": "B8",
            "stored": {"raw_value": {"state": "text", "text": "3000"}, "value": None},
            "formula": {
                "text": "SUM(B4:B5)",
                "cache": {
                    "raw": {"state": "text", "text": "3000"},
                    "value": {"type": "number", "value": 3000},
                    "freshness": "unknown",
                },
            },
        }
        check(grader.retrieved_fact(fact, ({("sheet:1", "B8"): [cell]}, metadata), report),
              "Rejected the retrieved saved total")
        for address, field, value, number, pattern in [
            ("B10", "generated_text", "000123", 123, "000000"),
            ("D4", "duration_hours", 36, 1.5, "[h]:mm:ss"),
        ]:
            cell = {"address": address, "stored": {"value": {"type": "number", "value": number}},
                    "style": {"number_format_code": pattern}}
            fact = {"source": {**source, "range": address}, "address": address, "field": field, "value": value}
            check(grader.retrieved_fact(fact, ({("sheet:1", address): [cell]}, metadata), report),
                  f"Rejected the retrieved {field} in {address}")

        task = tasks["S02"]
        calculation = {"sheet_id": "sheet:1", "addresses": ["B4", "B5"], "operands": [1200, 1800],
                       "result": 3000, "excluded_rows": [6, 8]}
        grader.check_calculation(task, calculation, report)
        checks += 1
        for changed in [{"result": 3500}, {"excluded_rows": []}]:
            invalid = {**calculation, **changed}
            check_rejected(lambda: grader.check_calculation(task, invalid, report),
                           f"Accepted a calculation with {changed}")
        answer = {"calculations": [{"operands": [1200, 1800], "result": 3000,
                                   "included_rows": [4, 5], "excluded_rows": []}]}
        claim = {**calculation, "answer_calculation_pointer": "/calculations/0"}
        check(not grader.calculation_bound(answer, claim),
              "Bound a calculation without the required row exclusions")
        result = {"status": "not_run", "factual_pass": None, "valid_citations": 0,
                  "total_citations": 0, "invented_missing_results": 0}
        check(not grader.aggregate([result], .9)["release_gate_pass"],
              "An incomplete run passed the release gate")

    if checks != 19:
        raise AssertionError(f"Expected 19 pre-answer grader checks, ran {checks}")
    print(f"All {checks} pre-answer grader checks pass.")
    print("Grader SHA256:", grader.digest(SCRIPT))


if __name__ == "__main__":
    main()
