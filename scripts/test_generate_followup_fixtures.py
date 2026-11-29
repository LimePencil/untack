import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


class LegacyFixtureCheckTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        self.fixtures = root / "fixtures"
        self.script = root / "scripts" / "generate_followup_fixtures.py"
        self.script.parent.mkdir()
        shutil.copyfile(Path(__file__).with_name(self.script.name), self.script)

    def run_generator(self, *arguments):
        return subprocess.run(
            [sys.executable, "-O", self.script, *arguments],
            capture_output=True,
            text=True,
            check=False,
        )

    def test_check_does_not_create_missing_fixture_directory(self):
        result = self.run_generator("--check")

        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertFalse(self.fixtures.exists())

    def test_check_rejects_altered_fixture_even_with_python_optimization(self):
        self.run_generator().check_returncode()
        fixture = self.fixtures / "legacy" / "cell8.cell"
        fixture.write_bytes(b"changed fixture")

        result = self.run_generator("--check")

        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn(fixture.name, result.stderr)
        self.assertEqual(fixture.read_bytes(), b"changed fixture")
