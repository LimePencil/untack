"""Independent oracle framing tests run without optional research dependencies."""
from contextlib import nullcontext
from io import BytesIO
import struct
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from legacy_record_oracle import analyze, records, repeat_native_row


def record(kind, payload):
    return struct.pack('<HH', kind, len(payload)) + payload


class LegacyOracleFramingTests(unittest.TestCase):
    def test_native_repeat_retains_values_blanks_and_source_offsets(self):
        sheet = {"cells": [{"row": 2, "column": 1, "value": "saved", "offset": 50}],
                 "blanks": [{"row": 2, "column": 3, "offset": 70}]}
        repeat_native_row(sheet, struct.pack("<II", 1, 3), 100, 1)
        self.assertEqual([c["row"] for c in sheet["cells"]], [2, 3, 4])
        self.assertEqual([c["value"] for c in sheet["cells"]], ["saved"] * 3)
        self.assertEqual([c["offset"] for c in sheet["cells"]], [50] * 3)
        self.assertEqual([c["column"] for c in sheet["blanks"]], [3] * 3)
        self.assertEqual(sheet["cells"][2]["repeat_record_offset"], 100)
        self.assertEqual(sheet["cells"][2]["repeat_source_row"], 2)

    def test_native_repeat_rejects_malformed_ranges_and_existing_destinations(self):
        for payload in [b"\0" * 7, struct.pack("<II", 3, 2),
                        struct.pack("<II", 0, 1048576)]:
            with self.subTest(payload=payload), self.assertRaises(AssertionError):
                repeat_native_row({"cells": [], "blanks": []}, payload, 0, None)
        with self.assertRaises(AssertionError):
            repeat_native_row({"cells": [{"row": 2}], "blanks": []},
                              struct.pack("<II", 0, 2), 0, 0)

    def test_cell8_extended_record_does_not_consume_next_record(self):
        payload = b'x' * 40000
        stream = record(0x809, b'\x01\x10')
        stream += struct.pack('<HHH', 0xfc, 0x8000 | (len(payload) & 0x7fff), len(payload) >> 15) + payload
        stream += record(0xa, b'')
        parsed = list(records(stream))
        self.assertEqual(parsed[1], (6, 0xfc, payload))
        self.assertEqual(parsed[2], (40012, 0xa, b''))

    def test_biff_high_length_bit_is_not_cell8_extension(self):
        payload = b'x' * 40000
        stream = record(0x809, b'\x00\x06') + record(0xfc, payload)
        self.assertEqual(list(records(stream))[1], (6, 0xfc, payload))

    def test_extended_initial_bof_establishes_cell8_framing(self):
        bof = struct.pack("<HHH", 0x0809, 0x8002, 0) + b"\x01\x10"
        eof = record(0x000a, b"")
        self.assertEqual(list(records(bof + eof)),
                         [(0, 0x0809, b"\x01\x10"), (8, 0x000a, b"")])

    def test_truncated_headers_and_payloads_fail(self):
        bof = record(0x809, b'\x01\x10')
        for tail in [b'\x01', b'\xfc\x00\x00\x80', b'\xfc\x00\x00\x80\x01',
                     b'\xfc\x00\x00\x80\x01\x00', b'\xfc\x00\x01\x00']:
            with self.subTest(tail=tail), self.assertRaises(AssertionError):
                list(records(bof + tail))

    def test_analyze_rejects_unsupported_workbook_records(self):
        for kind, message in (
            (0x003c, "CONTINUE not implemented by research oracle"),
            (0x0204, "cell record 0204 not implemented by oracle"),
        ):
            workbook = record(0x809, b"\x00\x06") + record(kind, b"")
            cfb = SimpleNamespace(openstream=lambda _: BytesIO(workbook))
            olefile = SimpleNamespace(OleFileIO=lambda _: nullcontext(cfb))
            path = SimpleNamespace(read_bytes=lambda: workbook)
            with self.subTest(kind=kind), patch.dict("sys.modules", olefile=olefile):
                with self.assertRaisesRegex(AssertionError, message):
                    analyze(path)

    def test_analyze_repeats_only_the_active_native_row(self):
        globals_bof = record(0x0809, struct.pack("<HH", 0x1001, 0x0005))
        eof = record(0x000a, b"")
        name = b"\x01\x01S\x00"
        sheet_offset = len(globals_bof) + 4 + 6 + len(name) + len(eof)
        boundsheet = record(0x0085, struct.pack("<IBB", sheet_offset, 0, 0) + name)
        sheet_bof = record(0x0809, struct.pack("<HH", 0x1001, 0x0010))
        workbook = globals_bof + boundsheet + eof + sheet_bof
        workbook += record(0x0203, struct.pack("<IHHd", 5, 2, 0, 6.0))
        workbook += record(0x0208, struct.pack("<I", 12) + bytes(14))
        workbook += record(0xb002, struct.pack("<II", 5, 8))
        workbook += record(0x0203, struct.pack("<IHHd", 12, 2, 0, 13.0))
        workbook += record(0xb002, struct.pack("<II", 12, 13))
        workbook += record(0xb002, struct.pack("<II", 13, 14)) + eof
        cfb = SimpleNamespace(openstream=lambda _: BytesIO(workbook))
        olefile = SimpleNamespace(OleFileIO=lambda _: nullcontext(cfb))
        path = SimpleNamespace(read_bytes=lambda: workbook)

        with patch.dict("sys.modules", olefile=olefile):
            cells = analyze(path)["sheets"][0]["cells"]

        self.assertEqual([(cell["row"], cell["value"]) for cell in cells],
                         [(6, 6.0), (13, 13.0), (14, 13.0), (15, 13.0)])
