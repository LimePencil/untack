#!/usr/bin/env python3
"""Audit content-reader use and output hashes; these runs are not a benchmark."""

import argparse
from collections import Counter
import json
from pathlib import Path
import subprocess

from benchmark_content_export import ROOT, sha256, source_fingerprints


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True, help="compare_exports example")
    parser.add_argument("--golden", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    binary = args.binary.resolve()
    identity = sha256(binary)
    source = source_fingerprints()
    golden = json.loads(args.golden.read_text())
    records = []
    failures = []
    backends = Counter()
    fallbacks = Counter()
    routes = Counter()
    for record in golden["records"]:
        path = ROOT / "data/corpus/files" / f"{record['input_sha256']}.cell"
        assert sha256(path) == record["input_sha256"]
        process = subprocess.run([str(binary), "content", str(path)], capture_output=True, timeout=180)
        result = {"sha256": record["input_sha256"], "exit_code": process.returncode}
        if process.returncode or process.stderr:
            result["error"] = process.stderr.decode(errors="replace")[:4000]
        else:
            result["report"] = report = json.loads(process.stdout)
            if report["markdown_bytes"] != record["markdown_bytes"] or report["markdown_sha256"] != record["markdown_sha256"]:
                result["error"] = "Markdown differs from golden"
            reader = report["content_reader"]
            backends[reader["backend"]] += 1
            routes.update(route["route"] for route in reader.get("routes", []))
            for fallback in reader["fallbacks"]:
                reason = fallback["reason"]
                if reason.startswith("canonical scalar spelling/semantics retained"):
                    reason = "canonical scalar spelling/semantics retained"
                fallbacks[reason] += 1
        if "error" in result:
            failures.append(result)
        records.append(result)
        if len(records) % 25 == 0 or len(records) == len(golden["records"]):
            print(json.dumps({"files": len(records), "total": len(golden["records"]), "failures": len(failures)}), flush=True)
    assert sha256(binary) == identity, "binary changed during census"
    assert source_fingerprints() == source, "source changed during census"
    reports = [r["report"] for r in records if "report" in r]
    summary = {
        "files": len(records), "successful_files": len(records) - len(failures),
        "backend_counts": dict(backends), "fallback_reason_counts": dict(fallbacks),
        "route_counts": dict(routes),
        "sheets_using_calamine": sum(r["content_reader"]["calamine_sheets"] for r in reports),
        "sheets_using_canonical_scalars": sum(r["content_reader"].get("canonical_sheets", 0) for r in reports),
        "density_routed_sheets": sum(r["content_reader"].get("density_routed_sheets", 0) for r in reports),
        "files_using_calamine": sum(r["content_reader"]["calamine_sheets"] > 0 for r in reports),
        "omitted_blank_cells": sum(r["content_reader"]["omitted_blank_cells"] for r in reports),
        "calamine_values": sum(r["content_reader"]["calamine_values"] for r in reports),
        "canonical_values": sum(r["content_reader"]["canonical_values"] for r in reports),
        "scalar_mismatches": sum(r["content_reader"].get("scalar_mismatches", 0) for r in reports),
        "retained_cells": sum(r["retained_cells"] for r in reports),
    }
    output = {
        "method": __doc__, "binary_sha256": identity, "source_sha256": source,
        "script_sha256": sha256(Path(__file__).resolve()),
        "golden_manifest_sha256": sha256(args.golden), "summary": summary,
        "failures": failures, "records": records,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(output, indent=2, ensure_ascii=False) + "\n")
    print(json.dumps(summary, indent=2), flush=True)
    raise SystemExit(bool(failures))


if __name__ == "__main__":
    main()
