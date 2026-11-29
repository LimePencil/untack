import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import benchmark_memory


class MemoryBenchmarkTests(unittest.TestCase):
    def test_mixed_workbook_inventories_cannot_publish_a_report(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "untack"
            binary.touch()
            workbook = root / "input.cell"
            workbook.write_bytes(b"first workbook")
            source_hash = hashlib.sha256(workbook.read_bytes()).hexdigest()
            output = root / "report.json"
            argv = [
                "benchmark_memory.py", "--binary", str(binary), "--input", str(workbook),
                "--output", str(output), "--repetitions", "2",
            ]
            sample = {"seconds": 0.1, "peak_rss_kib": 16, "exit_code": 0}
            measurements = [
                (sample, json.dumps({"file_hash": identity, "sheets": []}).encode())
                for identity in (source_hash, "0" * 64)
            ]
            with (
                patch("sys.argv", argv),
                patch.object(benchmark_memory.platform, "system", return_value="Linux"),
                patch.object(benchmark_memory, "TIME_BINARY", binary),
                patch.object(benchmark_memory, "measured", side_effect=measurements),
                self.assertRaisesRegex(SystemExit, "does not match the input SHA-256"),
            ):
                benchmark_memory.main()
            self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
