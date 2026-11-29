#!/usr/bin/env python3
"""Run the evaluation CLI, preserving output/exit while logging command evidence.

Usage: python3 eval_command.py --run-id S01-r1 -- /absolute/untack inspect FILE
The logger reads no expected answers and does not score answers.
"""
from __future__ import annotations

import argparse
import base64
from datetime import datetime, timezone
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]


def identity(path: Path) -> dict:
    digest = hashlib.sha256()
    try:
        with path.open("rb") as stream:
            for block in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(block)
        return {"path": str(path.resolve()), "sha256": digest.hexdigest(), "size_bytes": path.stat().st_size}
    except OSError as error:
        return {"path": str(path.resolve()), "sha256": None, "size_bytes": None, "identity_error": str(error)}


def decode_output(data: bytes) -> tuple[str, str | None]:
    try:
        return data.decode("utf-8"), None
    except UnicodeDecodeError:
        return data.decode("utf-8", errors="replace"), base64.b64encode(data).decode("ascii")


def append_record(path: Path, record: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a+", encoding="utf-8") as transcript:
        # Concurrent commands for the same run get complete, ordered JSON lines.
        fcntl.flock(transcript.fileno(), fcntl.LOCK_EX)
        transcript.seek(0)
        record["sequence"] = sum(1 for line in transcript if line.strip()) + 1
        transcript.seek(0, os.SEEK_END)
        transcript.write(json.dumps(record, ensure_ascii=False, separators=(",", ":")) + "\n")
        transcript.flush()
        os.fsync(transcript.fileno())
        fcntl.flock(transcript.fileno(), fcntl.LOCK_UN)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--artifact-root", type=Path, default=ROOT / "artifacts" / "evaluation")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    arguments = parser.parse_args()
    if re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,127}", arguments.run_id) is None:
        parser.error("run-id must be a simple artifact name")
    command = arguments.command
    if command and command[0] == "--":
        command = command[1:]
    if not command:
        parser.error("provide the installed CLI command after --")
    executable = shutil.which(command[0])
    if executable is None:
        parser.error(f"executable not found: {command[0]}")
    resolved_executable = Path(executable).resolve()
    canonical_command = [str(resolved_executable), *command[1:]]
    artifact_root = arguments.artifact_root.resolve()
    plan_path = artifact_root / "run_plan.json"
    plan = json.loads(plan_path.read_text(encoding="utf-8")) if plan_path.is_file() else {}
    assignment = next((item for item in plan.get("runs", []) if item["run_id"] == arguments.run_id), None)
    input_paths: dict[str, dict] = {}
    if assignment is not None:
        assigned_path = Path(assignment["workbook_path"]).resolve()
        input_paths[str(assigned_path)] = {"assigned_workbook": True, "present_in_argv": False}
    for argument in command[1:]:
        if argument.startswith("-"):
            continue
        candidate = Path(argument)
        if candidate.is_file():
            name = str(candidate.resolve())
            input_paths.setdefault(name, {"assigned_workbook": False})["present_in_argv"] = True
    tool = identity(resolved_executable)
    inputs = [{**identity(Path(path)), **role} for path, role in input_paths.items()]
    started_at = datetime.now(timezone.utc).isoformat()
    started = time.monotonic()
    launch_error = None
    try:
        process = subprocess.run(canonical_command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False)
        stdout, stderr, returncode = process.stdout, process.stderr, process.returncode
    except OSError as error:
        stdout, stderr, returncode = b"", (str(error) + "\n").encode("utf-8"), 126
        launch_error = str(error)
    elapsed_ms = (time.monotonic() - started) * 1000
    finished_at = datetime.now(timezone.utc).isoformat()
    stdout_text, stdout_base64 = decode_output(stdout)
    stderr_text, stderr_base64 = decode_output(stderr)
    tool_after = identity(resolved_executable)
    tool["sha256_after"] = tool_after["sha256"]
    tool["changed_during_command"] = tool["sha256"] != tool_after["sha256"]
    tool["version"] = plan.get("tool", {}).get("version")
    for item in inputs:
        after = identity(Path(item["path"]))
        item["sha256_after"] = after["sha256"]
        item["changed_during_command"] = item["sha256"] != after["sha256"]
    record = {
        "transcript_schema_version": "1", "run_id": arguments.run_id,
        "task_id": None if assignment is None else assignment["task_id"],
        "started_at_utc": started_at, "finished_at_utc": finished_at, "cwd": str(Path.cwd().resolve()),
        "argv": canonical_command, "tool": tool, "inputs": inputs,
        "stdout": stdout_text, "stderr": stderr_text,
        "stdout_bytes": len(stdout), "stderr_bytes": len(stderr),
        "stdout_sha256": hashlib.sha256(stdout).hexdigest(), "stderr_sha256": hashlib.sha256(stderr).hexdigest(),
        "stdout_raw_base64": stdout_base64, "stderr_raw_base64": stderr_base64,
        "returncode": returncode, "elapsed_milliseconds": elapsed_ms,
        "model_metadata": plan.get("model_metadata", {"observed_resolved_identifier": None, "observed_provider": None}),
        "launch_error": launch_error,
    }
    transcript = artifact_root / "runs" / arguments.run_id / "commands.jsonl"
    try:
        append_record(transcript, record)
    except OSError as error:
        # An unlogged result cannot count as evaluation evidence.
        sys.stdout.buffer.write(stdout)
        sys.stderr.buffer.write(stderr)
        sys.stderr.write(f"Evaluation transcript could not be written: {error}\n")
        return 126
    sys.stdout.buffer.write(stdout)
    sys.stdout.buffer.flush()
    sys.stderr.buffer.write(stderr)
    sys.stderr.buffer.flush()
    return returncode if returncode >= 0 else 128 - returncode


if __name__ == "__main__":
    raise SystemExit(main())
