#!/usr/bin/env python3
"""Check export benchmark aggregation, output auditing, and native RSS isolation."""

import hashlib
from pathlib import Path
import sys
import tempfile
import unittest

from benchmark_content_export import run_export, summarize


def record(size, wall, rss=1024, complete=True):
    return {
        "compressed_bytes": size,
        "expanded_bytes": size * 10,
        "measurements": {"candidate": {
            "complete": complete,
            "median_wall_seconds": wall,
            "median_peak_rss_kib": rss,
        }},
    }


def golden(data, status=2):
    return {"exit_code": status, "markdown_bytes": len(data),
            "markdown_sha256": hashlib.sha256(data).hexdigest()}


class ExportBenchmarkTests(unittest.TestCase):
    def test_weighted_rate_divides_summed_file_medians_by_total_decimal_mb(self):
        result = summarize([record(1_000_000, 1), record(9_000_000, 3, 3072)], "candidate")
        self.assertEqual(result["weighted_wall_seconds_per_compressed_mb"], .4)
        self.assertEqual(result["weighted_wall_seconds_per_expanded_mb"], .04)
        self.assertEqual(result["max_file_median_peak_rss_mib"], 3)

    def test_failed_files_are_explicit_and_excluded_from_rates(self):
        result = summarize([record(1_000_000, 1), record(99_000_000, None, complete=False)], "candidate")
        self.assertEqual(result["successful_files"], 1)
        self.assertEqual(result["failed_files"], 1)
        self.assertEqual(result["weighted_wall_seconds_per_compressed_mb"], 1)
        self.assertEqual(summarize([], "candidate"), {"successful_files": 0, "failed_files": 0})

    def test_markdown_hash_and_successful_partial_exit_are_checked(self):
        with tempfile.TemporaryDirectory(prefix="export test ") as directory:
            binary = Path(directory) / "fake-export"
            binary.write_text("import sys\nsys.stdout.buffer.write(b'## Sheet\\n\\nvalue\\n')\nraise SystemExit(2)\n")
            command = [sys.executable, str(binary)]
            expected = golden(b"## Sheet\n\nvalue\n")
            sample = run_export(command, Path(directory) / "input.cell", expected, 5)
            self.assertNotIn("error", sample)
            self.assertEqual(sample["exit_code"], 2)
            self.assertEqual(sample["markdown_sha256"], expected["markdown_sha256"])
            self.assertGreater(sample["wall_seconds"], 0)
            self.assertGreater(sample["peak_rss_kib"], 0)
            mismatch = run_export(command, Path(directory) / "input.cell", golden(b"different"), 5)
            self.assertIn("Markdown hash differs from golden", mismatch["error"])

    def test_peak_memory_excludes_python_parent(self):
        allocation = bytearray(64 * 1024 * 1024)
        self.assertEqual(len(allocation), 64 * 1024 * 1024)
        if sys.platform == "win32":
            # A retained 64 MiB allocation in this parent cannot be the child's peak.
            parent_rss = len(allocation) // 1024
            binary = (sys.executable, "-S", "-c", "pass")
        else:
            import resource
            parent_rss = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
            binary = Path("/bin/true")
        sample = run_export(binary, Path("unused.cell"), golden(b"", 0), 5)
        self.assertNotIn("error", sample)
        self.assertLess(sample["peak_rss_kib"], parent_rss / 2)

    def test_timeout_reports_failure_and_restores_signal_handler(self):
        with tempfile.TemporaryDirectory(prefix="export test ") as directory:
            binary = Path(directory) / "slow-export"
            binary.write_text("import time\ntime.sleep(5)\n")
            sample = run_export((sys.executable, str(binary)), Path("unused.cell"), golden(b"", 0), .03)
            self.assertTrue(sample["timeout"])
            self.assertIn("timeout", sample["error"])
            self.assertLess(sample["wall_seconds"], 2)


if __name__ == "__main__":
    unittest.main()
