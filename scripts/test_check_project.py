import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from check_project import private_checks


class PrivateChecksTests(unittest.TestCase):
    def test_all_validators_receive_cargo_reported_executable(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "custom\u2028target" / "target-triple" / "release" / "untack.exe"
            messages = (
                {"reason": "compiler-artifact", "target": {"name": "untack_core", "kind": ["lib"]},
                 "executable": None},
                {"reason": "compiler-artifact", "target": {"name": "untack", "kind": ["bin"]},
                 "executable": str(binary)},
                {"reason": "build-finished", "success": True},
            )
            cargo_output = "tool output before Cargo messages\n" + "\n".join(
                json.dumps(message, ensure_ascii=False) for message in messages
            ) + "\n"

            def run_command(command, **options):
                stdout = cargo_output if command[:2] == ["cargo", "build"] else None
                return subprocess.CompletedProcess(command, 0, stdout=stdout)

            with patch("check_project.subprocess.run", side_effect=run_command) as run:
                private_checks("cargo", Path(sys.executable), root / "reports")

        validator_binaries = []
        for call in run.call_args_list:
            command = call.args[0]
            if "--binary" in command:
                validator_binaries.append((command[1], command[command.index("--binary") + 1]))
        self.assertEqual(validator_binaries, [
            ("scripts/validate_release.py", str(binary)),
            ("scripts/validate_release.py", str(binary)),
            ("scripts/validate_legacy.py", str(binary)),
            ("scripts/measure_table_holdout.py", str(binary)),
        ])


if __name__ == "__main__":
    unittest.main()
