#!/usr/bin/env python3
"""Regression tests for evaluation plans and recorded commands."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class CommandTranscriptTests(unittest.TestCase):
    def test_long_continuation_is_forwarded_and_only_the_workbook_is_hashed(self):
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary)
            book = output / "data.csv"
            book.write_bytes(b"city,amount\nSeoul,20\n")
            token = "a1" * 180
            result = subprocess.run([
                sys.executable, str(ROOT / "scripts/eval_command.py"),
                "--artifact-root", str(output), "--run-id", "page-2", "--",
                sys.executable, "-c", "import sys\nprint(sys.argv[-1])",
                "sheets", str(book), "--continuation", token,
            ], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout, token + "\n")
            record = json.loads((output / "runs/page-2/commands.jsonl").read_bytes())
            self.assertEqual(record["argv"][-1], token)
            self.assertEqual(len(record["inputs"]), 1)
            self.assertEqual(record["inputs"][0]["sha256"], hashlib.sha256(book.read_bytes()).hexdigest())


class FrozenRunPlanTests(unittest.TestCase):
    def test_current_feature_plan_and_run_directories_are_not_overwritten(self):
        for existing in ["plan", "runs"]:
            with self.subTest(existing=existing), tempfile.TemporaryDirectory() as temporary:
                output = Path(temporary)
                if existing == "plan":
                    (output / "run_plan.json").write_text("FROZEN")
                else:
                    (output / "runs").mkdir()
                result = subprocess.run([
                    sys.executable, str(ROOT / "scripts/prepare_current_evaluation.py"),
                    "--binary", str(output / "missing-binary"), "--output", str(output)
                ], capture_output=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b"immutable", result.stderr)
                if existing == "plan":
                    self.assertEqual((output / "run_plan.json").read_text(), "FROZEN")
                else:
                    self.assertFalse((output / "run_plan.json").exists())

    def test_assignment_or_status_prevents_plan_overwrite(self):
        for condition in ["agent_id", "run_status", "plan_status"]:
            with self.subTest(condition=condition), tempfile.TemporaryDirectory(prefix="untack-eval-plan-") as temporary:
                output = Path(temporary)
                # A tiny independently authored plan exercises the guard before
                # fixture discovery; private genuine inputs are unnecessary.
                plan = {"status": "not_run", "runs": [{"run_id": "S01-r1", "agent_id": None, "status": "not_run"}]}
                if condition == "agent_id":
                    plan["runs"][0]["agent_id"] = "already-assigned-agent"
                elif condition == "run_status":
                    plan["runs"][0]["status"] = "running"
                else:
                    plan["status"] = "running"
                path = output / "run_plan.json"
                original = (json.dumps(plan, indent=2) + "\n").encode("utf-8")
                path.write_bytes(original)
                questions = output / "questions.json"
                questions.write_bytes(b"FROZEN BLIND QUESTIONS\n")
                result = subprocess.run([sys.executable, str(ROOT / "scripts/prepare_evaluation.py"), "--output", str(output)], capture_output=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b"assigned or started", result.stderr)
                self.assertEqual(path.read_bytes(), original)
                self.assertEqual(questions.read_bytes(), b"FROZEN BLIND QUESTIONS\n")


if __name__ == "__main__":
    unittest.main()
