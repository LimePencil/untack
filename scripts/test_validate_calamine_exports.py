#!/usr/bin/env python3
"""Check the content audit's reference and executable identity verdicts."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


AUDIT = Path(__file__).with_name("validate_calamine_exports.py").resolve()
MARKDOWN = b"## Sheet\n\nvalue\n"


class CalamineAuditTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix="audit test ")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.input = self.root / "input.cell"
        self.input.write_bytes(b"authored audit input")
        self.binary = self.root / ("exporter.cmd" if sys.platform == "win32" else "exporter")
        self.output = self.root / "output"

    def exporter(self, extra=""):
        script = self.binary
        if sys.platform == "win32":
            # The audit fingerprints the launcher, so the mutation test must change it too.
            script = self.binary.with_suffix(".py")
            self.binary.write_text(f'@"{sys.executable}" "%~dp0exporter.py" %*\n')
        script.write_text(
            f"#!{sys.executable}\n"
            "from pathlib import Path\n"
            "import sys\n"
            f"{extra}\n"
            f"sys.stdout.buffer.write({MARKDOWN!r})\n"
            "raise SystemExit(2)\n"
        )
        self.binary.chmod(0o755)

    def audit(self, *arguments):
        return subprocess.run(
            [sys.executable, "-O", AUDIT, "--binary", self.binary,
             "--input", self.input, "--output", self.output, *arguments],
            capture_output=True, text=True, timeout=10,
        )

    def save_reference(self, directory, markdown=MARKDOWN):
        identity = hashlib.sha256(self.input.read_bytes()).hexdigest()
        document = directory / "documents" / f"{identity}.md"
        document.parent.mkdir(parents=True)
        document.write_bytes(markdown)
        prior = {
            "input_sha256": identity,
            "document": str(document.relative_to(directory)),
            "markdown_sha256": hashlib.sha256(markdown).hexdigest(),
            "markdown_bytes": len(markdown),
            "exit_code": 2,
        }
        manifest = directory / "manifest.json"
        manifest.write_text(json.dumps({"records": [prior]}))
        return manifest, prior

    def test_identical_markdown_with_a_different_success_status_fails(self):
        self.exporter()
        reference = self.root / "reference"
        manifest, prior = self.save_reference(reference)
        matched = self.audit("--reference", reference)
        self.assertEqual(matched.returncode, 0, matched.stderr)

        prior["exit_code"] = 0
        manifest.write_text(json.dumps({"records": [prior]}))
        changed = self.audit("--reference", reference)
        result = json.loads((self.output / "manifest.json").read_text())
        self.assertEqual(result["summary"]["identical_exports"], 1)
        self.assertEqual(result["summary"]["identical_exit_codes"], 0)
        self.assertEqual(changed.returncode, 1, changed.stdout)

    def test_changed_executable_cannot_publish_an_audit(self):
        self.exporter(f"path = Path({str(self.binary)!r})\npath.write_bytes(path.read_bytes() + b'\\n')")
        result = self.audit()
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("binary changed during audit", result.stderr)
        self.assertFalse((self.output / "manifest.json").exists())

    def test_changed_input_cannot_publish_an_audit(self):
        self.exporter("Path(sys.argv[-1]).write_bytes(b'changed authored input')")
        result = self.audit()
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("input changed during audit", result.stderr)
        self.assertFalse((self.output / "manifest.json").exists())
        self.assertEqual(list((self.output / "documents").glob("*.md")), [])

    def test_reference_documents_must_match_the_manifest(self):
        self.exporter()
        reference = self.root / "reference"
        _, prior = self.save_reference(reference, b"original Markdown")
        (reference / prior["document"]).write_bytes(MARKDOWN)

        result = self.audit("--reference", reference)

        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("reference Markdown differs from its manifest", result.stderr)
        self.assertFalse((self.output / "manifest.json").exists())

    def test_audit_cannot_overwrite_its_reference(self):
        self.exporter()
        original = b"original Markdown"
        manifest, prior = self.save_reference(self.output, original)
        manifest_bytes = manifest.read_bytes()
        reference_alias = self.root / "alias"
        reference_alias.symlink_to(self.output, target_is_directory=True)

        result = self.audit("--reference", reference_alias)

        self.assertEqual((self.output / prior["document"]).read_bytes(), original)
        self.assertEqual(manifest.read_bytes(), manifest_bytes)
        self.assertEqual(result.returncode, 2, result.stdout)
        self.assertIn("reference and output must be different directories", result.stderr)

    def test_audit_cannot_replace_a_reference_through_a_shared_document_path(self):
        self.exporter()
        reference = self.root / "reference"
        original = b"original Markdown"
        _, prior = self.save_reference(reference, original)
        self.output.mkdir()
        (self.output / "documents").symlink_to(reference / "documents", target_is_directory=True)

        result = self.audit("--reference", reference)

        self.assertEqual((reference / prior["document"]).read_bytes(), original)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("output Markdown refers to its reference", result.stderr)


if __name__ == "__main__":
    unittest.main()
