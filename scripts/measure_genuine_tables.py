#!/usr/bin/env python3
"""Measure genuine table discovery against predeclared original-XML labels."""
import argparse, hashlib, json, posixpath, subprocess
from pathlib import Path
from zipfile import ZipFile
import xml.etree.ElementTree as ET
from measure_table_tasks import address, bounds, sources
ROOT=Path(__file__).resolve().parents[1]
NS={'s':'http://schemas.openxmlformats.org/spreadsheetml/2006/main'}
def digest(path):return hashlib.sha256(path.read_bytes()).hexdigest()
def contains(region, coordinate):
 r,c,R,C=bounds(region); y,x=address(coordinate);return r<=y<=R and c<=x<=C
def oracle(path,name):
 with ZipFile(path) as archive:
  workbook=ET.fromstring(archive.read('xl/workbook.xml'))
  rels={n.get('Id'):n.get('Target') for n in ET.fromstring(archive.read('xl/_rels/workbook.xml.rels'))}
  sheet=next(s for s in workbook.find('s:sheets',NS) if s.get('name')==name)
  target=rels[sheet.get('{http://schemas.openxmlformats.org/officeDocument/2006/relationships}id')]
  part=target.lstrip('/') if target.startswith('/') else posixpath.normpath('xl/'+target)
  tree=ET.fromstring(archive.read(part))
  cells={c.get('r'):c for c in tree.findall('s:sheetData/s:row/s:c',NS)}
  meaningful={a for a,c in cells.items() if c.find('s:v',NS) is not None or c.find('s:is',NS) is not None or c.find('s:f',NS) is not None}
  return 'sheet:'+sheet.get('sheetId'),cells,meaningful

def main():
 p=argparse.ArgumentParser(description=__doc__);p.add_argument('--labels',type=Path,default=ROOT/'fixtures/genuine_table_tasks_v2.json');p.add_argument('--binary',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args()
 a.output.mkdir(parents=True,exist_ok=True)
 labels=a.labels;tasks=json.loads(labels.read_text())['tasks']
 manifest={f['id']:f for f in json.loads((ROOT/'fixtures/genuine_manifest.json').read_text())['fixtures']}
 results=[];cache={}
 for task in tasks:
  record=manifest[task['fixture']];path=ROOT/record['local_path'];assert digest(path)==record['sha256']
  sid,cells,meaningful=oracle(path,task['sheet']);assert set(task['headers'])<=meaningful
  key=(task['fixture'],task['sheet'])
  if key not in cache:
   args=[str(a.binary.resolve()),'tables',str(path),'--sheet',task['sheet']]
   p=subprocess.run(args,capture_output=True,timeout=60);assert p.returncode in (0,2),p.stderr
   doc=json.loads(p.stdout);cache[key]=doc
   (a.output/(task['id']+'.commands.json')).write_text(json.dumps({'argv':args,'exit':p.returncode,'stdout':doc,'stderr':p.stderr.decode()},ensure_ascii=False,indent=2)+'\n')
  doc=cache[key]; candidates=doc['candidates'];refs=sources(doc)
  for ref in refs:
   assert ref['file_hash']==record['sha256'] and ref['sheet_id']==sid
   bounds(ref['range'])
  target={c for c in meaningful if contains(task['range'],c)}
  selected={c for c in target if any(contains(k['source']['range'],c) for k in candidates)}
  headers={h['sources'][0]['range'] for c in candidates for h in c['headers']+c['repeated_headers']}
  scoped_headers={ref for ref in headers if contains(task['range'],ref)}
  correct=set(task['headers'])&headers
  context=next(c for c in doc['sheet_contexts'] if c['sheet_id']==sid)['inspection_range']['range']
  assert all(contains(context,c) for c in cells)
  # Verify every supplied semantic suggestion points at actual stored evidence.
  for c in candidates:
   for kind in ['headers','repeated_headers','titles','units','totals','notes']:
    for suggestion in c[kind]:
     assert all(any(contains(ref['range'],cell) for cell in cells) for ref in suggestion['sources'])
  results.append({'id':task['id'],'fixture_sha256':record['sha256'],'reference_range':task['range'],
   'candidate_ranges':[c['source']['range'] for c in candidates], 'reference_cells':len(target),
   'cells_in_candidates':len(selected),'candidate_cell_recall':len(selected)/len(target),
   'reference_headers':len(task['headers']),'headers_found':len(correct),'missing_headers':sorted(set(task['headers'])-headers),
   'predicted_headers_in_scope':len(scoped_headers),'false_headers_in_scope':sorted(scoped_headers-set(task['headers'])),
   'header_precision_in_scope':len(correct)/len(scoped_headers) if scoped_headers else None,
   'preview_ranges':[c.get('preview_range') for c in candidates],
   'all_stored_cells_within_inspection_context':True,'validated_source_occurrences':len(refs)})
 report={'method':'Seven original-XML-labeled regions from three genuine workbooks; scripted discovery, no agent or native rendering oracle. Candidate cell recall measures inclusion, not exact table boundaries. Header precision is scored only inside exhaustive labeled regions; supporting-data citations are excluded from header predictions.',
  'binary_sha256':digest(a.binary),'labels_sha256':digest(labels),'results':results,
  'reference_cells':sum(r['reference_cells'] for r in results),'cells_in_candidates':sum(r['cells_in_candidates'] for r in results),
  'reference_headers':sum(r['reference_headers'] for r in results),'headers_found':sum(r['headers_found'] for r in results),
  'predicted_headers_in_scope':sum(r['predicted_headers_in_scope'] for r in results),
  'false_headers_in_scope':sum(len(r['false_headers_in_scope']) for r in results)}
 (a.output/'results.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n'); print(json.dumps({k:v for k,v in report.items() if k!='results'},indent=2))
if __name__=='__main__':main()
