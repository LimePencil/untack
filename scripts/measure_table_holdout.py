#!/usr/bin/env python3
"""Score frozen whole-sheet headers and table boundaries against original XML."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import xml.etree.ElementTree as ET
from zipfile import ZipFile
from measure_table_tasks import bounds, address

ROOT = Path(__file__).resolve().parents[1]
NS = {'s': 'http://schemas.openxmlformats.org/spreadsheetml/2006/main'}
def digest(path): return hashlib.sha256(path.read_bytes()).hexdigest()
def contains(region, cell):
    top, left, bottom, right = bounds(region)
    row, col = address(cell)
    return top <= row <= bottom and left <= col <= right

def iou(a, b):
    ar, ac, az, ax = bounds(a); br, bc, bz, bx = bounds(b)
    intersection = max(0, min(az, bz)-max(ar, br)+1)*max(0, min(ax, bx)-max(ac, bc)+1)
    union = (az-ar+1)*(ax-ac+1)+(bz-br+1)*(bx-bc+1)-intersection
    return intersection / union

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--binary', type=Path, required=True)
    p.add_argument('--labels', type=Path, default=ROOT/'fixtures/table_holdout.json')
    p.add_argument('--output', type=Path, required=True)
    a=p.parse_args(); a.output.mkdir(parents=True, exist_ok=True)
    binary=a.binary.resolve(); identity=digest(binary)
    labels_bytes = a.labels.read_bytes()
    labels = json.loads(labels_bytes)
    rows = []
    missing = []
    for task in labels['workbooks']:
        path=ROOT/task['path']
        if not path.exists(): missing.append(task['id']); continue
        if digest(path) != task['sha256']:
            raise SystemExit(f"input does not match the labeled SHA256 for {path}")
        with ZipFile(path) as z:
            tree=ET.fromstring(z.read(task['sheet_part']))
            cells={c.get('r') for c in tree.findall('s:sheetData/s:row/s:c',NS)
                   if any(c.find('s:'+t,NS) is not None for t in ('v','is','f'))}
        expected = set(task['headers'])
        if absent := expected - cells:
            raise SystemExit(f"labeled headers {sorted(absent)} have no stored evidence in {path}")
        command=[str(binary),'tables',str(path),'--sheet',task['sheet']]
        result=subprocess.run(command,capture_output=True,timeout=60)
        if result.returncode not in (0, 2):
            error = result.stderr.decode(errors="replace").strip()
            raise SystemExit(f"tables failed with status {result.returncode} for {path}. {error}".rstrip())
        document=json.loads(result.stdout)
        if document.get('file_hash') != task['sha256']:
            raise SystemExit(f"table response SHA256 differs from the labeled input for {path}")
        candidates=document['candidates']
        predicted={h['sources'][0]['range'] for c in candidates for h in c['headers']+c['repeated_headers']}
        if absent := predicted - cells:
            raise SystemExit(f"predicted headers {sorted(absent)} have no stored evidence in {path}")
        for c in candidates:
            if c['source']['file_hash'] != task['sha256']:
                raise SystemExit(f"table candidate cites a different SHA256 for {path}")
        regions=[]
        for region in task['regions']:
            best=max(candidates,key=lambda c:iou(c['source']['range'],region),default=None)
            chosen=best['source']['range'] if best and iou(best['source']['range'],region)>0 else None
            reference={c for c in cells if contains(region,c)}
            selected={c for c in cells if chosen and contains(chosen,c)}
            regions.append({'reference':region,'best_candidate':chosen,'rectangle_iou':iou(region,chosen) if chosen else 0,
                'reference_cells':len(reference),'included_cells':len(reference & selected),'extra_cells':len(selected-reference)})
        rows.append({'id':task['id'],'expected_headers':len(expected),'correct_headers':len(expected & predicted),
            'predicted_headers':len(predicted),'missed_headers':sorted(expected-predicted),'false_headers':sorted(predicted-expected),'regions':regions})
        (a.output/(task['id']+'.json')).write_bytes(result.stdout)
    if digest(binary) != identity:
        raise SystemExit("table binary changed during evaluation")
    report={'schema_version':1,'method':labels['method'],'binary_sha256':identity,'labels_sha256':hashlib.sha256(labels_bytes).hexdigest(),
        'workbooks':rows,'not_run_missing_inputs':missing,'aggregate':{
            'workbooks':len(rows),'regions':sum(len(r['regions']) for r in rows),
            'expected_headers':sum(r['expected_headers'] for r in rows),'correct_headers':sum(r['correct_headers'] for r in rows),
            'predicted_headers':sum(r['predicted_headers'] for r in rows),'false_headers':sum(len(r['false_headers']) for r in rows)}}
    (a.output/'results.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n')
    print(json.dumps(report['aggregate']))
    if missing: raise SystemExit('Incomplete: required originals absent: '+', '.join(missing))
if __name__=='__main__': main()
