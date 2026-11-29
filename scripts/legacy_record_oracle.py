#!/usr/bin/env python3
"""Read-only, bounded research decoder. Not a production parser.

Requires olefile. This deliberately separate decoder reads source records without
importing production parser code or deriving expectations from its JSON output.
Unknown record counts and formula token bytes are preserved as evidence.
Unsupported CONTINUE chains and alternate cell records fail closed. No calculation, macro execution or CFB writes.
"""
from __future__ import annotations
from collections import Counter
from pathlib import Path
import hashlib
import json
import struct

ROOT = Path(__file__).resolve().parents[1]


def u16(b, p=0): return struct.unpack_from("<H", b, p)[0]
def u32(b, p=0): return struct.unpack_from("<I", b, p)[0]


def bof_version(data):
    if len(data) < 6 or u16(data) != 0x0809:
        raise AssertionError("missing BOF")
    if not u16(data, 2) & 0x8000:
        return u16(data, 4)
    if len(data) < 8 or u16(data, 6) != 0x1001:
        raise AssertionError("extended initial BOF requires Cell8")
    return 0x1001


def records(data):
    cell8 = bof_version(data) == 0x1001
    pos = 0
    while pos < len(data):
        if pos + 4 > len(data):
            raise AssertionError(("short record header", pos))
        kind, size = struct.unpack_from("<HH", data, pos)
        header = 4
        if cell8 and size & 0x8000:
            if pos + 6 > len(data):
                raise AssertionError(("short extended record header", pos))
            size = (size & 0x7fff) | (u16(data, pos + 4) << 15)
            header = 6
        if pos + header + size > len(data):
            raise AssertionError(("short record", pos, kind, size))
        yield pos, kind, data[pos + header:pos + header + size]
        pos += header + size
    if pos != len(data):
        raise AssertionError


def string(b, start=0, cell8=False, short=False, rich=False):
    """No CONTINUE support here: reject instead of guessing."""
    size = b[start] if short else u16(b, start)
    pos = start + (1 if short else 2)
    flags = b[pos]
    pos += 1
    runs = u16(b, pos) if rich and not cell8 and flags & 8 else 0
    pos += 2 if rich and not cell8 and flags & 8 else 0
    ext = u32(b, pos) if rich and not cell8 and flags & 4 else 0
    pos += 4 if rich and not cell8 and flags & 4 else 0
    wide = cell8 or bool(flags & 1)
    end = pos + size * (2 if wide else 1)
    if end + runs * 4 + ext > len(b):
        raise AssertionError(("string bounds", start, size, flags, len(b)))
    value = b[pos:end].decode("utf-16le" if wide else "latin1")
    end += runs * 4 + ext
    if rich and cell8 and flags & 1:
        runs = u16(b, end)
        end += 2 + runs * 4
    if rich and cell8 and flags & 4:
        ext = u32(b, end)
        end += 4 + ext
    if end > len(b):
        raise AssertionError
    return value, end


def rk(b, pos):
    bits = u32(b, pos)
    if bits & 2:
        number = struct.unpack("<i", struct.pack("<I", bits))[0] >> 2
    else:
        number = struct.unpack("<d", struct.pack("<II", 0, bits & 0xfffffffc))[0]
    return number / 100 if bits & 1 else number


ERRORS = {0: "#NULL!", 7: "#DIV/0!", 15: "#VALUE!", 23: "#REF!", 29: "#NAME?", 36: "#NUM!", 42: "#N/A", 43: "#GETTING_DATA"}


def cache(data):
    if data[6:8] != b"\xff\xff":
        return "number", struct.unpack("<d", data)[0]
    if data[0] == 0: return "pending_string", None
    if data[0] == 1: return "bool", bool(data[2])
    if data[0] == 2: return "error", ERRORS.get(data[2], f"unknown_error_{data[2]}")
    if data[0] == 3: return "empty_string", ""
    raise AssertionError(("unknown formula cache tag", data.hex()))


def repeat_native_row(sheet, payload, offset, active_row):
    """Expand an active Cell8 CRow interval and return the current source row."""
    if len(payload) != 8:
        raise AssertionError("row repetition length")
    first, last = struct.unpack("<II", payload)
    if not first <= last < 1048576:
        raise AssertionError("row repetition range")
    if first == last:
        return active_row
    for collection in ("cells", "blanks"):
        if any(first + 1 < c["row"] <= last + 1 for c in sheet[collection]):
            raise AssertionError("row repetition overlaps stored cells")
    if first != active_row:
        return active_row
    for collection in ("cells", "blanks"):
        records = sheet[collection]
        source = [c for c in records if c["row"] == first + 1]
        if len(records) + len(source) * (last - first) > 3_000_000:
            raise AssertionError("oracle row expansion limit")
        for row in range(first + 2, last + 2):
            records.extend({**cell, "row": row, "repeat_source_row": first + 1,
                            "repeat_record_offset": offset} for cell in source)
    return last


def analyze(path):
    import olefile
    with olefile.OleFileIO(path) as cfb:
        data = cfb.openstream("Workbook").read()
    all_records = list(records(data))
    version = u16(all_records[0][2])
    if version not in (0x0600, 0x1001):
        raise AssertionError(hex(version))
    cell8 = version == 0x1001
    row_width = 4 if cell8 else 2
    head_size = row_width + 4
    census = Counter(kind for _, kind, _ in all_records)
    if census[0x003c]:
        raise AssertionError("CONTINUE not implemented by research oracle")
    for kind in (0x0002, 0x0003, 0x0004, 0x0005, 0x0204, 0x00d6):
        if census[kind]:
            raise AssertionError(f"cell record {kind:04x} not implemented by oracle")
    strings = []
    names = []
    formats = []
    xfs = []
    for pos, kind, b in all_records:
        if kind == 0x85:
            name, end = string(b, 6, cell8=cell8, short=True)
            if end != len(b):
                raise AssertionError
            names.append({"name": name, "offset": u32(b), "visibility": b[4], "type": b[5]})
        elif kind == 0xfc:
            total, unique = struct.unpack_from("<II", b)
            p = 8
            for i in range(unique):
                value, p = string(b, p, cell8=cell8, rich=True)
                strings.append(value)
            if p != len(b):
                raise AssertionError(("sst trailing", p, len(b)))
        elif kind == 0x41e:
            value, end = string(b, 2, cell8=cell8)
            if end != len(b):
                raise AssertionError
            formats.append({"id": u16(b), "code": value})
        elif kind == 0xe0:
            xfs.append({"font": u16(b), "format": u16(b, 2), "payload_hex": b.hex()})
    sheets = []
    for si, name in enumerate(names):
        begin = name["offset"]
        if u16(data, begin) != 0x809:
            raise AssertionError
        sheet = {**name, "cells": [], "blanks": [], "merges": [], "unknown_record_counts": {}}
        unknown = Counter()
        pending = None
        active_row = None
        for pos, kind, b in all_records:
            if pos < begin: continue
            if kind == 0xa: break
            if kind in (0xfd, 0x203, 0x27e, 0x205, 0x201, 0x6):
                row = u32(b) if cell8 else u16(b)
                col, xf = struct.unpack_from("<HH", b, row_width)
                if row >= (1048576 if cell8 else 65536):
                    raise AssertionError((row, kind))
                if col >= (16384 if cell8 else 256):
                    raise AssertionError((col, kind))
                active_row = row
                cell = {"row": row + 1, "column": col + 1, "xf": xf, "record": f"{kind:04x}", "offset": pos}
                if kind == 0xfd:
                    if len(b) != head_size + 4:
                        raise AssertionError
                    idx = u32(b, head_size)
                    if idx >= len(strings):
                        raise AssertionError
                    cell.update(kind="text", value=strings[idx], sst_index=idx)
                elif kind == 0x203:
                    if len(b) != head_size + 8:
                        raise AssertionError
                    cell.update(kind="number", value=struct.unpack_from("<d", b, head_size)[0])
                elif kind == 0x27e:
                    if len(b) != head_size + 4:
                        raise AssertionError
                    cell.update(kind="number", value=rk(b, head_size))
                elif kind == 0x205:
                    if len(b) != head_size + 2:
                        raise AssertionError
                    cell.update(kind="error" if b[head_size + 1] else "bool", value=ERRORS.get(b[head_size]) if b[head_size + 1] else bool(b[head_size]))
                elif kind == 0x201:
                    if len(b) != head_size:
                        raise AssertionError
                    sheet["blanks"].append(cell)
                    continue
                else:
                    if len(b) < head_size + 16:
                        raise AssertionError
                    typ, value = cache(b[head_size:head_size + 8])
                    tokens_len = u16(b, head_size + 14)
                    if head_size + 16 + tokens_len > len(b):
                        raise AssertionError
                    cell.update(kind=typ, value=value, formula=True, flags=u16(b, head_size + 8), tokens_hex=b[head_size + 16:head_size + 16 + tokens_len].hex(), extra_hex=b[head_size + 16 + tokens_len:].hex())
                    if typ == "pending_string": pending = cell
                sheet["cells"].append(cell)
            elif kind in (0xbd, 0xbe):
                row = u32(b) if cell8 else u16(b)
                first, last = u16(b, row_width), u16(b, len(b) - 2)
                size = 6 if kind == 0xbd else 2
                if first > last:
                    raise AssertionError
                if len(b) != row_width + 4 + size * (last - first + 1):
                    raise AssertionError((kind, len(b), row, first, last))
                active_row = row
                for ci, col in enumerate(range(first, last + 1)):
                    p = row_width + 2 + ci * size
                    cell = {"row": row + 1, "column": col + 1, "xf": u16(b, p), "record": f"{kind:04x}", "offset": pos}
                    if kind == 0xbd:
                        cell.update(kind="number", value=rk(b, p + 2))
                        sheet["cells"].append(cell)
                    else: sheet["blanks"].append(cell)
            elif kind == 0x207:
                if pending is None:
                    raise AssertionError("orphan STRING")
                value, end = string(b, cell8=cell8)
                if end != len(b):
                    raise AssertionError
                pending.update(kind="text", value=value)
                pending = None
            elif kind == 0xe5:
                count = u16(b)
                size = 12 if cell8 else 8
                if len(b) != 2 + count * size:
                    raise AssertionError
                for n in range(count):
                    p = 2 + n * size
                    rf, rl, cf, cl = struct.unpack_from("<IIHH" if cell8 else "<HHHH", b, p)
                    sheet["merges"].append([rf + 1, cf + 1, rl + 1, cl + 1])
            elif kind == 0x200:
                if len(b) != 14:
                    raise AssertionError
                sheet["dimensions_raw"] = list(struct.unpack_from("<IIHHH", b))
            elif kind == 0x208 and cell8:
                if len(b) < 18 or u32(b) >= 1048576:
                    raise AssertionError("Cell8 ROW record bounds")
                active_row = u32(b)
            elif kind == 0xb002 and cell8:
                active_row = repeat_native_row(sheet, b, pos, active_row)
            elif kind >= 0xa000:
                unknown[f"{kind:04x}"] += 1
        if pending is not None:
            raise AssertionError("unresolved STRING cache")
        sheet["cells"].sort(key=lambda c: (c["row"], c["column"]))
        sheet["unknown_record_counts"] = dict(unknown)
        sheet["populated"] = len(sheet["cells"])
        sheet["formula_count"] = sum(bool(c.get("formula")) for c in sheet["cells"])
        sheet["coordinate_sha256"] = hashlib.sha256("".join(f'{c["row"]},{c["column"]}\n' for c in sheet["cells"]).encode()).hexdigest()
        sheets.append(sheet)
    return {"original": str(path), "sha256": hashlib.sha256(path.read_bytes()).hexdigest(), "stream_size": len(data), "version": f"{version:04x}", "record_count": len(all_records), "record_counts": dict((f"{k:04x}", v) for k, v in sorted(census.items())), "sst_unique": len(strings), "formats": formats, "xfs": xfs, "sheets": sheets}

