#!/usr/bin/env python3
"""Verify 86 separately transcribed publisher-PDF cells against an extraction."""
import argparse
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--extraction-dir', type=Path, required=True)
    p.add_argument('--output', type=Path, required=True)
    a = p.parse_args()
    oracle_path = ROOT/'fixtures/legacy_expansion_pdf_oracle.json'
    oracle = json.loads(oracle_path.read_text())
    assert hashlib.sha256((ROOT/oracle['pdf_path']).read_bytes()).hexdigest() == oracle['pdf_sha256']
    source = a.extraction_dir/(oracle['workbook_sha256']+'.json')
    doc = json.loads(source.read_text())
    assert doc['source']['sha256'] == oracle['workbook_sha256']
    sheet = next(s for s in doc['sheets'] if s['name'] == oracle['sheet'])
    cells = {c['address']: (c['formula']['cache']['value'] if c['formula'] else c['stored']['value']) for c in sheet['cells']}
    for address, expected in oracle['cells'].items():
        wanted = {'type': 'string' if isinstance(expected, str) else 'number', 'value': expected}
        assert cells.get(address) == wanted, (address, cells.get(address), wanted)
    report = {'passed': True, 'saved_values_compared': len(oracle['cells']),
              'oracle_sha256': hashlib.sha256(oracle_path.read_bytes()).hexdigest(),
              'canonical_sha256': hashlib.sha256(source.read_bytes()).hexdigest(),
              'pdf_sha256': oracle['pdf_sha256'], 'physical_page': oracle['physical_page'],
              'workbook_sha256': oracle['workbook_sha256'], 'sheet': oracle['sheet'],
              'scope': 'Selected published values only, not native rendering or all workbook contents.'}
    a.output.write_text(json.dumps(report, ensure_ascii=False, indent=2)+'\n')
    print(json.dumps(report, ensure_ascii=False))


if __name__ == '__main__':
    main()
