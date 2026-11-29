#!/usr/bin/env python3
"""Focused regression for preserving plans after assignment, before a transcript exists."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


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
