#!/usr/bin/env python3
"""Check local original identities, or explicitly fetch one hash-pinned source."""
import argparse
import hashlib
import io
import json
from pathlib import Path
from http.cookiejar import CookieJar
from urllib.request import build_opener, HTTPCookieProcessor, Request
from zipfile import ZipFile
ROOT=Path(__file__).resolve().parents[1]
MAX_DOWNLOAD=256*1024*1024
MAX_MEMBER=64*1024*1024
MAX_ARCHIVE_DEPTH=4

def digest(data): return hashlib.sha256(data).hexdigest()
def selected_bytes(entry, data):
    chain=entry.get('archive_chain',[])
    if len(chain)>MAX_ARCHIVE_DEPTH: raise ValueError('archive nesting limit exceeded')
    if entry.get('archive_sha256'):
        if chain: raise ValueError('ambiguous archive selection')
        chain=[{'sha256':entry['archive_sha256'],
                'member':entry.get('archive_member_zip_decoded',entry.get('archive_member'))}]
    for layer in chain:
        if digest(data)!=layer['sha256']: raise ValueError('source archive hash changed')
        with ZipFile(io.BytesIO(data)) as archive:
            info=archive.getinfo(layer['member'])
            if info.file_size>MAX_MEMBER: raise ValueError('archive member exceeds byte limit')
            with archive.open(info) as stream: data=stream.read(MAX_MEMBER+1)
        if len(data)>MAX_MEMBER: raise ValueError('archive member exceeds byte limit')
    if len(data)>MAX_MEMBER or digest(data)!=entry['sha256']:
        raise ValueError('original size/hash mismatch; nothing saved')
    return data

def download(url, referer=None):
    # Some public publishers issue an anonymous session before redirecting to
    # their download endpoint. Cookies live only for this acquisition.
    opener = build_opener(HTTPCookieProcessor(CookieJar()))
    if referer:
        # Follow an explicitly cataloged public source page before its download,
        # retaining only this acquisition's anonymous cookies.
        with opener.open(referer, timeout=60) as response:
            pass
    request = Request(url, headers={'Referer':referer} if referer else {})
    with opener.open(request, timeout=60) as response:
        data = response.read(MAX_DOWNLOAD + 1)
    if len(data) > MAX_DOWNLOAD:
        raise ValueError('download byte limit exceeded')
    return data

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--fetch',metavar='ID',help='Download only this explicitly selected original')
    p.add_argument('--check',action='store_true',help='Require all listed originals locally; no network')
    p.add_argument('--manifest',type=Path,default=ROOT/'fixtures/acquisition.json')
    a=p.parse_args();manifest=json.loads(a.manifest.read_text())
    entries=manifest['inputs']+manifest.get('supporting_inputs',[])
    if a.fetch:
        entry=next((e for e in entries if e['id']==a.fetch),None)
        if entry is None: p.error('unknown fixture ID')
        destination=(ROOT/entry['path']).resolve()
        if not destination.is_relative_to(ROOT/'data'): raise ValueError('destination must be in local data/')
        if destination.exists():
            if digest(destination.read_bytes())!=entry['sha256']: raise ValueError('existing file differs; refusing to replace it')
            print('Already present and verified:',entry['id']);return
        data=download(entry['url'], entry.get('download_referer'))
        data=selected_bytes(entry,data)
        destination.parent.mkdir(parents=True,exist_ok=True)
        with destination.open('xb') as out: out.write(data)
        print('Saved verified original:',entry['id']);return
    report=[]
    for entry in entries:
        path=ROOT/entry['path']
        status='missing' if not path.exists() else 'verified' if digest(path.read_bytes())==entry['sha256'] else 'hash_mismatch'
        report.append({'id':entry['id'],'status':status})
    print(json.dumps(report,indent=2))
    if a.check and any(r['status']!='verified' for r in report):raise SystemExit(1)
if __name__=='__main__':main()
