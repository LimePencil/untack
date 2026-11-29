"""Checks source evidence without requiring the optional OLE library."""
from contextlib import nullcontext
from io import BytesIO
import struct
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from validate_legacy import evidence, sha


def record(kind, payload=b""):
    return struct.pack("<HH", kind, len(payload)) + payload


class LegacyEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.make_workbook()

    def make_workbook(self, extended=False):
        bof = record(0x0809, b"\x01\x10")
        initial_bof = (struct.pack("<HHH", 0x0809, 0x8002, 0) + b"\x01\x10"
                       if extended else bof)
        eof = record(0x000a)
        blank = record(0x0201, struct.pack("<IHH", 256, 0, 0))
        first = record(0xb002, struct.pack("<II", 256, 258))
        second = record(0xb002, struct.pack("<II", 258, 260))
        sheet1_offset = len(initial_bof) + 2 * len(record(0x0085, b"\0" * 4)) + len(eof)
        cell_offset = sheet1_offset + len(bof)
        first_offset = cell_offset + len(blank)
        second_offset = first_offset + len(first)
        self.inactive_offset = second_offset + len(second)
        sheet2_offset = self.inactive_offset + len(second) + len(eof)
        self.workbook = (
            initial_bof + record(0x0085, struct.pack("<I", sheet1_offset))
            + record(0x0085, struct.pack("<I", sheet2_offset)) + eof
            + bof + blank + first + second + second + eof
            + bof + second + eof
        )
        self.other_sheet_offset = sheet2_offset + len(bof)
        self.source_hash = sha(self.workbook)
        self.cell = {
            "address": "A260",
            "binary_source": {"stream": "Workbook", "offset": cell_offset,
                              "record_id": 0x0201, "raw_hex": blank.hex()},
            "derived": [self.repetition(first, first_offset, 257, 259),
                        self.repetition(second, second_offset, 259, 261)],
        }

    def repetition(self, raw, offset, source, last):
        return {"kind": "binary_row_repetition",
                "value": {"source_row": source, "last_row": last, "stream": "Workbook",
                          "offset": offset, "record_id": 0xb002, "raw_hex": raw.hex()},
                "provenance": {"sources": [{"file_hash": self.source_hash, "sheet_id": "sheet1",
                                            "range": f"A{source}"}]}}

    def verify(self, workbook=None, cell=None):
        workbook = self.workbook if workbook is None else workbook
        cell = self.cell if cell is None else cell
        document = {"source": {"sha256": sha(workbook)}, "format": "han_cell2010_binary",
                    "sheets": [{"id": "sheet1", "cells": [cell]}]}
        original = SimpleNamespace(open=lambda _: BytesIO(workbook))
        cfb = SimpleNamespace(openstream=lambda _: BytesIO(workbook))
        olefile = SimpleNamespace(OleFileIO=lambda _: nullcontext(cfb))
        with patch.dict("sys.modules", olefile=olefile):
            return evidence(document, original)

    def test_cell8_blank_accepts_two_physical_hops_in_one_column(self):
        self.assertEqual(self.verify()["cells_proven_through_row_repetition"], 1)

    def test_cell8_blank_accepts_repetition_after_an_extended_initial_bof(self):
        self.make_workbook(extended=True)
        self.assertEqual(self.verify()["cells_proven_through_row_repetition"], 1)

    def test_cell8_blank_rejects_a_missing_intermediate_hop(self):
        self.cell["derived"].pop(0)
        with self.assertRaises(AssertionError):
            self.verify()

    def test_cell8_blank_rejects_identical_record_in_another_sheet(self):
        self.cell["derived"][1]["value"]["offset"] = self.other_sheet_offset
        with self.assertRaises(AssertionError):
            self.verify()

    def test_cell8_blank_rejects_identical_record_after_source_row_is_inactive(self):
        self.cell["derived"][1]["value"]["offset"] = self.inactive_offset
        with self.assertRaises(AssertionError):
            self.verify()

    def test_cell8_blank_rejects_a_citation_to_the_physical_row_for_second_hop(self):
        self.cell["derived"][1]["provenance"]["sources"][0]["range"] = "A257"
        with self.assertRaises(AssertionError):
            self.verify()

    def test_ordinary_formula_rejects_group_anchor_absent_from_tokens(self):
        bof = record(0x0809, b"\x01\x10")
        tokens = b"\x1e\x07\x00"
        cache = struct.pack("<d", 7)
        formula = record(0x0006, struct.pack("<IHH", 0, 0, 0) + cache
                         + b"\0" * 6 + struct.pack("<H", len(tokens)) + tokens)
        workbook = bof + formula + record(0x000a)
        source = {"file_hash": sha(workbook), "sheet_id": "sheet1", "range": "A1"}
        sources = [source]
        attributes = {"binary_cache_hex": cache.hex(), "binary_tokens_hex": tokens.hex()}
        cell = {"address": "A1",
                "binary_source": {"stream": "Workbook", "offset": len(bof),
                                  "record_id": 0x0006, "raw_hex": formula.hex()},
                "formula": {"text": "", "attributes": attributes, "cache": {"freshness": "unknown"},
                            "derived_expression": {"provenance": {"sources": sources}}}}
        self.assertEqual(self.verify(workbook, cell)["derived_expressions_with_same_cell_source"], 1)
        attributes["binary_group_anchor"] = "Z9"
        sources.append({**source, "range": "Z9"})
        with self.assertRaises(AssertionError):
            self.verify(workbook, cell)


if __name__ == "__main__":
    unittest.main()
