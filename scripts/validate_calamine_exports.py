#!/usr/bin/env python3
"""Record deterministic content exports and compare them byte for byte.

This is a content audit, not a timing benchmark. Original corpus inputs are read
without modification; all generated documents and manifests go to --output.
"""

import argparse
import difflib
import hashlib
import json
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[1]


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def input_fingerprint(path):
    data = path.read_bytes()
    return sha256(data), len(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--reference", type=Path, help="prior output directory")
    parser.add_argument("--input", action="append", type=Path)
    parser.add_argument("--timeout", type=float, default=180)
    args = parser.parse_args()
    reference_dir = args.reference.resolve() if args.reference else None
    if reference_dir == args.output.resolve():
        parser.error("reference and output must be different directories")
    binary = args.binary.resolve()
    binary_sha = sha256(binary.read_bytes())
    args.output.mkdir(parents=True, exist_ok=True)
    documents = args.output / "documents"
    documents.mkdir(exist_ok=True)
    reference = None
    if reference_dir is not None:
        reference = json.loads((reference_dir / "manifest.json").read_text())
        reference = {record["input_sha256"]: record for record in reference["records"]}
    inputs = args.input or [
        ROOT / "data/corpus/files" / f"{identity}.cell"
        for identity in sorted({
            json.loads(line)["sha256"]
            for line in (ROOT / "data/corpus/manifest.jsonl").read_text().splitlines()
        })
    ]
    records = []
    for path in inputs:
        path = path.resolve()
        identity, input_bytes = input_fingerprint(path)
        result = subprocess.run(
            [str(binary), "export", str(path)],
            capture_output=True,
            timeout=args.timeout,
            check=False,
        )
        if input_fingerprint(path) != (identity, input_bytes):
            raise SystemExit(f"input changed during audit: {path}")
        document = documents / f"{identity}.md"
        record = {
            "input_sha256": identity,
            "input_bytes": input_bytes,
            "exit_code": result.returncode,
            "markdown_bytes": len(result.stdout),
            "markdown_sha256": sha256(result.stdout),
            "stderr": result.stderr.decode(errors="replace"),
            "document": str(document.relative_to(args.output)),
        }
        if reference is not None:
            prior = reference.get(identity)
            if prior is None:
                record["comparison"] = {"missing_reference": True}
            else:
                previous = reference_dir / prior["document"]
                before = previous.read_bytes()
                before_hash = sha256(before)
                if prior.get("markdown_sha256") != before_hash or prior.get("markdown_bytes") != len(before):
                    raise SystemExit(f"reference Markdown differs from its manifest for {identity}")
                if document.exists() and document.samefile(previous):
                    raise SystemExit(f"output Markdown refers to its reference for {identity}")
                equal = before == result.stdout
                record["comparison"] = {
                    "markdown_identical": equal,
                    "exit_code_identical": prior["exit_code"] == result.returncode,
                    "reference_bytes": len(before),
                    "reference_sha256": before_hash,
                }
                if not equal:
                    difference = "".join(difflib.unified_diff(
                        before.decode(errors="replace").splitlines(keepends=True),
                        result.stdout.decode(errors="replace").splitlines(keepends=True),
                        fromfile="reference", tofile="candidate",
                    ))
                    (documents / f"{identity}.diff").write_text(difference)
        document.write_bytes(result.stdout)
        records.append(record)
        if len(records) % 25 == 0 or len(records) == len(inputs):
            print(json.dumps({"completed": len(records), "total": len(inputs)}), flush=True)
    if binary_sha != sha256(binary.read_bytes()):
        raise SystemExit("binary changed during audit")
    summary = {
        "files": len(records),
        "successful_exports": sum(r["exit_code"] in (0, 2) for r in records),
        "total_markdown_bytes": sum(r["markdown_bytes"] for r in records),
        "exit_codes": {str(code): sum(r["exit_code"] == code for r in records)
                       for code in sorted({r["exit_code"] for r in records})},
    }
    if reference is not None:
        summary.update(
            identical_exports=sum(r["comparison"].get("markdown_identical", False) for r in records),
            identical_exit_codes=sum(r["comparison"].get("exit_code_identical", False) for r in records),
            reference_files=len(reference),
        )
    manifest = {
        "method": __doc__,
        "binary": str(binary),
        "binary_sha256": binary_sha,
        "limits": "default",
        "summary": summary,
        "records": records,
    }
    (args.output / "manifest.json").write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n")
    print(json.dumps(summary), flush=True)
    if summary["successful_exports"] != summary["files"]:
        raise SystemExit(1)
    if reference is not None and (
        summary["identical_exports"] != summary["files"]
        or summary["identical_exit_codes"] != summary["files"]
    ):
        raise SystemExit(1)


if __name__ == "__main__":
    main()
