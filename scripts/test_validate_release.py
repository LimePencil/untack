import json
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

from validate_release import Validator


class ReleaseValidatorTests(unittest.TestCase):
    def test_probe_uses_cargo_libraries_with_a_copied_binary(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            profile = root / "cargo-target/debug"
            dependencies = profile / "deps"
            dependencies.mkdir(parents=True)
            executable = profile / "untack"
            executable.write_bytes(b"Cargo executable")
            copied = root / "copied/debug/untack"
            copied.parent.mkdir(parents=True)
            shutil.copyfile(executable, copied)

            libraries = {
                "untack_core": profile / "libuntack_core.rlib",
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

            validator = Validator(copied, root / "validation", timeout=90)
            validator.probe.touch()
            with patch.object(validator, "run", side_effect=[
                ({"exit_code": 0}, build_output, b""),
                ({"exit_code": 0}, b"", b""),
            ]) as run:
                validator.compile_probe()

            command, label = run.call_args.args
            self.assertEqual(label, "compile_library_probe")
            search_paths = [path for flag, path in zip(command, command[1:]) if flag == "-L"]
            self.assertCountEqual(search_paths, [f"dependency={profile}", f"dependency={dependencies}"])
