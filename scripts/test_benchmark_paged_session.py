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
    operation = request["operation"]
    assert ("--charts" in sys.argv) == (operation == "charts")
    options = request if operation in ("chunks", "sheets") else request["options"]
    cursor = options.get("continuation")
    assert cursor == previous
    page = dict(file_hash=source, extraction_status="complete_for_supported_scope",
                response_status="complete" if cursor else "truncated",
                continuation=None if cursor else "next")
    items = ["last" if cursor else "first", TAG]
    if operation == "chunks":
        page["records"] = items
    else:
        page["sheets" if operation == "sheets" else "items"] = items
        page.update(start_index=2 if cursor else 0, total_items=4)
    print(json.dumps(page), flush=True)
    previous = "next"
sys.exit(CODE)
"""


class RequestTests(unittest.TestCase):
    def test_requires_first_page_of_supported_operation(self):
        for raw in (b"[]", b'{"operation":[]}', b'{"operation":"export"}',
                    b'{"operation":"chunks","continuation":"old"}',
                    b'{"operation":"sheets","continuation":"old"}',
                    b'{"operation":"read","options":[]}',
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

    def make_cli(self, name, tag="same", code=2, program_text=FAKE_CLI):
        program = self.directory / name
        program.write_text(f"#!{sys.executable}\nTAG = {tag!r}\nCODE = {code}\n" + program_text)
        program.chmod(0o700)
        return program

    def test_follows_both_protocol_shapes_and_compares_every_pair(self):
        binaries = (("baseline", self.make_cli("base")), ("candidate", self.make_cli("next")))
        requests = [{"operation": name, "page_size": 2} for name in ("chunks", "sheets")]
        requests.extend(
            {"operation": name, "options": {"page_size": 2}}
            for name in ("charts", "find", "formula-caches", "inspect", "links", "read")
        )
        for request in requests:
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

    def test_rejects_unstable_totals_and_incomplete_terminal_pages(self):
        source = digest(self.workbook)
        request = {"operation": "read", "options": {"page_size": 2}}
        changed_total = FAKE_CLI.replace("total_items=4", "total_items=5 if cursor else 4")
        program = self.make_cli("changing-total", program_text=changed_total)
        with self.assertRaisesRegex(ValueError, "read returned an inconsistent total"):
            measure_session(program, self.workbook, source, request, 3)

        partial = FAKE_CLI.replace('"complete" if cursor else "truncated"', '"truncated"')
        program = self.make_cli("no-terminal-page", program_text=partial)
        with self.assertRaisesRegex(ValueError, "read ended without a complete response"):
            measure_session(program, self.workbook, source, request, 3)

        past_end = FAKE_CLI.replace("total_items=4", "total_items=2").replace(
            '["last" if cursor else "first", TAG]', '[] if cursor else ["first", TAG]'
        )
        program = self.make_cli("cursor-after-end", program_text=past_end)
        with self.assertRaisesRegex(ValueError, "invalid or nonadvancing continuation"):
            measure_session(program, self.workbook, source, request, 3)

    def test_terminal_query_can_retain_incomplete_fields_at_requested_offsets(self):
        source = digest(self.workbook)
        request = {"operation": "read", "options": {"page_size": 2}}
        for kind in ("text_windows", "array_windows", "object_windows"):
            with self.subTest(kind=kind):
                page = f"""    if cursor:
        page["response_status"] = "truncated"
        items[0] = {{{kind!r}: [{{"complete": False, "next_offset": 2}}]}}
    print(json.dumps(page), flush=True)"""
                fixture = FAKE_CLI.replace("    print(json.dumps(page), flush=True)", page)
                program = self.make_cli(kind, program_text=fixture)
                report = measure_session(program, self.workbook, source, request, 3)
                self.assertEqual(report["pages"], 2)
                self.assertEqual(report["items"], 4)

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
