import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from zipfile import ZipFile

from check_fixtures import ROOT, check_package


class FixtureChecksTests(unittest.TestCase):
    def test_worksheet_expectations_follow_workbook_relationships(self):
        manifest = json.loads((ROOT / "fixtures/synthetic/manifest.json").read_text())
        fixture = next(record for record in manifest["fixtures"] if record["id"] == "agent-report")
        expectations = json.loads((ROOT / fixture["expectations"]).read_text())
        original = ROOT / fixture["path"]
        check_package(original, expectations, fixture)

        with tempfile.TemporaryDirectory() as directory:
            swapped = Path(directory) / "swapped.cell"
            with ZipFile(original) as source, ZipFile(swapped, "w") as destination:
                for entry in source.infolist():
                    payload = source.read(entry)
                    if entry.filename == "xl/_rels/workbook.xml.rels":
                        second = b'Target="worksheets/sheet2.xml"'
                        third = b'Target="worksheets/sheet3.xml"'
                        placeholder = b'Target="worksheets/sheet0.xml"'
                        payload = payload.replace(second, placeholder)
                        payload = payload.replace(third, second)
                        payload = payload.replace(placeholder, third)
                    destination.writestr(entry, payload)
            changed = {**fixture, "sha256": hashlib.sha256(swapped.read_bytes()).hexdigest()}
            with self.assertRaisesRegex(AssertionError, "worksheet part"):
                check_package(swapped, expectations, changed)


if __name__ == "__main__":
    unittest.main()
