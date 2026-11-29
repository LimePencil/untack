#!/usr/bin/env python3
"""Prepare frozen blind questions and run identities; never run or score agents."""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[1]


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def save(path: Path, value) -> None:
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "artifacts" / "evaluation")
    parser.add_argument("--binary", type=Path, help="Optional installed CLI to fingerprint and query --version")
    arguments = parser.parse_args()
    output = arguments.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    if (output / "runs").is_dir() and any((output / "runs").rglob("*.json*")):
        raise SystemExit("Evaluation runs already have artifacts; preserve their frozen plan instead of regenerating it")
    existing_plan_path = output / "run_plan.json"
    if existing_plan_path.is_file():
        existing_plan = json.loads(existing_plan_path.read_text(encoding="utf-8"))
        plan_started = existing_plan.get("status", "not_run") != "not_run"
        runs_started = any(run.get("status", "not_run") != "not_run" or run.get("agent_id") is not None
                           for run in existing_plan.get("runs", []))
        if plan_started or runs_started:
            raise SystemExit("Evaluation agents have been assigned or started; preserve their frozen plan instead of regenerating it")
    protocol_path = ROOT / "fixtures" / "agent_tasks.json"
    protocol = json.loads(protocol_path.read_text(encoding="utf-8"))
    sources = {}
    for manifest in [ROOT / "fixtures/synthetic/manifest.json", ROOT / "fixtures/genuine_manifest.json"]:
        for record in json.loads(manifest.read_text(encoding="utf-8"))["fixtures"]:
            sources[record["id"]] = record
    questions = []
    runs = []
    for task in protocol["tasks"]:
        if not task["id"].startswith(("S", "G")):
            continue
        record = sources[task["fixture"]]
        workbook = (ROOT / record.get("path", record.get("local_path", ""))).resolve()
        identity = sha256(workbook)
        if identity != record["sha256"]:
            raise SystemExit(f"Input changed against the frozen manifest: {workbook}")
        questions.append({"id": task["id"], "question": task["question"], "path": str(workbook)})
        for repetition in range(1, protocol["model_agent_protocol"]["repetitions_per_task"] + 1):
            run_id = f"{task['id']}-r{repetition}"
            runs.append({"run_id": run_id, "task_id": task["id"], "repetition": repetition,
                         "workbook_path": str(workbook), "input_sha256": identity,
                         "transcript_path": str(output / "runs" / run_id / "commands.jsonl"),
                         "answer_path": str(output / "runs" / run_id / "answer.json"),
                         "agent_id": None, "status": "not_run"})
    questions_path = output / "questions.json"
    save(questions_path, questions)
    requested = protocol["model_agent_protocol"]
    tool = {"path": None, "sha256": None, "version": None}
    if arguments.binary is not None:
        executable = arguments.binary.resolve(strict=True)
        result = subprocess.run([str(executable), "--version"], capture_output=True, check=True, timeout=5)
        tool = {"path": str(executable), "sha256": sha256(executable), "version": result.stdout.decode("utf-8").strip(),
                "version_probe_stderr": result.stderr.decode("utf-8"), "version_probe_returncode": result.returncode}
    plan = {"evaluation_schema_version": "1", "protocol_declared_on": protocol["declared_on"],
            "prepared_at_utc": datetime.now(timezone.utc).isoformat(),
            "protocol_sha256": sha256(protocol_path), "questions_sha256": sha256(questions_path),
            "model_metadata": {"requested_identifier": requested["model"], "requested_reasoning_effort": requested["reasoning_effort"],
                               "requested_provider": "OpenAI", "observed_resolved_identifier": None, "observed_provider": None,
                               "observation_limit": "Collaboration tooling exposes requested model/settings but no resolved model snapshot or provider identifier"},
            "thresholds": {key: requested[key] for key in ["factual_pass_fraction_minimum", "valid_citation_fraction_minimum", "invented_missing_formula_results_maximum"]},
            "task_count": len(questions), "repetitions_per_task": requested["repetitions_per_task"], "run_count": len(runs),
            "tool": tool, "runs": runs, "status": "not_run"}
    save(output / "run_plan.json", plan)
    print(f"Prepared {len(questions)} blind questions and {len(runs)} run assignments; no agents executed.")


if __name__ == "__main__":
    main()
