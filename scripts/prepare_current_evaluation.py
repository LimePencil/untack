#!/usr/bin/env python3
"""Freeze current-feature questions and binary identities without running agents."""
import argparse,datetime,hashlib,json
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
def digest(path): return hashlib.sha256(path.read_bytes()).hexdigest()
def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--binary',type=Path,required=True);p.add_argument('--output',type=Path,required=True);a=p.parse_args()
    a.output.mkdir(parents=True,exist_ok=True)
    plan=a.output/'run_plan.json'
    if plan.exists() or (a.output/'runs').exists():raise SystemExit('Existing plan/runs are immutable; choose a new output directory')
    protocol_path=ROOT/'fixtures/current_agent_tasks.json';protocol=json.loads(protocol_path.read_text())
    runs=[]
    for task in protocol['tasks']:
        path=(ROOT/task['path']).resolve();identity=digest(path)
        for repetition in range(1,protocol['repetitions']+1):
            run_id=f"{task['id']}-r{repetition}"
            runs.append({'run_id':run_id,'task_id':task['id'],'question':task['question'],'workbook_path':str(path),
                'input_sha256':identity,'agent_id':None,'status':'not_run','transcript_path':str((a.output/'runs'/run_id/'commands.jsonl').resolve()),
                'answer_path':str((a.output/'runs'/run_id/'answer.json').resolve())})
    result={'schema_version':1,'status':'not_run','prepared_at_utc':datetime.datetime.now(datetime.timezone.utc).isoformat(),
        'protocol_sha256':digest(protocol_path),'binary':str(a.binary.resolve()),'binary_sha256':digest(a.binary),
        'model_metadata':{'requested':'inherit session settings','observed_resolved_identifier':None},'runs':runs}
    plan.write_text(json.dumps(result,ensure_ascii=False,indent=2)+'\n');print(f'Prepared {len(runs)} independent runs; none executed.')
if __name__=='__main__':main()
