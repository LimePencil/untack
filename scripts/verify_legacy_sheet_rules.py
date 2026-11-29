#!/usr/bin/env python3
"""Independent, read-only BIFF8 data-validation source-byte comparison (requires olefile).

Reads Microsoft MS-XLS DVal/Dv fields with Python struct, without
importing production code or taking expected values from extracted JSON.
Formula bytes remain inert; no office application is executed.
"""
from __future__ import annotations
import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess

RULES = {0x1B2, 0x1BE}
U16 = lambda b, p=0: struct.unpack_from('<H', b, p)[0]
U32 = lambda b, p=0: struct.unpack_from('<I', b, p)[0]


def records(data):
    pos = 0
    while pos + 4 <= len(data):
        kind, size = struct.unpack_from('<HH', data, pos)
        if kind == 0 and not any(data[pos:]):
            return
        assert pos + 4 + size <= len(data), ('record bounds', pos)
        yield pos, kind, data[pos + 4:pos + 4 + size]
        pos += size + 4


def text(data, pos, short=False):
    count = data[pos] if short else U16(data, pos)
    pos += 1 if short else 2
    wide = bool(data[pos] & 1)
    pos += 1
    end = pos + count * (2 if wide else 1)
    assert end <= len(data), 'string bounds'
    return data[pos:end].decode('utf-16le' if wide else 'latin1'), end


def address(row, col):
    letters = ''
    while col >= 0:
        col, digit = divmod(col, 26)
        letters = chr(65 + digit) + letters
        col -= 1
    return letters + str(row + 1)


def cell_range(data, pos):
    r1, r2, c1, c2 = struct.unpack_from('<HHHH', data, pos)
    assert r1 <= r2 and c1 <= c2 < 256
    a, z = address(r1, c1), address(r2, c2)
    return a if a == z else a + ':' + z


def ranges(data, pos):
    count = U16(data, pos)
    assert pos + 2 + 8 * count == len(data)
    return [cell_range(data, pos + 2 + n * 8) for n in range(count)]


def source(path):
    import olefile
    with olefile.OleFileIO(path) as file:
        stream_name = 'Workbook' if file.exists('Workbook') else 'Book'
        stream = file.openstream(stream_name).read()
    assert U16(stream, 4) == 0x600, 'BIFF8 source required'
    physical = list(records(stream))
    sheets = []
    for _, kind, data in physical:
        if kind == 0x85 and data[5] == 0:
            name, _ = text(data, 6, True)
            sheets.append({'offset': U32(data), 'name': name, 'dv': [], 'dval': []})
    for sheet in sheets:
        nesting = 0
        for offset, kind, data in physical:
            if offset <= sheet['offset']:
                continue
            if kind == 0x809:
                nesting += 1
            if kind == 0xA:
                if nesting:
                    nesting -= 1
                    continue
                break
            if nesting or kind not in RULES:
                continue
            evidence = {'offset': offset, 'record_id': kind, 'raw_hex': stream[offset:offset + 4 + len(data)].hex(), 'stream': stream_name}
            if kind == 0x1B2:
                sheet['dval'].append({'count': U32(data, 14), 'x': U32(data, 2), 'y': U32(data, 6), 'source': evidence})
            else:
                pos = 4
                strings = []
                for _ in range(4):
                    value, pos = text(data, pos)
                    strings.append(value)
                formulas = []
                for _ in range(2):
                    count = U16(data, pos)
                    pos += 4
                    formulas.append(data[pos:pos + count].hex())
                    pos += count
                sheet['dv'].append({'flags': U32(data), 'strings': strings, 'formulas': formulas, 'ranges': ranges(data, pos), 'source': evidence})
    return sheets


def assert_evidence(expected, actual):
    for key, value in expected.items():
        assert actual[key] == value, ('source evidence', key, value, actual[key])


def compare(expected, actual):
    counts = {'validation_collections': 0, 'validation_rules': 0, 'binary_formula_streams': 0}
    for sheet in expected:
        matches = [s for s in actual['sheets'] if s['name'] == sheet['name']]
        assert len(matches) == 1, ('sheet identity', sheet['name'])
        extracted = matches[0]
        if sheet['dval']:
            assert len(sheet['dval']) == 1
            header = sheet['dval'][0]
            decoded = extracted['data_validations']
            assert decoded['declared_count'] == header['count'] == len(sheet['dv'])
            assert decoded['x_window'] == header['x'] and decoded['y_window'] == header['y']
            assert_evidence(header['source'], decoded['binary_source'])
            counts['validation_collections'] += 1
            assert len(decoded['rules']) == len(sheet['dv'])
            for rule, got in zip(sheet['dv'], decoded['rules']):
                assert got['references']['ranges'] == rule['ranges']
                flags = rule['flags']
                assert got['attributes']['biff_flags'] == f"0x{flags:08x}"
                validation_types = ['none', 'whole', 'decimal', 'list', 'date', 'time', 'textLength', 'custom']
                kind = flags & 15
                assert got['validation_type'] == (validation_types[kind] if kind < 8 else None)
                operators = ['between', 'notBetween', 'equal', 'notEqual', 'greaterThan', 'lessThan', 'greaterThanOrEqual', 'lessThanOrEqual']
                operator = (flags >> 20) & 15
                assert got['operator'] == (operators[operator] if kind not in (0, 3, 7) and operator < 8 else None)
                assert got['allow_blank'] == bool(flags & 0x100)
                assert got['show_drop_down'] == (bool(flags & 0x200) if kind == 3 else None)
                assert got['show_input_message'] == bool(flags & 0x40000)
                assert got['show_error_message'] == bool(flags & 0x80000)
                errors = ['stop', 'warning', 'information']
                error = (flags >> 4) & 7
                assert got['error_style'] == (errors[error] if error < 3 else None)
                ime = {0: 'noControl', 1: 'on', 2: 'off', 4: 'hiragana', 5: 'fullKatakana', 6: 'halfKatakana', 7: 'fullAlpha', 8: 'halfAlpha', 9: 'fullHangul', 10: 'halfHangul'}
                assert got['ime_mode'] == ime.get((flags >> 10) & 255)
                assert [got[k] for k in ['prompt_title', 'error_title', 'prompt', 'error']] == rule['strings']
                assert [got[k]['token_bytes_hex'] for k in ['binary_formula1', 'binary_formula2']] == rule['formulas']
                assert_evidence(rule['source'], got['binary_source'])
                for key in ['binary_formula1', 'binary_formula2']:
                    assert_evidence(rule['source'], got[key]['source_record'])
                counts['validation_rules'] += 1
                counts['binary_formula_streams'] += 2
        else:
            assert not extracted.get('data_validations')
    return counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--source-dir', required=True, type=Path)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--max-output-bytes', type=int, default=8388608)
    parser.add_argument('--limits', type=Path)
    args = parser.parse_args()
    binary_hash = hashlib.sha256(args.binary.read_bytes()).hexdigest()
    report = {'binary_sha256': binary_hash, 'inputs': [], 'totals': {}}
    for path in sorted(args.source_dir.glob('*.xls')):
        try:
            expected = source(path)
        except Exception:
            continue  # only BIFF8 workbook streams are in this comparison scope
        if not any(s['cf'] or s['dval'] or s['dv'] for s in expected):
            continue
        row = {'path': str(path), 'sha256': hashlib.sha256(path.read_bytes()).hexdigest()}
        try:
            command = [str(args.binary.resolve()), 'extract', str(path), '--format', 'json', '--max-output-bytes', str(args.max_output_bytes)]
            if args.limits:
                command.extend(['--limits', str(args.limits)])
            result = subprocess.run(command, capture_output=True, timeout=60)
            row['exit_code'] = result.returncode
            assert result.returncode in [0, 2], result.stderr.decode(errors='replace')
            actual = json.loads(result.stdout)
            assert actual['source']['sha256'] == row['sha256']
            row['comparison'] = compare(expected, actual)
            for key, count in row['comparison'].items():
                report['totals'][key] = report['totals'].get(key, 0) + count
            row['passed'] = True
        except Exception as exc:
            row.update(passed=False, error=str(exc))
        report['inputs'].append(row)
    assert hashlib.sha256(args.binary.read_bytes()).hexdigest() == binary_hash, 'binary changed during comparison'
    report['passed'] = bool(report['inputs']) and all(row['passed'] for row in report['inputs'])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + '\n')
    print(json.dumps({'inputs': len(report['inputs']), 'passed': sum(row['passed'] for row in report['inputs']), 'totals': report['totals']}))
    return 0 if report['passed'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
