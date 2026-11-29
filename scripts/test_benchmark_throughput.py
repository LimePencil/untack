#!/usr/bin/env python3
"""Verify benchmark units and aggregation against hand-calculated examples."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import benchmark_throughput
from benchmark_throughput import summarize, percentile


def record(size, elapsed, complete=True):
    return {"compressed_bytes": size, "expanded_bytes": size * 10,
            "measurements": {"current": {"complete": complete, "median_seconds": elapsed}}}


class ThroughputStatisticsTests(unittest.TestCase):
    def test_weighting_uses_total_seconds_over_decimal_megabytes(self):
        summary = summarize([record(1_000_000, 1), record(9_000_000, 3)], "current")
        self.assertEqual(summary["weighted_seconds_per_compressed_mb"], .4)
        self.assertEqual(summary["weighted_seconds_per_expanded_mb"], .04)
        self.assertAlmostEqual(summary["median_file_seconds_per_compressed_mb"], 2 / 3)
        self.assertEqual(summary["median_file_seconds"], 2)

    def test_failures_are_explicit_and_not_treated_as_fast_successes(self):
        summary = summarize([record(1_000_000, 1), record(99_000_000, None, False)], "current")
        self.assertEqual(summary["successful_files"], 1)
        self.assertEqual(summary["failed_files"], 1)
        self.assertEqual(summary["weighted_seconds_per_compressed_mb"], 1)
        self.assertEqual(summarize([], "current"), {"successful_files": 0, "failed_files": 0})
        self.assertEqual(summarize([record(1, None, False)], "current"),
                         {"successful_files": 0, "failed_files": 1})

    def test_percentiles_interpolate_and_handle_one_file(self):
        self.assertEqual(percentile([10, 0], .9), 9)
        self.assertEqual(percentile([3], .1), 3)


class ThroughputBenchmarkTests(unittest.TestCase):
    def test_manifest_hash_mismatch_stops_before_measuring(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            files = root / "files"
            files.mkdir()
            binary = root / "untack"
            binary.touch()
            identity = "0" * 64
            (files / f"{identity}.cell").write_bytes(b"different input")
            (root / "manifest.jsonl").write_text(json.dumps({"sha256": identity}) + "\n")
            output = root / "report"
            argv = [
                "benchmark_throughput.py", "--binary", str(binary), "--corpus", str(root),
                "--output", str(output),
            ]
            with (
                patch("sys.argv", argv),
                patch.object(benchmark_throughput, "ROOT", root),
                patch.object(benchmark_throughput.subprocess, "run") as run,
                self.assertRaisesRegex(SystemExit, "does not match the manifest SHA256"),
            ):
                benchmark_throughput.main()
            run.assert_not_called()
            self.assertFalse((output / "results.json").exists())


if __name__ == "__main__":
    unittest.main()
