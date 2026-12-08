import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

from validate_release import Validator


class ReleaseValidatorTests(unittest.TestCase):
    def test_probe_uses_cargo_libraries_with_a_copied_binary(self):
        cases = [
            (None, "debug", "debug"),
            (None, "release", "release"),
            (None, "copied-dev", "debug"),
            ("release", "extracted-archive", "release"),
            ("dev", "release", "debug"),
        ]
        for profile, binary_directory, cargo_directory in cases:
            with self.subTest(profile=profile, binary_directory=binary_directory):
                self.check_copied_binary(profile, binary_directory, cargo_directory)

    def check_copied_binary(self, profile, binary_directory, cargo_directory):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            build = root / "cargo-target" / cargo_directory
            dependencies = build / "deps"
            dependencies.mkdir(parents=True)
            executable = build / "untack"
            executable.write_bytes(b"Cargo executable")
            copied = root / "copied" / binary_directory / "untack"
            copied.parent.mkdir(parents=True)
            shutil.copyfile(executable, copied)

            libraries = {
                "untack_core": build / "libuntack_core.rlib",
                "serde_json": dependencies / "libserde_json-hash.rlib",
            }
            artifacts = []
            for name, path in libraries.items():
                path.touch()
                artifacts.append({"reason": "compiler-artifact", "target": {"name": name},
                                  "filenames": [str(path)]})
            artifacts.append({"reason": "compiler-artifact", "target": {"name": "untack"},
                              "executable": str(executable)})
            build_output = "\n".join(map(json.dumps, artifacts)).encode()

            validator = Validator(copied, root / "validation", timeout=90, profile=profile)
            validator.probe.touch()
            with patch.object(validator, "run", side_effect=[
                ({"exit_code": 0}, build_output, b""),
                ({"exit_code": 0}, b"", b""),
            ]) as run:
                validator.compile_probe()

            self.assertEqual("--release" in run.call_args_list[0].args[0], cargo_directory == "release")
            report_profile = cargo_directory if profile is not None else binary_directory
            self.assertEqual(validator.report()["binary_profile"], report_profile)
            command, label = run.call_args.args
            self.assertEqual(label, "compile_library_probe")
            search_paths = [path for flag, path in zip(command, command[1:]) if flag == "-L"]
            self.assertCountEqual(search_paths, [f"dependency={build}", f"dependency={dependencies}"])
