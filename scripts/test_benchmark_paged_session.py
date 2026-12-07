"""Test the continuation and comparison rules of the paged benchmark."""

import json
from pathlib import Path
import sys
import tempfile
import unittest

from benchmark_paged_session import benchmark, digest, measure_session, read_request
from benchmark_process import TIME_BINARY


FAKE_CLI = """
import hashlib
import json
from pathlib import Path
import sys

source = hashlib.sha256(Path(sys.argv[2]).read_bytes()).hexdigest()
previous = None
for line in sys.stdin:
    request = json.loads(line)
    find = request["operation"] == "find"
    options = request["options"] if find else request
    cursor = options.get("continuation")
    assert cursor == previous
    page = dict(file_hash=source, extraction_status="complete_for_supported_scope",
                response_status="complete" if cursor else "truncated",
                continuation=None if cursor else "next")
    items = ["last" if cursor else "first", TAG]
    if find:
        page.update(items=items, start_index=2 if cursor else 0, total_items=4)
    else:
        page["records"] = items
    print(json.dumps(page), flush=True)
    previous = "next"
sys.exit(CODE)
"""


class RequestTests(unittest.TestCase):
    def test_requires_first_page_of_supported_operation(self):
        for raw in (b"[]", b'{"operation":[]}', b'{"operation":"inspect"}',
                    b'{"operation":"chunks","continuation":"old"}',
                    b'{"operation":"find","options":{"continuation":null}}'):
            with self.subTest(raw=raw), self.assertRaises(ValueError):
                read_request(raw)


@unittest.skipUnless(TIME_BINARY.is_file() and sys.platform.startswith("linux"),
                     "requires GNU time on Linux")
class PairedTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.directory = Path(scratch.name)
        self.workbook = self.directory / "workbook.xlsx"
        self.workbook.write_bytes(b"workbook hash fixture")
        self.request_path = self.directory / "request.json"

    def make_cli(self, name, tag="same", code=2):
        program = self.directory / name
        program.write_text(f"#!{sys.executable}\nTAG = {tag!r}\nCODE = {code}\n" + FAKE_CLI)
        program.chmod(0o700)
        return program

    def test_follows_both_protocol_shapes_and_compares_every_pair(self):
        binaries = (("baseline", self.make_cli("base")), ("candidate", self.make_cli("next")))
        for request in ({"operation": "chunks", "page_size": 2},
                        {"operation": "find", "query": "test", "options": {"page_size": 2}}):
            with self.subTest(request=request):
                self.request_path.write_text(json.dumps(request))
                report = benchmark(binaries, self.workbook, self.request_path, 2, 3)
                self.assertEqual(report["operation"], request["operation"])
                self.assertEqual(report["input_sha256"], digest(self.workbook))
                self.assertEqual(len(report["samples"]), 2)
                for pair in report["samples"]:
                    self.assertEqual(pair["baseline"]["wire_sha256"], pair["candidate"]["wire_sha256"])
                    self.assertEqual(pair["baseline"]["pages"], 2)
                    self.assertEqual(pair["baseline"]["items"], 4)

    def test_changed_bytes_fail_even_when_page_counts_match(self):
        binaries = (("baseline", self.make_cli("base")),
                    ("candidate", self.make_cli("next", tag="different")))
        self.request_path.write_text('{"operation":"chunks","page_size":2}')
        with self.assertRaisesRegex(ValueError, "candidate changed response bytes"):
            benchmark(binaries, self.workbook, self.request_path, 1, 3)

    def test_rejects_short_runs_and_unexpected_exit(self):
        request = {"operation": "chunks", "page_size": 2}
        source = digest(self.workbook)
        with self.assertRaisesRegex(ValueError, "additional pages"):
            measure_session(self.make_cli("limited"), self.workbook, source, request, 1)
        with self.assertRaisesRegex(ValueError, "session exit 1"):
            measure_session(self.make_cli("failed", code=1), self.workbook, source, request, 3)

    def test_ends_unresponsive_session(self):
        program = self.directory / "hung"
        program.write_text(f"#!{sys.executable}\nimport time\ntime.sleep(3)\n")
        program.chmod(0o700)
        request = {"operation": "chunks", "page_size": 2}
        with self.assertRaisesRegex(ValueError, "session exceeded"):
            measure_session(program, self.workbook, digest(self.workbook), request, 3, timeout=0.2)

    def test_ends_session_with_helper_holding_stdout_after_exit(self):
        program = self.directory / "pipe-holder"
        program.write_text(f"#!{sys.executable}\n" + """
import hashlib
import json
import subprocess
import sys

source = hashlib.sha256(open(sys.argv[2], "rb").read()).hexdigest()
sys.stdin.readline()
subprocess.Popen([sys.executable, "-c", "import time; time.sleep(3)"])
print(json.dumps(dict(file_hash=source, extraction_status="complete_for_supported_scope",
                      response_status="complete", continuation=None, records=[])), flush=True)
""")
        program.chmod(0o700)
        request = {"operation": "chunks", "page_size": 2}
        with self.assertRaisesRegex(ValueError, "session exceeded"):
            measure_session(program, self.workbook, digest(self.workbook), request, 3, timeout=0.5)


if __name__ == "__main__":
    unittest.main()
