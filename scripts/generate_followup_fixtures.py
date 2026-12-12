#!/usr/bin/env python3
"""Project-authored legacy examples, generated without private inputs."""
import argparse
import hashlib
import json
from pathlib import Path
import struct

ROOT=Path(__file__).resolve().parents[1]
DEST=ROOT/'fixtures/legacy'
FREE=0xffffffff; END=0xfffffffe

def rec(kind, payload): return struct.pack('<HH',kind,len(payload))+payload

def cfb(stream):
    # CFB v3 single small Workbook stream; directory + FAT + mini FAT.
    assert 0 < len(stream) <= 512
    out=bytearray(2560)
    out[:8]=bytes.fromhex('d0cf11e0a1b11ae1')
    def u16(at,x): struct.pack_into('<H',out,at,x)
    def u32(at,x): struct.pack_into('<I',out,at,x)
    for at,x in [(24,0x3e),(26,3),(28,0xfffe),(30,9),(32,6)]: u16(at,x)
    for at,x in [(44,1),(48,1),(56,4096),(60,3),(64,1),(68,END)]: u32(at,x)
    for at in range(76,512,4):u32(at,FREE)
    u32(76,0)
    for at in range(512,1024,4):u32(at,FREE)
    for i,x in enumerate([0xfffffffd,END,END,END]):u32(512+i*4,x)
    def directory(at,name,kind,start,size):
        encoded=(name+'\0').encode('utf-16le');out[at:at+len(encoded)]=encoded
        u16(at+64,len(encoded));out[at+66]=kind;out[at+67]=1
        for off in [68,72,76]:u32(at+off,FREE)
        u32(at+116,start);struct.pack_into('<Q',out,at+120,size)
    minis=(len(stream)+63)//64
    directory(1024,'Root Entry',5,2,minis*64);u32(1100,1)
    directory(1152,'Workbook',2,0,len(stream))
    out[1536:1536+len(stream)]=stream
    for at in range(2048,2560,4):u32(at,FREE)
    for i in range(minis):u32(2048+4*i,END if i+1==minis else i+1)
    return bytes(out)

def workbook(cell8, continued=False):
    bof=struct.pack('<HH',0x1001 if cell8 else 0x600,5)+bytes(12)
    out=bytearray(rec(0x809,bof))
    name=b'\1\0S\0' if cell8 else b'\1\0S'
    offset=len(out)+4
    out+=rec(0x85,bytes(6)+name)
    out+=rec(0xa,b'');struct.pack_into('<I',out,offset,len(out))
    out+=rec(0x809,bof[:2]+b'\x10\0'+bof[4:])
    def coordinate(row,col):return struct.pack('<IHH' if cell8 else '<HHH',row,col,0)
    out+=rec(0x203,coordinate(0,0)+struct.pack('<d',0.0))
    tokens=bytes.fromhex('1e02001e030003')
    cache=bytes.fromhex('000000000000ffff') if continued else struct.pack('<d',5.0)
    out+=rec(6,coordinate(1,1)+cache+bytes(6)+struct.pack('<H',len(tokens))+tokens)
    if continued:
        out+=rec(0x207,b'\3\0\0A')
        out+=rec(0x3c,bytes.fromhex('0100ac4200'))
    # Unknown macro result is preserved; its expression is readable and inert.
    out+=rec(6,coordinate(2,1)+bytes.fromhex('02002a000000ffff')+bytes(6)+struct.pack('<H',4)+bytes.fromhex('42009e81'))
    out+=rec(0xa,b'')
    return cfb(out)

def artifacts():
    return {'cell8.cell':workbook(True),'biff8.nxl':workbook(False),'continued-string.nxl':workbook(False,True)}


def check_or_write(path: Path, data: bytes, *, check: bool) -> None:
    if not check:
        path.write_bytes(data)
        return
    try:
        existing = path.read_bytes()
    except OSError as error:
        raise SystemExit(f"cannot check {path}: {error}") from error
    if existing != data:
        raise SystemExit(f"fixture differs: {path}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Compare fixture and manifest bytes without writing files")
    args = parser.parse_args()
    if not args.check:
        DEST.mkdir(parents=True, exist_ok=True)

    records = []
    for name, data in artifacts().items():
        path = DEST / name
        check_or_write(path, data, check=args.check)
        records.append({
            "path": path.relative_to(ROOT).as_posix(),
            "sha256": hashlib.sha256(data).hexdigest(),
            "kind": "project_authored",
            "redistribution": "project-authored fixture; no source workbook bytes",
            "expected": {
                "sheet": "S", "stored_cells": 3, "A1": 0,
                "B2": "A가B" if name == "continued-string.nxl" else 5,
                "B3": "#N/A", "B2_derived": "2+3", "B3_derived": "WORKBOOK.PREV()",
            },
        })
    manifest = {"schema_version": 1, "generator": "scripts/generate_followup_fixtures.py", "fixtures": records}
    data = (json.dumps(manifest, ensure_ascii=False, indent=2) + "\n").encode()
    check_or_write(DEST / "manifest.json", data, check=args.check)
    if args.check:
        print("Three authored legacy fixtures reproduce byte-for-byte.")
    else:
        print("Generated three authored legacy fixtures.")


if __name__ == "__main__":
    main()
