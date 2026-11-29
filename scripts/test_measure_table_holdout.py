import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import measure_table_holdout


class TableHoldoutTests(unittest.TestCase):
    def test_empty_candidate_response_must_identify_the_labeled_workbook(self):
        source = measure_table_holdout.ROOT / "fixtures/synthetic/agent-tables.cell"
        labels = {"method": "authored control", "workbooks": [{
            "id": "authored", "path": str(source), "sheet": "표문맥",
            "sheet_part": "xl/worksheets/sheet1.xml", "headers": [], "regions": [],
            "sha256": hashlib.sha256(source.read_bytes()).hexdigest(),
        }]}
        response = subprocess.CompletedProcess(
            [], 0, stdout=json.dumps({"file_hash": "0" * 64, "candidates": []}).encode(), stderr=b"",
        )
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "untack"
            binary.touch()
            manifest = root / "labels.json"
            manifest.write_text(json.dumps(labels))
            output = root / "report"
            argv = [
                "measure_table_holdout.py", "--binary", str(binary), "--labels", str(manifest),
                "--output", str(output),
            ]
            with (
                patch("sys.argv", argv),
                patch.object(measure_table_holdout.subprocess, "run", return_value=response),
                self.assertRaisesRegex(SystemExit, "table response SHA256 differs"),
            ):
                measure_table_holdout.main()
            self.assertEqual(list(output.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
