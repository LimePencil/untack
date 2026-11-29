import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from validate_release import Validator, sha256


class ReleaseInstallTests(unittest.TestCase):
    def test_install_accepts_the_current_cli_package_version(self):
        def run(command, label, timeout=None):
            match command[1]:
                case "metadata":
                    output = {"packages": [
                        {"name": "untack-core", "version": "0.1.0"},
                        {"name": "untack-cli", "version": "0.1.1"},
                    ]}
                case "install":
                    root = Path(command[command.index("--root") + 1])
                    binary = root / "bin" / "untack"
                    binary.parent.mkdir(parents=True)
                    binary.write_bytes(b"installed executable")
                    output = None
                case "--version":
                    return {"exit_code": 0}, b"untack 0.1.1\n", b""
                case "read":
                    output = {"items": [{
                        "kind": "cell",
                        "data": {"formula": None, "stored": {"value": {"type": "number", "value": 3000}}},
                        "source": {"file_hash": sha256(validator.fixture_path("agent-report"))},
                    }]}
                case _:
                    self.fail(f"Unexpected command: {command}")
            return {"exit_code": 0}, json.dumps(output).encode(), b""

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "untack"
            binary.touch()
            validator = Validator(binary, root / "report", timeout=10)
            with patch.object(validator, "run", side_effect=run):
                self.assertEqual(validator.install()["status"], "passed")


if __name__ == "__main__":
    unittest.main()
