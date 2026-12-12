"""Measure a CLI child through a native GNU time launcher."""

from pathlib import Path
import shutil
import subprocess
import tempfile
import time


TIME_BINARY = Path("/usr/bin/time")
if not TIME_BINARY.is_file():
    TIME_BINARY = Path(shutil.which("time") or TIME_BINARY)


def check_exit(result, operation):
    if result.returncode not in (0, 2):
        error = result.stderr.decode(errors="replace").strip()
        raise SystemExit(f"{operation} failed with status {result.returncode}. {error}".rstrip())


def measured(command, payload=None, *, timeout=180):
    with tempfile.TemporaryDirectory() as directory:
        report = Path(directory) / "time.txt"
        start = time.monotonic()
        # The native launcher keeps Python's RSS out of the child's measurement.
        result = subprocess.run(
            [str(TIME_BINARY), "-q", "-f", "%M", "-o", str(report), *command],
            input=payload, capture_output=True, timeout=timeout,
        )
        elapsed = time.monotonic() - start
        check_exit(result, command[1])
        try:
            rss = report.read_text(encoding="ascii").strip()
            if not rss.isdecimal():
                raise ValueError("RSS must be a nonnegative decimal integer")
            peak_rss_kib = int(rss)
        except (OSError, ValueError) as error:
            raise SystemExit("missing or invalid GNU time peak RSS") from error
        return {
            "seconds": elapsed,
            "peak_rss_kib": peak_rss_kib,
            "exit_code": result.returncode,
        }, result.stdout
