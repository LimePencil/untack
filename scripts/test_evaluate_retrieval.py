import copy
import csv
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from evaluate_retrieval import BM25, BM25F, Passage, digest, evaluate, retrieval_result


class MixedFixtureTests(unittest.TestCase):
    def test_pinned_inputs_and_delimited_answers_match_the_original_fields(self):
        root = Path(__file__).resolve().parents[1]
        manifest = json.loads((root / "fixtures/retrieval_mixed_questions.json").read_bytes())
        for name, book in manifest["workbooks"].items():
            path = root / book["path"]
            self.assertEqual(digest(path), book["sha256"], name)
            if "input_format" not in book:
                continue
            dialect = book["input_format"]
            with path.open(encoding="utf-8-sig", newline="") as source:
                rows = csv.reader(source, delimiter={"csv": ",", "tsv": "\t"}[dialect], strict=True)
                fields = {
                    f"{column}{row}": value
                    for row, values in enumerate(rows, start=1)
                    for column, value in zip("ABCDE", values, strict=True)
                }
            questions = [q for q in manifest["questions"] if q["workbook"] == name]
            self.assertTrue(questions, name)
            for question in questions:
                self.assertEqual(question["sheet_id"], f"{dialect}:1")
                for address, cell in question["cells"].items():
                    self.assertEqual(cell, {"kind": "string", "value": fields[address]}, question["id"])


class RankingTests(unittest.TestCase):
    def test_ranking_matches_normalized_latin_and_hangul_and_preserves_tie_order(self):
        index = BM25(["한글 café", "한글 café", "travel costs"])
        self.assertEqual(index.rank("한글에서 ＣＡＦE\u0301"), [0, 1])
        self.assertEqual(index.rank("missing"), [])

    def test_field_lengths_change_rank_even_when_concatenated_text_ties(self):
        documents = [
            ("filler filler filler filler", "ledger target", "workbook"),
            ("target filler filler filler filler", "ledger", "workbook"),
        ]
        self.assertEqual(BM25(" ".join(fields) for fields in documents).rank("target"), [0, 1])
        self.assertEqual(BM25F(documents).rank("target"), [1, 0])

    def test_field_scores_saturate_after_summing_and_use_document_frequency(self):
        index = BM25F([
            ("target filler filler filler",) * 3,
            ("target target target target", "filler filler filler filler", "filler filler filler filler"),
        ])
        self.assertEqual(index.rank("target target"), [1, 0])

    def test_separate_fields_use_the_shared_tokenizer_and_handle_empty_fields(self):
        index = BM25F([("한글 café", "", ""), ("한글 café", "", ""), ("travel costs", "", "")])
        self.assertEqual(index.rank("한글에서 ＣＡＦE\u0301"), [0, 1])
        self.assertEqual(index.rank("missing"), [])
        self.assertEqual(BM25F([]).rank("한글"), [])

    def test_coverage_requires_the_right_workbook_and_sheet_and_all_cells(self):
        addresses = {"A1", "B1"}
        passages = [
            Passage("other", "sheet1", "Ledger", "target", frozenset(addresses)),
            Passage("expected", "sheet2", "Ledger", "target", frozenset(addresses)),
            Passage("expected", "sheet1", "Ledger", "target", frozenset({"A1"})),
            Passage("expected", "sheet1", "Ledger", "target", frozenset({"B1"})),
        ]
        result = retrieval_result(passages, [0, 1, 2, 3], "expected", "sheet1", addresses)
        self.assertEqual(result["rank"], 4)
        self.assertTrue(result["top5"])
        self.assertFalse(result["top1"])
        self.assertEqual(result["missing_addresses_at_5"], [])
        self.assertEqual(
            [entry["matched_addresses"] for entry in result["top_results"]],
            [[], [], ["A1"], ["B1"]],
        )

        miss = retrieval_result(passages, [0, 1, 2], "expected", "sheet1", addresses)
        self.assertIsNone(miss["rank"])
        self.assertEqual(miss["missing_addresses_at_5"], ["B1"])

        late = retrieval_result(passages, [0, 1, 2, 0, 1, 3], "expected", "sheet1", addresses)
        self.assertEqual(late["rank"], 6)
        self.assertFalse(late["top5"])
        self.assertEqual(late["missing_addresses_at_5"], ["B1"])


class EvaluationTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.binary = root / "untack"
        self.binary.write_bytes(b"a binary")
        self.workbook = root / "book.cell"
        self.workbook.write_bytes(b"an original workbook")
        self.file_hash = hashlib.sha256(self.workbook.read_bytes()).hexdigest()
        self.manifest_path = root / "questions.json"
        self.manifest = {
            "workbooks": {"book": {"path": str(self.workbook), "sha256": self.file_hash}},
            "questions": [
                {
                    "id": "local-sheet-name", "language": "ko", "query": "보관에서",
                    "workbook": "book", "sheet_id": "sheet1",
                    "cells": {"A1": {"kind": "number", "value": 1}},
                },
                {
                    "id": "miss", "language": "en", "query": "unfindable",
                    "workbook": "book", "sheet_id": "sheet1",
                    "cells": {"B1": {"kind": "string", "value": "요약"}},
                },
            ],
        }
        self.chunks = [{
            "schema_version": 1, "file_hash": self.file_hash,
            "sheet_id": "sheet1", "sheet_name": "보관", "extraction_status": "partial",
            "text": "1\t요약",
            "cells": [{"address": "A1", "text_bytes": [0, 1]}, {"address": "B1", "text_bytes": [2, 8]}],
        }]
        self.values = {
            "A1": {"formula": {"cache": {"value": {"type": "number", "value": 1.0}}},
                   "stored": {"value": None}},
            "B1": {"formula": None, "stored": {"value": {"type": "string", "value": "요약"}}},
        }
        self.source_overrides = {}
        self.read_addresses = []
        self.expected_chunk_args = []
        self.expected_format = None
        self.chunk_calls = []
        self.other_workbooks = {}
        self.chunk_exit = 2
        subprocess_patch = patch("evaluate_retrieval.subprocess.run", side_effect=self.run_cli)
        subprocess_patch.start()
        self.addCleanup(subprocess_patch.stop)

    def run_cli(self, args, **_options):
        self.assertEqual(Path(args[0]), self.binary)
        if args[1:] == ["--version"]:
            return subprocess.CompletedProcess(args, 0, b"untack 1.0.0\n", b"")
        operation, path, *flags = args[1:]
        path = Path(path)
        if path == self.workbook:
            file_hash, chunks = self.file_hash, self.chunks
        else:
            file_hash, chunks = self.other_workbooks[path]
        if operation == "chunks":
            self.assertEqual(flags, self.expected_chunk_args)
            self.chunk_calls.append(path)
            if self.chunk_exit != 2:
                return subprocess.CompletedProcess(args, self.chunk_exit, b"", b"cannot open workbook")
            stdout = "\n".join(json.dumps(row, ensure_ascii=False) for row in chunks) + "\n"
            return subprocess.CompletedProcess(args, 2, stdout.encode("utf-8"), b"")

        self.assertEqual(operation, "read")
        if self.expected_format:
            self.assertEqual(flags[flags.index("--input-format") + 1], self.expected_format)
        self.assertIn("--cells-only", flags)
        self.assertEqual(flags[flags.index("--expected-file-hash") + 1], file_hash)
        self.assertEqual(flags[flags.index("--sheet-id") + 1], "sheet1")
        address = flags[flags.index("--range") + 1]
        self.read_addresses.append(address)
        body = {
            "schema_version": "untack.query.v1", "operation": "read",
            "response_status": "complete", "extraction_status": "partial",
            "continuation": None, "total_items": 1, "file_hash": file_hash,
            "read_scope": {"cells_only": True, "sheet_id": "sheet1", "range": address},
            "items": [{
                "kind": "cell",
                "source": {
                    "file_hash": file_hash, "sheet_id": "sheet1", "range": address,
                    **self.source_overrides,
                },
                "data": {"address": address, **self.values[address]},
            }],
        }
        return subprocess.CompletedProcess(args, 2, json.dumps(body).encode("utf-8"), b"")

    def run_evaluation(self, **options):
        self.manifest_path.write_text(json.dumps(self.manifest), encoding="utf-8")
        return evaluate(self.binary, self.manifest_path, **options)

    def test_sheet_name_can_recover_cells_and_zero_scores_stay_misses(self):
        result = self.run_evaluation()
        self.assertEqual(result, self.run_evaluation())
        self.assertNotIn("chunk_bytes", result)
        self.assertEqual(list(result["overall"]), ["questions", "text_only", "text_and_sheet_name"])
        self.assertEqual(result["overall"]["text_only"], {"found": 0, "top1": 0, "top5": 0})
        self.assertEqual(result["overall"]["text_and_sheet_name"], {"found": 1, "top1": 1, "top5": 1})
        self.assertEqual(result["by_language"]["ko"]["text_and_sheet_name"]["top1"], 1)
        self.assertEqual(result["by_language"]["en"]["text_and_sheet_name"]["found"], 0)
        self.assertEqual(result["results"][1]["text_and_sheet_name"]["missing_addresses_at_5"], ["B1"])
        self.assertEqual(result["partial_workbooks"], 1)
        self.assertEqual(result["verified_cells"], 2)
        self.assertEqual(result["binary"]["version"], "untack 1.0.0")
        self.assertEqual(result["binary"]["sha256"], hashlib.sha256(b"a binary").hexdigest())
        self.assertEqual(result["manifest_sha256"], hashlib.sha256(self.manifest_path.read_bytes()).hexdigest())
        self.assertEqual(self.read_addresses, ["A1", "B1", "A1", "B1"])

    def test_workbook_name_disambiguates_duplicate_sheets_without_using_the_expected_target(self):
        other = self.workbook.with_name("intake-actual.cell")
        other.write_bytes(b"a different workbook with the same sheet and cells")
        other_hash = hashlib.sha256(other.read_bytes()).hexdigest()
        self.other_workbooks[other] = (other_hash, [{**self.chunks[0], "file_hash": other_hash}])
        self.manifest["workbooks"]["control"] = {"path": str(other), "sha256": other_hash}
        question = self.manifest["questions"][0]
        self.manifest["questions"] = [
            {**question, "id": "first-hash", "query": "actual 보관에서"},
            {**question, "id": "second-hash", "query": "actual 보관에서", "workbook": "control"},
        ]
        self.expected_chunk_args = ["--chunk-bytes", "64"]
        base = self.run_evaluation(chunk_bytes=64)
        result = self.run_evaluation(include_workbook_names=True, chunk_bytes=64)
        compared = self.run_evaluation(compare_separate_fields=True, chunk_bytes=64)

        arm = "text_and_sheet_and_workbook_name"
        rows = result["results"]
        self.assertEqual([row["text_and_sheet_name"]["rank"] for row in rows], [1, 2])
        self.assertEqual([row[arm]["rank"] for row in rows], [2, 1])
        for row in rows:
            self.assertEqual(
                [passage["file_hash"] for passage in row[arm]["top_results"]],
                [other_hash, self.file_hash],
            )
        self.assertEqual(self.chunk_calls, [self.workbook, other] * 3)
        self.assertEqual(result["chunk_bytes"], 64)
        self.assertEqual(list(compared["overall"]), [*result["overall"], "separate_fields"])
        self.assertEqual(
            compared["ranking"].pop("separate_fields"),
            {"algorithm": "BM25F", "weights": {"text": 1, "sheet_name": 1, "workbook_stem": 1}},
        )
        self.assertEqual(compared["overall"].pop("separate_fields"), {"found": 2, "top1": 1, "top5": 2})
        self.assertEqual(compared["by_language"]["ko"].pop("separate_fields")["top1"], 1)
        self.assertEqual(
            [row.pop("separate_fields")["rank"] for row in compared["results"]],
            [2, 1],
        )
        self.assertEqual(compared, result)
        self.assertEqual(result["overall"].pop(arm), {"found": 2, "top1": 1, "top5": 2})
        self.assertEqual(result["by_language"]["ko"].pop(arm)["top1"], 1)
        for row in rows:
            row.pop(arm)
        self.assertEqual(result, base)

    def test_rejects_invalid_chunk_sizes_before_reading_passages(self):
        for size in (0, 3, True, 4.5):
            with self.subTest(size=size):
                with self.assertRaisesRegex(ValueError, "integer of at least 4"):
                    self.run_evaluation(chunk_bytes=size)
        self.assertEqual(self.chunk_calls, [])
        self.assertEqual(self.read_addresses, [])

    def test_context_ranks_the_original_citations_without_using_hints_as_answers(self):
        self.expected_chunk_args = ["--with-context"]
        self.chunks[0]["context_text"] = 'sheet "보관" [HanCell Cell8]\nA1:B1\t1\t요약'
        self.manifest["questions"][0]["query"] = "HanCell"
        result = self.run_evaluation(compare_context=True)
        self.assertEqual(result["overall"]["text_and_sheet_name"]["top1"], 0)
        self.assertEqual(result["overall"]["context_text"]["top1"], 1)
        self.assertEqual(result["results"][0]["context_text"]["top_results"][0]["matched_addresses"], ["A1"])
        self.assertEqual(self.chunk_calls, [self.workbook])
        self.assertEqual(self.read_addresses, ["A1", "B1"])
        self.chunks[0]["cells"].pop(0)
        self.assertEqual(self.run_evaluation(compare_context=True)["overall"]["context_text"]["top1"], 0)

    def test_context_comparison_rejects_a_missing_or_empty_projection(self):
        self.expected_chunk_args = ["--with-context"]
        for context in [None, "", "  ", 1]:
            with self.subTest(context=context), self.assertRaisesRegex(ValueError, "context_text"):
                self.chunks[0]["context_text"] = context
                self.run_evaluation(compare_context=True)

    def test_explicit_format_is_used_for_indexing_and_cell_verification(self):
        self.expected_format = "tsv"
        self.expected_chunk_args = ["--input-format", "tsv", "--chunk-bytes", "64"]
        book = self.manifest["workbooks"]["book"]
        book["input_format"] = "tsv"
        result = self.run_evaluation(chunk_bytes=64)
        self.assertEqual(result["workbooks"]["book"]["input_format"], "tsv")
        self.assertEqual(self.read_addresses, ["A1", "B1"])
        book["input_format"] = "unknown"
        with self.assertRaisesRegex(ValueError, "input_format"):
            self.run_evaluation()

    def test_rejects_a_read_from_the_wrong_workbook_sheet_or_address(self):
        for field, value in [("file_hash", "different"), ("sheet_id", "sheet2"), ("range", "A2")]:
            with self.subTest(field=field):
                self.source_overrides = {field: value}
                with self.assertRaises(ValueError):
                    self.run_evaluation()

    def test_rejects_a_wrong_saved_value_even_when_the_query_misses(self):
        self.values["B1"]["stored"]["value"]["value"] = "wrong"
        with self.assertRaises(ValueError):
            self.run_evaluation()
        self.assertEqual(self.read_addresses, ["A1", "B1"])

    def test_rejects_a_boolean_where_the_manifest_expects_a_number(self):
        self.values["A1"]["formula"]["cache"]["value"] = {"type": "boolean", "value": True}
        with self.assertRaises(ValueError):
            self.run_evaluation()

    def test_rejects_malformed_chunk_spans(self):
        original = copy.deepcopy(self.chunks)
        for span in ([3, 8], [2, 9], [8, 2], [2, True]):
            with self.subTest(span=span):
                self.chunks = copy.deepcopy(original)
                self.chunks[0]["cells"][1]["text_bytes"] = span
                with self.assertRaises(ValueError):
                    self.run_evaluation()

    def test_rejects_unpinned_workbook_bytes(self):
        self.workbook.write_bytes(b"changed workbook")
        with self.assertRaises(ValueError):
            self.run_evaluation()

    def test_rejects_an_operational_cli_failure(self):
        self.chunk_exit = 1
        with self.assertRaises(ValueError):
            self.run_evaluation()
        self.assertEqual(self.read_addresses, [])


if __name__ == "__main__":
    unittest.main()
