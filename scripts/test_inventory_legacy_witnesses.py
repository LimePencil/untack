import contextlib
import io
import json
from pathlib import Path
import struct
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from inventory_legacy_witnesses import (
    CFB_MAGIC, Limits, NotScanned, ScanError, column_flags, digest, main,
    manifest_entries, scan_file, scan_stream, workbook_stream,
)


def record(kind, payload=b"", extended=False):
    if extended:
        return struct.pack("<HHH", kind, 0x8000 | (len(payload) & 0x7fff),
                           len(payload) >> 15) + payload
    return struct.pack("<HH", kind, len(payload)) + payload


def bof(subtype=0x10, version=0x1001, kind=0x809):
    return record(kind, struct.pack("<HH", version, subtype))


def substream(body=b"", **kwargs):
    return bof(**kwargs) + body + record(0xa)


def formula(row, column=0):
    return record(6, struct.pack("<IH", row, column) + bytes(18))


def repeat(first, last):
    return record(0xb002, struct.pack("<II", first, last))


def column(flags=0, tail=b""):
    # Includes null, empty, BMP and surrogate-pair strings; positions count units.
    strings = [None, b"", "A".encode("utf-16le"),
               "한".encode("utf-16le"), "😀".encode("utf-16le"), None]
    return bytes(24) + b"".join(struct.pack("<I", 0xffffffff if s is None else len(s) // 2)
                                 + (s or b"") for s in strings) + bytes([flags]) + tail




class WitnessInventoryTests(unittest.TestCase):
    def test_correct_table_ids_flags_and_offsets_are_independent_of_old_erratum(self):
        payload = column(2, b"opaque formula bytes")
        body = b"".join(record(kind, payload if kind == 0xb00b else b"")
                        for kind in [0xb001, 0xb003, 0xb004, 0xb005, 0xb00b, 0xb00c, 0xb00d])
        result = scan_stream(substream(body, subtype=5))
        for name in ("definition", "column", "finalizer"):
            self.assertEqual(result["counts"]["native_table_" + name], 1)
        self.assertEqual(result["counts"]["native_table_formula_flags"], 1)
        sample = result["samples"][0]
        self.assertEqual(sample["record_offset"], 8 + 4 * 4)
        self.assertEqual(sample["flag_payload_offset"], len(payload) - 1 - len(b"opaque formula bytes"))
        self.assertEqual(sample["tail_bytes"], len(b"opaque formula bytes"))
        self.assertEqual(column_flags(column())[1], 0)

    def test_table_scope_and_dialect_do_not_turn_lookalike_records_into_columns(self):
        result = scan_stream(substream(record(0xb00b, column(255))))
        self.assertEqual(result["counts"]["native_table_unexpected_scope"], 1)
        self.assertNotIn("native_table_formula_flags", result["counts"])
        result = scan_stream(substream(record(0xb00b, column(255)), subtype=5, version=0x600))
        self.assertNotIn("native_table_column", result["counts"])
        result = scan_stream(substream(record(0xb00a, bytes(4))))
        self.assertEqual(result["counts"]["native_table_reference"], 1)

    def test_table_string_lengths_cannot_hide_a_flag_in_truncated_payload(self):
        payload = column(1)
        for end in range(len(payload)):
            with self.subTest(end=end), self.assertRaises(ScanError):
                column_flags(payload[:end])
        bad = bytes(24) + struct.pack("<I", 0x80000000) + bytes(30)
        with self.assertRaisesRegex(ScanError, "truncated"):
            column_flags(bad)

    def test_repetition_matches_only_its_worksheet_and_never_expands_rows(self):
        first = substream(formula(3) + repeat(3, 1048575))
        second = substream(repeat(3, 1048575))
        result = scan_stream(first + second)
        self.assertEqual(result["counts"]["native_repetition_records"], 2)
        self.assertEqual(result["counts"]["repeat_source_physical_formula"], 1)
        sample = result["samples"][0]
        self.assertEqual(sample["example_formula_offset"], 8)
        self.assertTrue(sample["example_precedes_repeat"])
        self.assertEqual(sample["last_row_zero_based"], 1048575)
        self.assertEqual(result["counts"]["native_physical_formulas"], 1)

    def test_formula_after_repeat_is_a_review_candidate_not_an_effective_copy_claim(self):
        result = scan_stream(substream(repeat(8, 10) + formula(8) + repeat(8, 8)))
        self.assertEqual(result["counts"]["repeat_source_physical_formula"], 1)
        self.assertFalse(result["samples"][0]["example_precedes_repeat"])
        with self.assertRaisesRegex(ScanError, "repetition bounds"):
            scan_stream(substream(repeat(10, 8)))
        with self.assertRaisesRegex(ScanError, "FORMULA bounds"):
            scan_stream(substream(formula(1048576)))

    def test_nested_chart_cells_cannot_supply_a_worksheet_repeat_source(self):
        chart = substream(formula(7), subtype=0x20)
        result = scan_stream(substream(chart + repeat(7, 8)))
        self.assertNotIn("native_physical_formulas", result["counts"])
        self.assertNotIn("repeat_source_physical_formula", result["counts"])





    def test_extended_headers_and_all_structural_limits_fail_explicitly(self):
        data = substream(record(0xb008, bytes(33000), extended=True))
        self.assertEqual(scan_stream(data)["counts"]["native_filter_criteria_record"], 1)
        bad = [data[:-1], data[:-4], substream() + b"x", bof() + record(0x600, b"abc")[:-1],
               bof() + struct.pack("<HH", 0x1234, 0x8000) + b"x",
               bof() + record(0xa, b"x"), substream() + record(1)]
        for value in bad:
            with self.subTest(length=len(value)), self.assertRaises(ScanError):
                scan_stream(value)
        with self.assertRaisesRegex(ScanError, "record limit"):
            scan_stream(data, Limits(max_records=2))
        with self.assertRaisesRegex(ScanError, "stream byte limit"):
            scan_stream(data, Limits(max_stream_bytes=len(data) - 1))
        with self.assertRaisesRegex(ScanError, "depth limit"):
            scan_stream(substream(substream()), Limits(max_depth=1))
        self.assertEqual(scan_stream(data, Limits(max_stream_bytes=len(data)))["counts"]["records"], 3)

    def test_initial_extended_native_bof_uses_its_actual_payload_offset(self):
        body = record(0xb008, b"criteria")
        for extended in (False, True):
            with self.subTest(extended=extended):
                start = record(0x809, struct.pack("<HH", 0x1001, 0x10), extended=extended)
                result = scan_stream(start + body + record(0xa))
                self.assertEqual(result["dialect"], "cell8")
                self.assertEqual(result["counts"]["native_filter_criteria_record"], 1)
                self.assertEqual(result["samples"][0]["record_offset"], len(start))
        for version, expected in ((0x500, "biff5"), (0x600, "biff8")):
            with self.subTest(version=version):
                self.assertEqual(scan_stream(substream(version=version))["dialect"], expected)
                invalid = record(0x809, struct.pack("<HH", version, 5), extended=True)
                with self.assertRaisesRegex(ScanError, "extended initial BOF requires native"):
                    scan_stream(invalid + record(0xa))
        start = record(0x809, struct.pack("<HH", 0x1001, 5), extended=True)
        for end in range(len(start)):
            with self.subTest(end=end), self.assertRaises(ScanError):
                scan_stream(start[:end])

    def test_named_cfb_storages_do_not_hide_a_book_stream_or_abort_a_batch(self):
        raw = substream(record(0xb008))

        class Container:
            types = {"Workbook": 1}
            def __enter__(self): return self
            def __exit__(self, *args): pass
            def exists(self, name): return name in self.types
            def get_type(self, name): return self.types[name]
            def get_size(self, name):
                if self.types[name] != 2:
                    raise TypeError("object is not an OLE stream")
                return len(raw)
            def openstream(self, name): return io.BytesIO(raw)

        fake = SimpleNamespace(OleFileIO=lambda _: Container(), STGTY_STREAM=2)
        with patch.dict(sys.modules, olefile=fake):
            for types, expected in (({"Workbook": 1, "Book": 2}, "Book"),
                                    ({"Workbook": 2, "Book": 1}, "Workbook")):
                with self.subTest(types=types), patch.object(Container, "types", types):
                    self.assertEqual(workbook_stream(CFB_MAGIC, Limits()), (expected, raw))
            with patch.object(Container, "types", {"Workbook": 2, "Book": 2}):
                with self.assertRaisesRegex(ScanError, "ambiguous"):
                    workbook_stream(CFB_MAGIC, Limits())
            with tempfile.TemporaryDirectory() as directory:
                storage = Path(directory) / "storage.cfb"
                storage.write_bytes(CFB_MAGIC)
                valid = Path(directory) / "valid.cell"
                valid.write_bytes(raw)
                output = io.StringIO()
                with contextlib.redirect_stdout(output):
                    self.assertEqual(main([str(storage), str(valid)]), 0)
                lines = [json.loads(line) for line in output.getvalue().splitlines()]
                self.assertEqual(lines[0]["status"], "unsupported")
                self.assertNotIn("counts", lines[0])
                self.assertEqual(lines[1]["status"], "scanned")
                self.assertEqual(lines[-1]["type"], "summary")
                self.assertEqual(lines[-1]["statuses"], {"unsupported": 1, "scanned": 1})
                self.assertEqual(lines[-1]["unique_source_counts"]["native_filter_criteria_record"], 1)

    def test_cfb_recursion_failure_keeps_later_files_and_summary(self):
        raw = substream(record(0xb008))
        for failure in ("constructor", "container_enter", "container_exit",
                        "openstream", "stream_enter", "stream_exit", "read"):
            with self.subTest(failure=failure):
                def fail_at(stage):
                    if stage == failure:
                        raise RecursionError("deep CFB structure")

                class Stream(io.BytesIO):
                    def __enter__(self):
                        fail_at("stream_enter")
                        return super().__enter__()
                    def __exit__(self, *args):
                        result = super().__exit__(*args)
                        fail_at("stream_exit")
                        return result
                    def read(self, *args):
                        fail_at("read")
                        return super().read(*args)

                class Container:
                    def __init__(self, _): fail_at("constructor")
                    def __enter__(self):
                        fail_at("container_enter")
                        return self
                    def __exit__(self, *args): fail_at("container_exit")
                    def exists(self, name): return name == "Workbook"
                    def get_type(self, name): return 2
                    def get_size(self, name): return len(raw)
                    def openstream(self, name):
                        fail_at("openstream")
                        return Stream(raw)

                fake = SimpleNamespace(OleFileIO=Container, STGTY_STREAM=2)
                with patch.dict(sys.modules, olefile=fake), tempfile.TemporaryDirectory() as directory:
                    malformed = Path(directory) / "deep.cfb"
                    malformed.write_bytes(CFB_MAGIC)
                    valid = Path(directory) / "valid.cell"
                    valid.write_bytes(raw)
                    output = io.StringIO()
                    with contextlib.redirect_stdout(output):
                        self.assertEqual(main([str(malformed), str(valid)]), 1)
                    lines = [json.loads(line) for line in output.getvalue().splitlines()]
                    self.assertEqual(lines[0]["status"], "error")
                    self.assertIn("CFB structure exceeds parser recursion limit", lines[0]["reason"])
                    self.assertNotIn("counts", lines[0])
                    self.assertEqual(lines[1]["status"], "scanned")
                    self.assertEqual(lines[-1]["type"], "summary")
                    self.assertEqual(lines[-1]["statuses"], {"error": 1, "scanned": 1})
                    self.assertEqual(lines[-1]["unique_source_counts"]["native_filter_criteria_record"], 1)

    def test_samples_are_bounded_without_losing_candidate_counts(self):
        data = substream(record(0xb008) * 5)
        result = scan_stream(data, Limits(max_samples=2))
        self.assertEqual(len(result["samples"]), 2)
        self.assertEqual(result["sample_count"], 5)
        self.assertTrue(result["samples_truncated"])
        self.assertEqual(result["counts"]["native_filter_criteria_record"], 5)

    def test_filepass_abandons_partial_observations_before_encrypted_payload(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "locked.xls"
            raw = bof() + record(0xb008) + record(0x2f, b"locked") + b"not record framed"
            path.write_bytes(raw)
            result = scan_file(path)
            self.assertEqual(result["status"], "locked")
            self.assertNotIn("counts", result)
            self.assertEqual(result["sha256"], digest(raw))

    def test_hash_and_input_bounds_are_checked_before_accepting_results(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "source.cell"
            raw = substream()
            path.write_bytes(raw)
            self.assertEqual(scan_file(path, digest(raw))["status"], "scanned")
            bad = scan_file(path, "0" * 64)
            self.assertEqual(bad["status"], "error")
            self.assertNotIn("counts", bad)
            self.assertEqual(scan_file(path, limits=Limits(max_input_bytes=len(raw)-1))["status"], "error")
            self.assertEqual(path.read_bytes(), raw)

    def test_cfb_stream_size_is_checked_before_open_and_ambiguous_names_are_rejected(self):
        class Container:
            def __enter__(self): return self
            def __exit__(self, *args): pass
            def exists(self, name): return name == "Workbook"
            def get_type(self, name): return 2
            def get_size(self, name): return 1000
            def openstream(self, name): raise AssertionError("must not open oversized stream")
        fake = SimpleNamespace(OleFileIO=lambda _: Container(), STGTY_STREAM=2)
        with patch.dict(sys.modules, olefile=fake):
            with self.assertRaisesRegex(ScanError, "stream byte limit"):
                workbook_stream(CFB_MAGIC, Limits(max_stream_bytes=999))
            with patch.object(Container, "exists", return_value=True):
                with self.assertRaisesRegex(ScanError, "ambiguous"):
                    workbook_stream(CFB_MAGIC, Limits())
            with patch.object(Container, "exists", return_value=False):
                with self.assertRaises(NotScanned):
                    workbook_stream(CFB_MAGIC, Limits())
            with patch.object(Container, "openstream", return_value=io.BytesIO(b"short")):
                with self.assertRaisesRegex(ScanError, "size mismatch"):
                    workbook_stream(CFB_MAGIC, Limits())

    def test_cli_manifest_deduplicates_scanned_hashes_and_reports_exclusions(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            raw = substream(repeat(2, 3) + formula(2))
            source = root / "native.cell"
            source.write_bytes(raw)
            unknown = root / "unknown"
            unknown.write_bytes(b"unsupported")
            entries = [{"path": str(source), "sha256": digest(raw)}] * 2
            entries.append({"path": str(unknown), "sha256": digest(b"unsupported")})
            manifest = root / "manifest.json"
            manifest.write_text(json.dumps({"files": entries}))
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                self.assertEqual(main(["--manifest", str(manifest)]), 0)
            lines = [json.loads(line) for line in output.getvalue().splitlines()]
            summary = lines[-1]
            self.assertEqual(summary["statuses"], {"scanned": 2, "unsupported": 1})
            self.assertEqual(summary["unique_scanned_sources"], 1)
            self.assertEqual(summary["unique_source_counts"]["native_repetition_records"], 1)
            self.assertEqual(summary["unique_scanned_streams"], 1)
            self.assertEqual(summary["unique_stream_counts"], summary["unique_source_counts"])
            self.assertTrue(lines[1]["duplicate_scanned_source"])
            self.assertEqual(summary["manifest_sha256"], digest(manifest.read_bytes()))
            with self.assertRaisesRegex(ScanError, "files list"):
                manifest_entries(manifest, Limits(max_files=2))
            with self.assertRaisesRegex(ScanError, "byte limit"):
                manifest_entries(manifest, Limits(max_manifest_bytes=2))
            manifest.write_text(json.dumps({"files": [{"path": "source"}]}))
            with self.assertRaisesRegex(ScanError, "SHA-256"):
                manifest_entries(manifest, Limits())

    def test_cli_counts_a_workbook_stream_once_across_distinct_wrappers(self):
        stream = substream(repeat(2, 3) + formula(2))
        container = SimpleNamespace(
            exists=lambda name: name == "Workbook",
            get_type=lambda _: 2,
            get_size=lambda _: len(stream),
            openstream=lambda _: io.BytesIO(stream),
        )
        fake = SimpleNamespace(
            OleFileIO=lambda _: contextlib.nullcontext(container), STGTY_STREAM=2,
        )
        inputs = {
            "first.cell": CFB_MAGIC + b"first wrapper",
            "second.cell": CFB_MAGIC + b"second wrapper",
            "other.cell": substream(repeat(3, 4) + formula(3)),
            "locked.cell": substream(record(0x2f, b"locked")),
        }
        with tempfile.TemporaryDirectory() as directory:
            paths = []
            for name, raw in inputs.items():
                path = Path(directory) / name
                path.write_bytes(raw)
                paths.append(str(path))
            output = io.StringIO()
            with patch.dict(sys.modules, olefile=fake), contextlib.redirect_stdout(output):
                self.assertEqual(main(paths), 0)

        first, second, other, locked, summary = [
            json.loads(line) for line in output.getvalue().splitlines()
        ]
        self.assertNotEqual(first["sha256"], second["sha256"])
        self.assertEqual(first["stream_sha256"], second["stream_sha256"])
        self.assertNotEqual(first["stream_sha256"], other["stream_sha256"])
        self.assertEqual(first["counts"], other["counts"])
        self.assertEqual(locked["status"], "locked")
        self.assertIn("stream_sha256", locked)
        self.assertEqual(summary["unique_scanned_sources"], 3)
        self.assertEqual(summary["unique_source_counts"]["native_repetition_records"], 3)
        self.assertEqual(summary["unique_scanned_streams"], 2)
        self.assertEqual(summary["unique_stream_counts"], {
            "native_physical_formulas": 2,
            "native_repetition_records": 2,
            "records": 8,
            "repeat_source_physical_formula": 2,
            "substreams": 2,
        })

    def test_output_exhaustion_cannot_print_a_complete_summary(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "source.xls"
            source.write_bytes(substream())
            output, errors = io.StringIO(), io.StringIO()
            with contextlib.redirect_stdout(output), contextlib.redirect_stderr(errors):
                self.assertEqual(main([str(source), "--max-output-bytes", "1"]), 1)
            self.assertEqual(output.getvalue(), "")
            self.assertIn("no complete summary", errors.getvalue())
        with self.assertRaisesRegex(ValueError, "positive"):
            Limits(max_records=0)

    def test_failed_hash_entry_does_not_suppress_a_later_verified_copy(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "source.cell"
            raw = substream(record(0xb008))
            source.write_bytes(raw)
            manifest = Path(directory) / "manifest.json"
            manifest.write_text(json.dumps({"files": [
                {"path": str(source), "sha256": "0" * 64},
                {"path": str(source), "sha256": digest(raw)},
            ]}))
            output = io.StringIO()
            with contextlib.redirect_stdout(output):
                self.assertEqual(main(["--manifest", str(manifest)]), 1)
            lines = [json.loads(line) for line in output.getvalue().splitlines()]
            self.assertNotIn("counts", lines[0])
            self.assertFalse(lines[1]["duplicate_scanned_source"])
            self.assertEqual(lines[-1]["statuses"], {"error": 1, "scanned": 1})
            self.assertEqual(lines[-1]["unique_source_counts"]["native_filter_criteria_record"], 1)
            self.assertEqual(lines[-1]["unique_scanned_streams"], 1)
            self.assertEqual(lines[-1]["unique_stream_counts"], lines[-1]["unique_source_counts"])


if __name__ == "__main__":
    unittest.main()
