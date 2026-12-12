#!/usr/bin/env python3
"""Compare lexical retrieval over cited Untack passages and optional context."""

import argparse
from collections import Counter
from dataclasses import dataclass
import hashlib
import json
import math
from pathlib import Path
import re
import subprocess
import unicodedata

ROOT = Path(__file__).resolve().parents[1]
DEFAULT_MANIFEST = ROOT / "fixtures/retrieval_questions.json"
ADDRESS = re.compile(r"[A-Z]+[1-9][0-9]*")
WORD = re.compile(r"[가-힣]+|(?:(?![가-힣])[^\W_])+")
STATUSES = {0: "complete_for_supported_scope", 2: "partial"}
K1 = 1.2
B = 0.75


@dataclass(frozen=True)
class Passage:
    file_hash: str
    sheet_id: str
    sheet_name: str
    text: str
    cells: frozenset[str]
    context_text: str = ""


def terms(text):
    words = WORD.findall(unicodedata.normalize("NFKC", text).casefold())
    for word in words:
        if len(word) > 1 and "가" <= word[0] <= "힣":
            for index in range(len(word) - 1):
                yield word[index:index + 2]
        else:
            yield word


def idf_weights(document_count, document_frequencies):
    return {
        term: math.log1p((document_count - count + 0.5) / (count + 0.5))
        for term, count in document_frequencies.items()
    }


class BM25:
    def __init__(self, texts):
        self.frequencies = [Counter(terms(text)) for text in texts]
        self.lengths = [sum(counts.values()) for counts in self.frequencies]
        self.average_length = sum(self.lengths) / (len(self.lengths) or 1)
        document_counts = Counter(term for counts in self.frequencies for term in counts)
        self.weights = idf_weights(len(self.frequencies), document_counts)

    def rank(self, query):
        query_terms = [term for term in dict.fromkeys(terms(query)) if term in self.weights]
        if not query_terms:
            return []
        scores = []
        for index, (counts, length) in enumerate(zip(self.frequencies, self.lengths)):
            normalization = K1 * (1 - B + B * length / self.average_length)
            score = 0.0
            for term in query_terms:
                frequency = counts[term]
                if frequency:
                    score += self.weights[term] * frequency * (K1 + 1) / (frequency + normalization)
            if score > 0:
                scores.append((-score, index))
        scores.sort()
        return [index for _, index in scores]


class BM25F:
    """Apply BM25 saturation once to the sum of normalized field frequencies."""

    def __init__(self, documents):
        self.frequencies = [
            tuple(Counter(terms(text)) for text in fields)
            for fields in documents
        ]
        lengths = [tuple(sum(counts.values()) for counts in fields) for fields in self.frequencies]
        document_count = len(lengths)
        averages = [sum(column) / document_count or 1 for column in zip(*lengths)]
        self.normalizers = [
            tuple(1 - B + B * length / average for length, average in zip(row, averages))
            for row in lengths
        ]
        document_counts = Counter(
            term for fields in self.frequencies for term in set().union(*fields)
        )
        self.weights = idf_weights(document_count, document_counts)

    def rank(self, query):
        query_terms = [term for term in dict.fromkeys(terms(query)) if term in self.weights]
        if not query_terms:
            return []
        scores = []
        for index, (fields, normalizers) in enumerate(zip(self.frequencies, self.normalizers)):
            score = 0.0
            for term in query_terms:
                frequency = sum(counts[term] / norm for counts, norm in zip(fields, normalizers))
                score += self.weights[term] * frequency * (K1 + 1) / (frequency + K1)
            if score > 0:
                scores.append((-score, index))
        scores.sort()
        return [index for _, index in scores]


def digest(path):
    sha = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            sha.update(block)
    return sha.hexdigest()


def run_untack(binary, *args, allowed=(0, 2)):
    result = subprocess.run([str(binary), *map(str, args)], capture_output=True, timeout=90)
    if result.returncode not in allowed or result.stderr:
        stderr = result.stderr.decode("utf-8", errors="replace").strip()
        raise ValueError(f"untack {' '.join(map(str, args))} exited {result.returncode}: {stderr}")
    return result.stdout.decode("utf-8"), result.returncode


def parse_passage(record, file_hash, status, *, compare_context=False):
    if (type(record["schema_version"]) is not int or record["schema_version"] != 1
            or record["file_hash"] != file_hash or record["extraction_status"] != status):
        raise ValueError("chunk schema, workbook hash, or extraction status mismatch")
    sheet_id, sheet_name, text = record["sheet_id"], record["sheet_name"], record["text"]
    if not all(isinstance(field, str) for field in (sheet_id, sheet_name, text)) or not sheet_id:
        raise ValueError("chunk must contain a sheet ID, sheet name, and text")
    encoded = text.encode("utf-8")
    cells = set()
    spans = record.get("cells", [])
    if not isinstance(spans, list):
        raise ValueError("chunk cells must be an array")
    for span in spans:
        address = span["address"]
        start, end = span["text_bytes"]
        if (not ADDRESS.fullmatch(address) or type(start) is not int or type(end) is not int
                or not 0 <= start < end <= len(encoded)):
            raise ValueError(f"invalid cell span for {address}")
        encoded[start:end].decode("utf-8")
        fragment = span.get("fragment")
        if fragment is not None:
            first, last, total = (fragment[key] for key in ("start_byte", "end_byte", "total_bytes"))
            if (any(type(offset) is not int for offset in (first, last, total))
                    or not 0 <= first < last <= total or last - first != end - start):
                raise ValueError(f"invalid fragment offsets for {address}")
        cells.add(address)
    context = record.get("context_text") if compare_context else ""
    if compare_context and (not isinstance(context, str) or not context.strip()):
        raise ValueError("expected a nonempty context_text for each passage")
    return Passage(file_hash, sheet_id, sheet_name, text, frozenset(cells), context)


def input_options(workbook):
    if "input_format" not in workbook:
        return ()
    if workbook["input_format"] not in ("csv", "tsv"):
        raise ValueError("input_format must be csv or tsv when specified")
    return ("--input-format", workbook["input_format"])


def read_passages(binary, path, file_hash, chunk_bytes=None, *, input_args=(), compare_context=False):
    options = list(input_args)
    if chunk_bytes is not None:
        options.extend(("--chunk-bytes", chunk_bytes))
    if compare_context:
        options.append("--with-context")
    stdout, exit_code = run_untack(binary, "chunks", path, *options)
    passages = []
    lines = stdout.split("\n")
    if lines[-1] == "":
        lines.pop()
    for line_number, line in enumerate(lines, 1):
        try:
            passages.append(parse_passage(json.loads(line), file_hash, STATUSES[exit_code],
                                          compare_context=compare_context))
        except (KeyError, TypeError, ValueError) as error:
            raise ValueError(f"{path}, chunk line {line_number}: {error}") from error
    if exit_code == 2 and not passages:
        raise ValueError(f"{path}: partial chunks output contains no JSON records")
    return passages, exit_code == 2


def verify_cell(binary, path, file_hash, question, address, expected, *, input_args=()):
    sheet_id = question["sheet_id"]
    stdout, exit_code = run_untack(
        binary, "read", path, *input_args, "--sheet-id", sheet_id, "--range", address, "--cells-only",
        "--expected-file-hash", file_hash, "--text-limit", "65536",
    )
    read = json.loads(stdout)
    scope = read["read_scope"]
    if (read["schema_version"] != "untack.query.v1" or read["operation"] != "read"
            or read["response_status"] != "complete" or read["continuation"] is not None
            or read["extraction_status"] != STATUSES[exit_code]
            or read["file_hash"] != file_hash or scope["cells_only"] is not True
            or scope["sheet_id"] != sheet_id or scope["range"] != address):
        raise ValueError("read status or source scope mismatch")
    if read["total_items"] != 1 or len(read["items"]) != 1:
        raise ValueError("expected one complete cell")
    item = read["items"][0]
    source, cell = item["source"], item["data"]
    if (item["kind"] != "cell" or source["file_hash"] != file_hash
            or source["sheet_id"] != sheet_id or source["range"] != address
            or cell["address"] != address):
        raise ValueError("cell citation mismatch")

    formula = cell["formula"]
    actual = cell["stored"]["value"] if formula is None else formula["cache"]["value"]
    kind, value = expected["kind"], expected["value"]
    actual_value = None if actual is None else actual.get("value")
    if (actual is None or actual["type"] != kind or actual_value != value
            or (kind == "number" and any(type(v) not in (int, float) for v in (value, actual_value)))
            or (kind == "boolean" and any(type(v) is not bool for v in (value, actual_value)))):
        raise ValueError(f"expected {kind} {value!r}, got {actual!r}")
    return exit_code == 2


def retrieval_result(passages, ranked, file_hash, sheet_id, addresses):
    missing = set(addresses)
    missing_at_5 = set(addresses)
    first_rank = None
    top_results = []
    for rank, index in enumerate(ranked, 1):
        passage = passages[index]
        matches = set()
        if (passage.file_hash, passage.sheet_id) == (file_hash, sheet_id):
            matches = passage.cells.intersection(addresses)
            missing.difference_update(matches)
            if not missing and first_rank is None:
                first_rank = rank
        if rank <= 5:
            missing_at_5.difference_update(matches)
            top_results.append({
                "passage": index + 1,
                "file_hash": passage.file_hash,
                "sheet_id": passage.sheet_id,
                "sheet_name": passage.sheet_name,
                "matched_addresses": sorted(matches),
            })
        if first_rank is not None and rank >= 5:
            break
    return {
        "rank": first_rank,
        "top1": first_rank == 1,
        "top5": first_rank is not None and first_rank <= 5,
        "missing_addresses_at_5": sorted(missing_at_5),
        "top_results": top_results,
    }


def summarize(results, variants):
    return {
        "questions": len(results),
        **{
            variant: {
                "found": sum(result[variant]["rank"] is not None for result in results),
                "top1": sum(result[variant]["top1"] for result in results),
                "top5": sum(result[variant]["top5"] for result in results),
            }
            for variant in variants
        },
    }


def evaluate(
    binary, manifest_path, *, include_workbook_names=False, chunk_bytes=None,
    compare_separate_fields=False, compare_context=False,
):
    if chunk_bytes is not None and (type(chunk_bytes) is not int or chunk_bytes < 4):
        raise ValueError("--chunk-bytes must be an integer of at least 4")
    binary = binary.resolve()
    binary_hash = digest(binary)
    version, _ = run_untack(binary, "--version", allowed=(0,))
    version = version.strip()
    if not version:
        raise ValueError("untack --version returned no version")

    manifest_bytes = manifest_path.read_bytes()
    manifest = json.loads(manifest_bytes)
    if not isinstance(manifest["workbooks"], dict) or not manifest["workbooks"]:
        raise ValueError("manifest must define at least one workbook")
    if not isinstance(manifest["questions"], list) or not manifest["questions"]:
        raise ValueError("manifest must define at least one question")

    passages_by_workbook = []
    workbooks = {}
    for book, pin in manifest["workbooks"].items():
        path = ROOT / pin["path"]
        file_hash = digest(path)
        if pin["sha256"] != file_hash:
            raise ValueError(f"{book} ({pin['path']}): expected workbook hash {pin['sha256']}, got {file_hash}")
        records, partial = read_passages(binary, path, file_hash, chunk_bytes,
                                         input_args=input_options(pin), compare_context=compare_context)
        passages_by_workbook.append((path.stem, records))
        workbooks[book] = {
            "path": pin["path"],
            "sha256": file_hash,
            "passages": len(records),
            "partial": partial,
        }
        if "input_format" in pin:
            workbooks[book]["input_format"] = pin["input_format"]

    passages = [passage for _, records in passages_by_workbook for passage in records]
    indexes = {
        "text_only": BM25(passage.text for passage in passages),
        "text_and_sheet_name": BM25(f"{passage.text}\n{passage.sheet_name}" for passage in passages),
    }
    if include_workbook_names or compare_separate_fields:
        indexes["text_and_sheet_and_workbook_name"] = BM25(
            f"{passage.text}\n{passage.sheet_name}\n{stem}"
            for stem, records in passages_by_workbook
            for passage in records
        )
    ranking = {"algorithm": "BM25", "k1": K1, "b": B}
    if compare_separate_fields:
        indexes["separate_fields"] = BM25F(
            (passage.text, passage.sheet_name, stem)
            for stem, records in passages_by_workbook
            for passage in records
        )
        ranking["separate_fields"] = {
            "algorithm": "BM25F",
            "weights": {"text": 1, "sheet_name": 1, "workbook_stem": 1},
        }
    if compare_context:
        indexes["context_text"] = BM25(passage.context_text for passage in passages)
    results = []
    by_language = {}
    question_ids = set()
    verified_cells = 0
    for question in manifest["questions"]:
        question_id = question["id"]
        if question_id in question_ids:
            raise ValueError(f"duplicate question ID {question_id}")
        question_ids.add(question_id)
        for field in ("id", "language", "query", "sheet_id"):
            if not isinstance(question[field], str) or not question[field].strip():
                raise ValueError(f"{question_id!r}: missing or invalid {field}")
        targets = question["cells"]
        if not isinstance(targets, dict) or not targets:
            raise ValueError(f"{question_id}: expected at least one target cell")
        workbook = workbooks[question["workbook"]]
        file_hash = workbook["sha256"]
        for address, expected in targets.items():
            if not ADDRESS.fullmatch(address):
                raise ValueError(f"{question_id}: invalid cell address {address}")
            try:
                partial = verify_cell(binary, ROOT / workbook["path"], file_hash, question, address,
                                      expected, input_args=input_options(workbook))
            except (KeyError, TypeError, ValueError) as error:
                raise ValueError(f"{question_id}, {question['sheet_id']} {address}: {error}") from error
            workbook["partial"] |= partial
            verified_cells += 1
        result = {field: question[field] for field in ("id", "language", "query", "workbook", "sheet_id")}
        result["expected_addresses"] = sorted(targets)
        for variant, index in indexes.items():
            result[variant] = retrieval_result(
                passages, index.rank(question["query"]), file_hash, question["sheet_id"], targets,
            )
        results.append(result)
        by_language.setdefault(question["language"], []).append(result)

    if digest(binary) != binary_hash:
        raise ValueError(f"{binary}: binary changed while evaluating")
    return {
        "schema_version": "untack.retrieval_evaluation.v1",
        "binary": {"sha256": binary_hash, "version": version},
        "manifest_sha256": hashlib.sha256(manifest_bytes).hexdigest(),
        "ranking": ranking,
        "workbooks": workbooks,
        "partial_workbooks": sum(workbook["partial"] for workbook in workbooks.values()),
        **({"chunk_bytes": chunk_bytes} if chunk_bytes is not None else {}),
        "passages": len(passages),
        "verified_cells": verified_cells,
        "overall": summarize(results, indexes),
        "by_language": {language: summarize(rows, indexes) for language, rows in by_language.items()},
        "results": results,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True, help="path to a built Untack executable")
    parser.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST, help="question manifest JSON")
    parser.add_argument("--include-workbook-names", action="store_true",
                        help="compare a third index that also includes workbook filename stems")
    parser.add_argument("--compare-separate-fields", action="store_true",
                        help="compare concatenated filename context with separate-field BM25F")
    parser.add_argument("--compare-context", action="store_true",
                        help="also index context_text from --with-context and score the same cited cells")
    parser.add_argument("--chunk-bytes", type=int, help="maximum UTF-8 passage bytes (minimum 4)")
    args = parser.parse_args()
    try:
        result = evaluate(args.binary, args.manifest, include_workbook_names=args.include_workbook_names,
                          chunk_bytes=args.chunk_bytes, compare_separate_fields=args.compare_separate_fields,
                          compare_context=args.compare_context)
    except (KeyError, TypeError, ValueError, OSError, subprocess.SubprocessError) as error:
        parser.exit(1, f"Retrieval evaluation failed: {error}\n")
    print(json.dumps(result, ensure_ascii=True, indent=2))


if __name__ == "__main__":
    main()
