#!/usr/bin/env python3
"""Evaluate hash-pinned legacy originals against a separate record decoder.

Requires scripts/requirements-research.txt. Never calculates formulas. Comparison
covers saved values, formula bytes, sheet order/visibility, merges and cell XFs;
it does not prove native rendering or semantics of unknown extension records.
"""
import argparse
from collections import Counter
import concurrent.futures
import hashlib
import json
from pathlib import Path
import subprocess

from legacy_record_oracle import analyze
from validate_legacy import coordinate, saved, evidence, compare_xlrd, source_identity

ROOT = Path(__file__).resolve().parents[1]


def sha(data):
    return hashlib.sha256(data).hexdigest()


def compare(document, oracle):
    assert [s['name'] for s in document['sheets']] == [s['name'] for s in oracle['sheets']], 'sheet names/order'
    counts = Counter()
    for actual, expected in zip(document['sheets'], oracle['sheets']):
        assert actual['visibility'] == ['visible', 'hidden', 'very_hidden'][expected['visibility']], 'visibility'
        cells = {coordinate(c['address']): c for c in actual['cells']}
        values = {p: saved(c) for p, c in cells.items() if saved(c) and saved(c)['type'] != 'blank'}
        wanted = {(c['row'], c['column']): {'type': {'text': 'string', 'bool': 'boolean', 'empty_string': 'string'}.get(c['kind'], c['kind']), 'value': c['value']} for c in expected['cells']}
        assert values == wanted, ('saved values', actual['name'], {str(k): v for k, v in wanted.items() if values.get(k) != v}, {str(k): v for k, v in values.items() if wanted.get(k) != v})
        all_expected = expected['cells'] + expected['blanks']
        assert set(cells) == {(c['row'], c['column']) for c in all_expected}, ('all coordinates including blanks', actual['name'])
        for c in all_expected:
            extracted = cells[c['row'], c['column']]
            assert extracted['style']['style_index'] == c['xf'], 'XF index'
            if c.get('formula'):
                assert extracted['formula']['attributes']['binary_tokens_hex'] == c['tokens_hex'], 'formula tokens'
        merges = []
        for m in actual['merges']:
            first, _, last = m['range'].partition(':')
            merges.append([*coordinate(first), *coordinate(last or first)])
        assert sorted(merges) == sorted(expected['merges']), ('merges', actual['name'])
        counts.update(saved_values=len(values), cell_styles=len(cells), merges=len(merges), sheets=1)
    return dict(counts)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=ROOT/'target/release/untack')
    parser.add_argument('--manifest', type=Path, default=ROOT/'fixtures/legacy_expansion.json')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    binary = args.binary.resolve()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    binary_hash = sha(binary.read_bytes())
    manifest = json.loads(args.manifest.read_text())
    def evaluate(entry):
        row = {'id': entry['id'], 'sha256': entry['sha256'], 'expected': entry['expected']}
        try:
            original = ROOT/entry['path']
            raw = original.read_bytes()
            assert sha(raw) == entry['sha256'] and len(raw) == entry['size_bytes'], 'input identity'
            result = subprocess.run([str(binary), 'extract', str(original), '--format', 'json'], capture_output=True, timeout=30)
            (output/(entry['sha256']+'.json')).write_bytes(result.stdout)
            (output/(entry['sha256']+'.stderr')).write_bytes(result.stderr)
            row.update(exit_code=result.returncode, canonical_sha256=sha(result.stdout))
            if entry['expected'] == 'non_workbook_sidecar':
                assert result.returncode == 1 and b'unknown' in result.stderr.lower(), 'sidecar rejected'
                assert raw.startswith('HCellShareFileInfo'.encode('utf-16le')), 'sidecar signature'
            else:
                assert result.returncode == 2, result.stderr.decode(errors='replace')
                document = json.loads(result.stdout)
                assert document['source']['sha256'] == entry['sha256'], 'canonical identity'
                assert document['extraction_status'] == 'partial', 'honest coverage'
                oracle = analyze(original)
                row['comparison'] = compare(document, oracle)
                row['evidence'] = evidence(document, original)
                row['record_counts'] = oracle['record_counts']
                if oracle['version'] == '0600':
                    row['xlrd'] = compare_xlrd(document, original)
                exported = subprocess.run([str(binary), 'export', str(original)], capture_output=True, timeout=30)
                assert exported.returncode == 2, ('export', exported.stderr.decode(errors='replace'))
                assert exported.stdout, 'empty Markdown'
                (output/(entry['sha256']+'.md')).write_bytes(exported.stdout)
                row['markdown_sha256'] = sha(exported.stdout)
            row['passed'] = True
        except Exception as exc:
            row.update(passed=False, error=f'{type(exc).__name__}: {exc}')
        return row
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        rows = list(pool.map(evaluate, manifest['inputs']))
    assert sha(binary.read_bytes()) == binary_hash, 'binary changed during evaluation'
    totals = Counter()
    for row in rows:
        totals.update(row.get('comparison', {}))
        totals.update(row.get('evidence', {}))
    report = {'schema_version': 1, 'binary_sha256': binary_hash,
              'manifest_sha256': sha(args.manifest.read_bytes()),
              'validator_sha256': sha(Path(__file__).read_bytes()),
              'oracle_sha256': sha((ROOT/'scripts/legacy_record_oracle.py').read_bytes()),
              'source_identity_at_evaluation': source_identity(),
              'workbooks': sum(r['expected'] == 'partial_workbook' for r in rows),
              'sidecars': sum(r['expected'] == 'non_workbook_sidecar' for r in rows),
              'passed': sum(r['passed'] for r in rows), 'failed': sum(not r['passed'] for r in rows),
              'totals': dict(totals), 'documents': rows}
    (output/'results.json').write_text(json.dumps(report, ensure_ascii=False, indent=2)+'\n')
    print(json.dumps({k:v for k,v in report.items() if k not in ['documents', 'source_identity_at_evaluation']}, indent=2))
    for row in rows:
        if not row['passed']: print(row['id'], row['error'])
    raise SystemExit(bool(report['failed']))


if __name__ == '__main__':
    main()
