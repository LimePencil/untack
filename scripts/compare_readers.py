#!/usr/bin/env python3
"""Compare full Untack extraction with streaming calamine/openpyxl cell reading.

Sequential fresh processes, one unmeasured warm-up and three measured repetitions
per reader/input, rotating reader order, warm filesystem caches. Includes startup
in wall time; reports a separate in-process parse+inventory time. No rendering.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import random
import statistics
import subprocess
import time
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
READERS = ['untack', 'calamine', 'openpyxl']


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def compare(left, right):
    if left is None or right is None:
        return {'available': False}
    result = dict(available=True, sheet_names_match=[s['name'] for s in left['sheets']] == [s['name'] for s in right['sheets']], missing=0, extra=0, different=0, examples=[])
    def flatten(doc):
        return {(s['name'], c[0], c[1]): c[2:] for s in doc['sheets'] for c in s['values']}
    a, b = flatten(left), flatten(right)
    result['reference_populated'] = len(a)
    result['reader_populated'] = len(b)
    for key in sorted(a.keys() | b.keys()):
        kind = 'missing' if key not in b else 'extra' if key not in a else 'different' if a[key] != b[key] else None
        if kind:
            result[kind] += 1
            if len(result['examples']) < 20:
                result['examples'].append(dict(cell=key, kind=kind, untack=a.get(key), reader=b.get(key)))
    return result


def summarize(records, reader):
    good = [r for r in records if r['measurements'][reader]['complete']]
    if not good:
        return dict(successful_files=0, failed_files=len(records))
    totals = sum(r['compressed_bytes'] for r in good)
    wall = sum(r['measurements'][reader]['median_wall_seconds'] for r in good)
    parse = sum(r['measurements'][reader]['median_parse_seconds'] for r in good)
    return dict(successful_files=len(good), failed_files=len(records)-len(good), compressed_bytes=totals,
                sum_file_median_wall_seconds=wall, sum_file_median_parse_seconds=parse,
                wall_seconds_per_mb=wall/(totals/1e6), parse_seconds_per_mb=parse/(totals/1e6),
                max_peak_rss_mib=max(r['measurements'][reader]['median_peak_rss_kib'] for r in good)/1024)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--rust-binary', type=Path, default=ROOT/'target/release/examples/compare_readers')
    parser.add_argument('--python', type=Path, default=ROOT/'data/reader-comparison/venv/bin/python')
    parser.add_argument('--output', type=Path, default=ROOT/'data/reader-comparison/run')
    parser.add_argument('--input', type=Path, action='append')
    parser.add_argument('--repetitions', type=int, default=3)
    parser.add_argument('--timeout', type=float, default=180)
    args = parser.parse_args()
    assert args.repetitions >= 3
    args.output.mkdir(parents=True, exist_ok=True)
    audit_dir = args.output/'values'
    audit_dir.mkdir(exist_ok=True)
    commands = {'untack': [str(args.rust_binary.resolve()), 'untack'], 'calamine': [str(args.rust_binary.resolve()), 'calamine'], 'openpyxl': [str(args.python.absolute()), str(ROOT/'scripts/openpyxl_reader_probe.py')]}
    manifest = ROOT/'data/corpus/manifest.jsonl'
    paths = args.input or [ROOT/'data/corpus/files'/f'{h}.cell' for h in sorted({json.loads(line)['sha256'] for line in manifest.read_text().splitlines()})]
    random.Random(20261016).shuffle(paths)
    fingerprints = {str(p.relative_to(ROOT)): sha(p) for p in sorted((ROOT/'crates').rglob('*.rs'))}
    fingerprints.update({str(p.relative_to(ROOT)): sha(p) for p in [Path(__file__), ROOT/'scripts/openpyxl_reader_probe.py', ROOT/'Cargo.lock']})
    binary_sha = sha(args.rust_binary)
    def run(reader, path, values=False):
        command = commands[reader] + [str(path.resolve())] + (['--values'] if values else [])
        start = time.perf_counter()
        try:
            proc = subprocess.run(command, capture_output=True, timeout=args.timeout)
        except subprocess.TimeoutExpired:
            return dict(wall_seconds=time.perf_counter()-start, error='timeout'), None
        sample = dict(wall_seconds=time.perf_counter()-start, exit_code=proc.returncode)
        if proc.stderr:
            sample['stderr'] = proc.stderr.decode(errors='replace')[:4000]
        if proc.returncode:
            sample['error'] = 'nonzero exit'
            return sample, None
        try:
            doc = json.loads(proc.stdout)
        except ValueError:
            sample['error'] = 'invalid JSON'
            return sample, None
        sample.update(parse_seconds=doc['parse_seconds'], peak_rss_kib=doc['peak_rss_kib'])
        sample['inventory'] = [{k: v for k, v in sheet.items() if k != 'values'} for sheet in doc['sheets']]
        return sample, doc
    records = []
    for index, path in enumerate(paths):
        identity = sha(path)
        with ZipFile(path) as archive:
            expanded = sum(p.file_size for p in archive.infolist())
        record = dict(sha256=identity, compressed_bytes=path.stat().st_size, expanded_bytes=expanded, measurements={}, comparisons={})
        warm_docs = {}
        for reader in READERS:
            sample, doc = run(reader, path, values=True)
            warm_docs[reader] = doc
            record['measurements'][reader] = dict(warmup=sample, runs=[])
            if doc is not None:
                (audit_dir/f'{identity}.{reader}.json').write_text(json.dumps(doc, ensure_ascii=False)+'\n')
        for reader in READERS[1:]:
            record['comparisons'][reader] = compare(warm_docs['untack'], warm_docs[reader])
        for repetition in range(args.repetitions):
            shift = (index+repetition) % len(READERS)
            for reader in READERS[shift:] + READERS[:shift]:
                sample, _ = run(reader, path)
                record['measurements'][reader]['runs'].append(sample)
        for reader in READERS:
            measurements = record['measurements'][reader]
            runs = measurements['runs']
            complete = all('error' not in r for r in runs) and warm_docs[reader] is not None
            if complete:
                expected = measurements['warmup']['inventory']
                complete = all(r['inventory'] == expected for r in runs)
            measurements['complete'] = complete
            if complete:
                for metric in ['wall_seconds', 'parse_seconds', 'peak_rss_kib']:
                    measurements['median_'+metric] = statistics.median(r[metric] for r in runs)
        records.append(record)
        (args.output/'samples.json').write_text(json.dumps(records, indent=2, ensure_ascii=False)+'\n')
        print(json.dumps(dict(files=index+1, total=len(paths), sha256=identity, seconds={r:record['measurements'][r].get('median_wall_seconds') for r in READERS}, comparisons=record['comparisons'])), flush=True)
    assert sha(args.rust_binary) == binary_sha
    for path, digest in fingerprints.items():
        assert sha(ROOT/path) == digest, path
    common = [r for r in records if all(r['measurements'][reader]['complete'] for reader in READERS)]
    cpu = next((line.split(':',1)[1].strip() for line in Path('/proc/cpuinfo').read_text().splitlines() if line.startswith('model name')), '')
    report = dict(method=__doc__, repetitions=args.repetitions, mb_bytes=1_000_000, versions={'calamine':'0.38.0','openpyxl':'3.1.5'}, environment={'cpu':cpu,'platform':platform.platform(),'python':subprocess.check_output([str(args.python.absolute()),'--version'],text=True).strip()}, binary_sha256=binary_sha, source_sha256=fingerprints, summary={r:summarize(records,r) for r in READERS}, common_success_files=len(common), common_summary={r:summarize(common,r) for r in READERS}, largest_file=max(records,key=lambda r:r['compressed_bytes']), records=records)
    (args.output/'results.json').write_text(json.dumps(report,indent=2,ensure_ascii=False)+'\n')
    print(json.dumps({'summary':report['summary'],'common_summary':report['common_summary']},indent=2), flush=True)


if __name__ == '__main__':
    main()
