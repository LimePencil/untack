#!/usr/bin/env python3
"""Inventory rare legacy-record candidates without executing workbook code.

This is a bounded discovery tool, not a validator or a production-model oracle.
It inspects physical records, not effective formulas or table ownership.
CFB input requires olefile; raw BIFF input and public tests use the standard library.
"""
from __future__ import annotations

import argparse
from collections import Counter
from dataclasses import asdict, dataclass
import hashlib
import io
import json
from pathlib import Path
import struct
import sys

ROOT = Path(__file__).resolve().parents[1]
CFB_MAGIC = bytes.fromhex("d0cf11e0a1b11ae1")
BOFS = {0x0009, 0x0209, 0x0409, 0x0809}
TABLE_RECORDS = {
    0xb005: "definition", 0xb00b: "column",
    0xb00d: "finalizer", 0xb00a: "reference",
}


@dataclass(frozen=True)
class Limits:
    max_input_bytes: int = 64 * 1024 * 1024
    max_stream_bytes: int = 64 * 1024 * 1024
    max_records: int = 1_000_000
    max_depth: int = 64
    max_samples: int = 128
    max_files: int = 4096
    max_manifest_bytes: int = 4 * 1024 * 1024
    max_output_bytes: int = 64 * 1024 * 1024

    def __post_init__(self):
        if any(type(value) is not int or value <= 0 for value in asdict(self).values()):
            raise ValueError("all limits must be positive integers")


class ScanError(ValueError):
    """Malformed structure or an exhausted bound; never an absence result."""


class NotScanned(ValueError):
    def __init__(self, status, reason):
        super().__init__(reason)
        self.status = status


def digest(data):
    return hashlib.sha256(data).hexdigest()


def bounded_read(path, maximum):
    with Path(path).open("rb") as stream:
        if Path(path).stat().st_size > maximum:
            raise ScanError("input byte limit exceeded")
        data = stream.read(maximum + 1)
    if len(data) > maximum:
        raise ScanError("input byte limit exceeded")
    return data


def dialect(kind, payload):
    if kind not in BOFS or len(payload) < 4:
        raise ScanError("missing or truncated BOF")
    if kind != 0x0809:
        return {0x0009: "biff2", 0x0209: "biff3", 0x0409: "biff4"}[kind]
    version = struct.unpack_from("<H", payload)[0]
    known = {0x0200: "biff2", 0x0300: "biff3", 0x0400: "biff4",
             0: "biff5", 0x0500: "biff5", 0x0580: "biff5_mac",
             0x0600: "biff8", 0x1001: "cell8"}
    if version not in known:
        raise NotScanned("unsupported", f"unrecognized BOF version 0x{version:04x}")
    return known[version]


def records(data, limits):
    if len(data) > limits.max_stream_bytes:
        raise ScanError("stream byte limit exceeded")
    if len(data) < 8:
        raise ScanError("missing or truncated BOF")
    first_kind, first_length = struct.unpack_from("<HH", data)
    first_header = 6 if first_kind == 0x0809 and first_length & 0x8000 else 4
    initial = dialect(first_kind, data[first_header:first_header + 4])
    native = initial == "cell8"
    if first_header == 6 and not native:
        raise ScanError("extended initial BOF requires native Cell8")
    at = count = 0
    view = memoryview(data)
    while at < len(data):
        if count == limits.max_records:
            raise ScanError("record limit exceeded")
        if len(data) - at < 4:
            raise ScanError(f"truncated record header at {at}")
        kind, length = struct.unpack_from("<HH", data, at)
        header = 4
        if native and length & 0x8000:
            if len(data) - at < 6:
                raise ScanError(f"truncated extended header at {at}")
            length = (length & 0x7fff) | (struct.unpack_from("<H", data, at + 4)[0] << 15)
            header = 6
        end = at + header + length
        if end > len(data):
            raise ScanError(f"truncated record 0x{kind:04x} at {at}")
        yield at, kind, view[at + header:end]
        count += 1
        at = end


def workbook_stream(raw, limits):
    if raw.startswith(CFB_MAGIC):
        try:
            import olefile
        except ImportError as error:
            raise ScanError("CFB input requires scripts/requirements-research.txt") from error
        try:
            with olefile.OleFileIO(io.BytesIO(raw)) as container:
                # A same-named storage is not a workbook candidate and must not
                # hide the other root stream or reach get_size(), which rejects it.
                names = [name for name in ("Workbook", "Book")
                         if container.exists(name)
                         and container.get_type(name) == olefile.STGTY_STREAM]
                if len(names) > 1:
                    raise ScanError("ambiguous Workbook and Book streams")
                if not names:
                    raise NotScanned("unsupported", "no Workbook or Book stream")
                name = names[0]
                size = container.get_size(name)
                if size > limits.max_stream_bytes:
                    raise ScanError("stream byte limit exceeded")
                with container.openstream(name) as stream:
                    data = stream.read(limits.max_stream_bytes + 1)
                if len(data) != size:
                    raise ScanError("workbook stream size mismatch")
                return name, data
        except RecursionError as error:
            raise ScanError("CFB structure exceeds parser recursion limit") from error
    if len(raw) >= 2 and struct.unpack_from("<H", raw)[0] in BOFS:
        return "raw", raw
    raise NotScanned("unsupported", "not a recognized raw BIFF or CFB workbook")


def column_flags(payload):
    """Locate the flag after six words and six length-prefixed UTF-16 strings.

    Null strings consume only their length word. Text is not decoded or retained;
    this locates a candidate flag and does not validate the table or its formulas.
    """
    at = 24
    for _ in range(6):
        if at + 4 > len(payload):
            raise ScanError("truncated native table column string length")
        length = struct.unpack_from("<I", payload, at)[0]
        at += 4
        if length != 0xffffffff:
            at += length * 2
            if at > len(payload):
                raise ScanError("truncated native table column string")
    if at >= len(payload):
        raise ScanError("missing native table column flags")
    return at, payload[at]


def scan_stream(data, limits=Limits()):
    counts = Counter()
    physical = Counter()
    samples = []
    total_samples = 0
    stack = []
    # Only physical formula source rows are indexed. Repetition is never expanded.
    formula_rows = {}
    repeats = []
    initial = None

    def observe(kind, offset, scope, **details):
        nonlocal total_samples
        counts[kind] += 1
        total_samples += 1
        if len(samples) < limits.max_samples:
            samples.append({"kind": kind, "record_offset": offset,
                            "substream_bof_offset": scope, **details})

    for offset, kind, payload in records(data, limits):
        physical[f"{kind:04x}"] += 1
        counts["records"] += 1
        if kind in BOFS:
            current = dialect(kind, payload)
            initial = initial or current
            if len(stack) == limits.max_depth:
                raise ScanError("substream depth limit exceeded")
            subtype = struct.unpack_from("<H", payload, 2)[0]
            stack.append((offset, current, subtype))
            counts["substreams"] += 1
            continue
        if not stack:
            raise ScanError(f"record outside a BOF/EOF substream at {offset}")
        scope, current, subtype = stack[-1]
        if kind == 0x000a:
            if payload:
                raise ScanError(f"nonempty EOF at {offset}")
            stack.pop()
            continue
        if kind == 0x002f:
            # Encrypted payloads are not scanned, even when their headers look valid.
            raise NotScanned("locked", f"FILEPASS at {offset}; contents not scanned")
        if current != "cell8":
            continue
        if kind in TABLE_RECORDS:
            expected_scope = 0x0010 if kind == 0xb00a else 0x0005
            if subtype != expected_scope:
                observe("native_table_unexpected_scope", offset, scope,
                        record_id=f"{kind:04x}", subtype=subtype)
                continue
            counts["native_table_" + TABLE_RECORDS[kind]] += 1
            if kind == 0xb00b:
                at, flags = column_flags(payload)
                if flags:
                    observe("native_table_formula_flags", offset, scope, flags=flags,
                            flag_payload_offset=at, tail_bytes=len(payload) - at - 1)
            continue
        if kind in (0xb008, 0xb009):
            # Keep scope explicit; the candidate is not a filter-to-table association.
            observe("native_filter_criteria_record", offset, scope,
                    record_id=f"{kind:04x}", subtype=subtype,
                    payload_bytes=len(payload), payload_sha256=digest(payload))
        if subtype != 0x0010:
            continue
        if kind == 0x0006:
            if len(payload) < 24:
                raise ScanError("truncated native FORMULA header")
            row, column = struct.unpack_from("<IH", payload)
            tokens = struct.unpack_from("<H", payload, 22)[0]
            if row >= 1048576 or column >= 16384 or 24 + tokens > len(payload):
                raise ScanError("invalid native FORMULA bounds")
            counts["native_physical_formulas"] += 1
            entry = formula_rows.setdefault((scope, row), [offset, 0])
            entry[1] += 1
        elif kind == 0xb002:
            if len(payload) != 8:
                raise ScanError("invalid native repetition length")
            first, last = struct.unpack("<II", payload)
            if not first <= last < 1048576:
                raise ScanError("invalid native repetition bounds")
            counts["native_repetition_records"] += 1
            repeats.append((offset, scope, first, last))
    if stack:
        raise ScanError("missing substream EOF")

    for offset, scope, first, last in repeats:
        source = formula_rows.get((scope, first))
        if source and first < last:
            observe("repeat_source_physical_formula", offset, scope,
                    first_row_zero_based=first, last_row_zero_based=last,
                    physical_formula_count=source[1], example_formula_offset=source[0],
                    example_precedes_repeat=source[0] < offset)

    return {"dialect": initial, "counts": dict(sorted(counts.items())),
            "record_counts": dict(sorted(physical.items())), "samples": samples,
            "sample_count": total_samples, "samples_truncated": total_samples > len(samples)}


def scan_file(path, expected_sha256=None, limits=Limits()):
    result = {"path": str(path)}
    try:
        raw = bounded_read(path, limits.max_input_bytes)
        result["sha256"] = digest(raw)
        if expected_sha256 is not None and result["sha256"] != expected_sha256:
            raise ScanError("source SHA-256 mismatch")
        stream_name, data = workbook_stream(raw, limits)
        result.update(stream=stream_name, stream_sha256=digest(data), stream_bytes=len(data))
        result.update(scan_stream(data, limits))
        result["status"] = "scanned"
    except NotScanned as error:
        result.update(status=error.status, reason=str(error))
    except (ValueError, OSError, struct.error) as error:
        result.update(status="error", reason=str(error))
    return result


def manifest_entries(path, limits):
    data = bounded_read(path, limits.max_manifest_bytes)
    manifest = json.loads(data)
    files = manifest.get("files") if isinstance(manifest, dict) else None
    if not isinstance(files, list) or not 0 < len(files) <= limits.max_files:
        raise ScanError("manifest must have a nonempty bounded files list")
    for entry in files:
        if not isinstance(entry, dict) or not isinstance(entry.get("path"), str):
            raise ScanError("manifest entry requires a path")
        value = entry.get("sha256")
        if (not isinstance(value, str) or len(value) != 64
                or any(c not in "0123456789abcdef" for c in value)):
            raise ScanError("manifest entry requires a lowercase SHA-256")
    return files, digest(data)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", type=Path, nargs="*")
    parser.add_argument("--manifest", type=Path,
                        help="Hash-pinned files list; relative paths resolve from repository root.")
    for name, default in asdict(Limits()).items():
        parser.add_argument("--" + name.replace("_", "-"), type=int, default=default)
    args = parser.parse_args(argv)
    try:
        limits = Limits(**{name: getattr(args, name) for name in asdict(Limits())})
        if bool(args.manifest) == bool(args.paths):
            raise ScanError("supply paths or --manifest, exclusively")
        manifest_hash = None
        if args.manifest:
            entries, manifest_hash = manifest_entries(args.manifest, limits)
            entries = [{**e, "path": ROOT / e["path"]} for e in entries]
        else:
            if len(args.paths) > limits.max_files:
                raise ScanError("file limit exceeded")
            entries = [{"path": path} for path in args.paths]
        statuses = Counter()
        source_totals = Counter()
        stream_totals = Counter()
        scanned_sources = set()
        scanned_streams = set()
        written = 0

        def emit(value):
            nonlocal written
            line = json.dumps(value, ensure_ascii=True, sort_keys=True) + "\n"
            written += len(line.encode("utf-8"))
            if written > limits.max_output_bytes:
                raise ScanError("output byte limit exceeded; no complete summary written")
            sys.stdout.write(line)

        for entry in entries:
            result = scan_file(entry["path"], entry.get("sha256"), limits)
            statuses[result["status"]] += 1
            if result["status"] == "scanned":
                source_sha = result["sha256"]
                stream_sha = result["stream_sha256"]
                result["duplicate_scanned_source"] = source_sha in scanned_sources
                if source_sha not in scanned_sources:
                    source_totals.update(result["counts"])
                    scanned_sources.add(source_sha)
                if stream_sha not in scanned_streams:
                    stream_totals.update(result["counts"])
                    scanned_streams.add(stream_sha)
            emit({"type": "file", **result})
        emit({"type": "summary", "schema": "untack.legacy-witness-inventory.v1",
              "manifest_sha256": manifest_hash, "limits": asdict(limits),
              "scanner_sha256": digest(Path(__file__).read_bytes()),
              "statuses": dict(statuses), "unique_scanned_sources": len(scanned_sources),
              "unique_source_counts": dict(sorted(source_totals.items())),
              "unique_scanned_streams": len(scanned_streams),
              "unique_stream_counts": dict(sorted(stream_totals.items())),
              "scope": "Reports physical table, filter, and repetition candidates. "
                       "Candidate records require validation, and repetition stays in its stored form. "
                       "Absence evidence requires a successful scan."})
        return int(bool(statuses["error"]))
    except (ValueError, OSError) as error:
        print(str(error), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
