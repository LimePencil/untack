#!/usr/bin/env python3
"""Independent original-byte oracle for BIFF8 and native Cell8 data validation.

Uses only olefile, Python struct, and the reviewed MS-XLS/Cell8 record layouts.
Never executes formulas or an office application.
"""
from __future__ import annotations
import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess

U16 = lambda b, p=0: struct.unpack_from('<H', b, p)[0]
U32 = lambda b, p=0: struct.unpack_from('<I', b, p)[0]
KINDS = {0x1B2, 0x1BE}


def physical(stream, native):
    at = 0
    while at + 4 <= len(stream):
        kind, count = struct.unpack_from('<HH', stream, at)
        if kind == 0 and not any(stream[at:]):
            return
        header = 4
        if native and count & 0x8000:
            count = (count & 0x7fff) | (U16(stream, at + 4) << 15)
            header = 6
        assert at + header + count <= len(stream)
        yield at, kind, stream[at + header:at + header + count], stream[at:at + header + count]
        at += header + count


def address(row, col):
    letters = ''
    while col >= 0:
        col, digit = divmod(col, 26)
        letters = chr(65 + digit) + letters
        col -= 1
    return letters + str(row + 1)


def rectangle(data, pos, native):
    r1, r2, c1, c2 = struct.unpack_from('<IIHH' if native else '<HHHH', data, pos)
    a, z = address(r1, c1), address(r2, c2)
    return a if a == z else a + ':' + z


def ranges(data, at, native):
    count, width = U16(data, at), 12 if native else 8
    assert at + 2 + count * width == len(data)
    return [rectangle(data, at + 2 + width * n, native) for n in range(count)]


def text(data, at, native):
    count = U16(data, at)
    at += 2
    wide = native or data[at] & 1
    at += 1  # Native strings retain the flag byte but always store UTF-16.
    end = at + count * (2 if wide else 1)
    return data[at:end].decode('utf-16le' if wide else 'latin1'), end


def compare(path, binary, output, limits):
    import olefile
    native = path.suffix.lower() == '.cell'
    with olefile.OleFileIO(path) as file:
        stream_name = 'Workbook' if file.exists('Workbook') else 'Book'
        stream = file.openstream(stream_name).read()
    wanted = {at:(kind, data, raw) for at, kind, data, raw in physical(stream, native) if kind in KINDS}
    command = [str(binary.resolve()), 'extract', str(path), '--format', 'json', '--max-output-bytes', '268435456', '--limits', str(limits)]
    run = subprocess.run(command, capture_output=True, timeout=180)
    assert run.returncode in (0, 2), run.stderr.decode(errors='replace')
    actual = json.loads(run.stdout)
    sha = hashlib.sha256(path.read_bytes()).hexdigest()
    assert actual['source']['sha256'] == sha
    headers, dvs = {}, {}
    errors = []
    for sheet in actual['sheets']:
        if sheet.get('data_validations'):
            header = sheet['data_validations']
            headers[header['binary_source']['offset']] = header
            for rule in header['rules']: dvs[rule['binary_source']['offset']] = rule
    counts = {}
    for at, (kind, data, raw) in wanted.items():
        counts[f'0x{kind:04x}'] = counts.get(f'0x{kind:04x}', 0) + 1
        got = headers[at] if kind == 0x1B2 else dvs[at]
        source = got['binary_source']
        assert (source['record_id'], source['stream'], source['raw_hex']) == (kind, stream_name, raw.hex())
        if kind == 0x1B2:
            assert got['declared_count'] == U32(data, 14)
        elif kind == 0x1BE:
            pos, strings = 4, []
            for _ in range(4):
                value, pos = text(data, pos, native)
                strings.append(value)
            assert [got[key] for key in ('prompt_title','error_title','prompt','error')] == strings
            for key in ('binary_formula1','binary_formula2'):
                count = U16(data, pos)
                pos += 4
                assert got[key]['token_bytes_hex'] == data[pos:pos + count].hex()
                pos += count
            assert got['references']['ranges'] == ranges(data, pos, native)
    output.write_text(json.dumps(actual, ensure_ascii=False), encoding='utf8')
    return {'path':str(path),'sha256':sha,'native':native,'source_record_counts':counts,'preserved_opaque_structures':errors,'exit_code':run.returncode}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', required=True, type=Path)
    p.add_argument('--output-dir', required=True, type=Path)
    p.add_argument('--include-base-regression', action='store_true', help='also compare every original from the previously accepted BIFF8 base-rule corpus')
    args = p.parse_args()
    root = Path('data/older-extensions-20261019/legacy-rules')
    paths = [Path('data/legacy-completion-20261019/strings/poi-corpus') / row['file'] for row in json.loads((root/'census.json').read_text())]
    paths.extend(Path(row['path']) for row in json.loads((root/'cell8-census.json').read_text()))
    if args.include_base_regression:
        previous = Path('data/full-features-20261019/legacy-rules/comparison.json')
        paths.extend(Path(row['path']) for row in json.loads(previous.read_text())['inputs'])
    # Keep every unique original; the source acquisition directories contain aliases.
    unique = {}
    for path in paths: unique.setdefault(hashlib.sha256(path.read_bytes()).hexdigest(), path)
    args.output_dir.mkdir(parents=True, exist_ok=True)
    limits = args.output_dir/'limits.json'
    limits.write_text('{"max_output_bytes":268435456}')
    report = {'binary_sha256':hashlib.sha256(args.binary.read_bytes()).hexdigest(),'inputs':[]}
    for sha, path in unique.items():
        try:
            row = compare(path,args.binary,args.output_dir/(sha+'.json'),limits)
            row['passed'] = True
        except Exception as exc:
            row = {'path':str(path),'sha256':sha,'passed':False,'error':f'{type(exc).__name__}: {exc}'}
        report['inputs'].append(row)
        print(path.name,row['passed'],row.get('error',''),flush=True)
    report['passed'] = all(row['passed'] for row in report['inputs'])
    report['totals'] = {}
    for row in report['inputs']:
        for kind, count in row.get('source_record_counts',{}).items(): report['totals'][kind] = report['totals'].get(kind,0)+count
    (args.output_dir/'comparison.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n')
    raise SystemExit(0 if report['passed'] else 1)

if __name__ == '__main__': main()
