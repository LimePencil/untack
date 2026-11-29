from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import benchmark_session


class SessionBenchmarkTests(unittest.TestCase):
    def test_changed_session_response_stops_before_writing_a_report(self):
        def measured(command, payload=None):
            sample = {"seconds": 1.0, "peak_rss_kib": 1, "exit_code": 0}
            return sample, b"changed\n" if command[1] == "session" else b"original\n"

        inventory = subprocess.CompletedProcess(
            [], 0, stdout=b'{"sheets":[{"id":"sheet:1"}]}', stderr=b"",
        )
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary, workbook, output = (root / name for name in ("untack", "book.cell", "report.json"))
            binary.touch()
            workbook.touch()
            argv = [
                "benchmark_session.py", "--binary", str(binary), "--input", str(workbook),
                "--output", str(output), "--repetitions", "1",
            ]
            with (
                patch("sys.argv", argv),
                patch.object(benchmark_session.subprocess, "run", return_value=inventory),
                patch.object(benchmark_session, "measured", side_effect=measured),
                self.assertRaisesRegex(SystemExit, "session changed query response bytes"),
            ):
                benchmark_session.main()
            self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
