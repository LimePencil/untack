#!/usr/bin/env python3
"""Validate independent fixture facts, real CLI workflows, corpus outcomes, and installation.

Uses only the Python standard library. Native process RSS comes from wait4, not
sampling or a cumulative counter. Detailed logs stay in ignored data/.
"""
from __future__ import annotations

import argparse
from collections import Counter
from datetime import date, timedelta
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import statistics
import subprocess
import tempfile
import time
import zipfile

ROOT = Path(__file__).resolve().parents[1]
PROBE_SOURCE = r'''
use untack_core::{extract::extract_path, limits::Limits, package::PackageError, xml::XmlError};
use serde_json::{json, Value};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let result = extract_path(&a[1], &Limits::default());
    match result {
        Err(error) => {
            let class = match &error {
                PackageError::Limit(_) | PackageError::Xml(XmlError::Limit(_)) => "resource_limit",
                PackageError::UnsupportedFormat {..} => "unsupported_format",
                _ => "parser_failure",
            };
            eprintln!("{}", json!({"error_class":class,"error":error.to_string()}));
            std::process::exit(1);
        }
        Ok(mut workbook) => {
            let counts: Vec<Value> = workbook.sheets.iter().map(|s| json!({"id":s.id,"name":s.name,"cells":s.cells.len(),"part":s.part})).collect();
            let total: usize = workbook.sheets.iter().map(|s| s.cells.len()).sum();
            if a[2] == "summary" {
                println!("{}", json!({"sha256":workbook.source.sha256,"extraction_status":workbook.extraction_status,
                    "cells":total,"sheets":counts,"coverage":workbook.coverage,
                    "diagnostic_codes":workbook.diagnostics.iter().map(|d| &d.code).collect::<Vec<_>>()}));
            } else {
                if a[2] != "all" {
                    let expected: Value = serde_json::from_slice(&std::fs::read(&a[3]).unwrap()).unwrap();
                    for sheet in &mut workbook.sheets {
                        let wanted = expected["sheets"].as_array().and_then(|v| v.iter().find(|s| s["name"] == sheet.name));
                        sheet.cells.retain(|c| wanted.is_some_and(|s| s["cells"].get(c.address.to_string()).is_some()));
                    }
                }
                println!("{}", json!({"cells":total,"sheets":counts,"workbook":workbook}));
            }
        }
    }
}
'''


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(65536), b""):
            digest.update(chunk)
    return digest.hexdigest()


def load(path: Path) -> dict:
    return json.loads(path.read_text(encoding="utf-8"))


def evidence_value(cell: dict):
    return cell["formula"]["cache"]["value"] if cell["formula"] is not None else cell["stored"]["value"]


def source_fingerprints() -> dict:
    paths = [ROOT / name for name in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]]
    paths += list((ROOT / "crates").glob("*/Cargo.toml"))
    paths += list((ROOT / "crates").glob("*/src/**/*.rs"))
    return {str(path.relative_to(ROOT)): sha256(path) for path in sorted(paths)}


class Validator:
    def __init__(self, binary: Path, output: Path, timeout: float, profile: str | None = None):
        self.binary = binary.resolve()
        self.binary_profile = self.binary.parent.name
        if profile is not None:
            self.binary_profile = {"dev": "debug", "release": "release"}[profile]
        self.output = output.resolve()
        self.output.mkdir(parents=True, exist_ok=True)
        self.timeout = timeout
        self.commands: list[dict] = []
        self.failures: list[str] = []
        self.facts = Counter()
        self.fixture_results: list[dict] = []
        self.task_results: list[dict] = []
        self.corpus_results: list[dict] = []
        self.stress_results: list[dict] = []
        self.table_comparisons: list[dict] = []
        self.books: dict[str, dict] = {}
        self.records = {r["id"]: r for r in load(ROOT / "fixtures/synthetic/manifest.json")["fixtures"]}
        self.records.update({r["id"]: r for r in load(ROOT / "fixtures/genuine_manifest.json")["fixtures"]})
        self.probe = self.output / "library-probe"
        self.provenance = {"source_files": source_fingerprints(), "binary_sha256":sha256(self.binary),
                           "validator_sha256":sha256(Path(__file__)), "rlibs":{}}
        self.expected_corpus_files = 0

    def check(self, actual, expected, context: str, group: str = "parser") -> None:
        self.facts[group] += 1
        if actual != expected:
            raise AssertionError(f"{context}: expected {expected!r}, got {actual!r}")

    def run(self, command: list[str], label: str, timeout: float | None = None) -> tuple[dict, bytes, bytes]:
        start = time.monotonic()
        with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
            process = subprocess.Popen(command, cwd=ROOT, stdout=stdout, stderr=stderr, start_new_session=True)
            timed_out = False
            while True:
                pid, status, usage = os.wait4(process.pid, os.WNOHANG)
                if pid:
                    break
                if time.monotonic() - start > (self.timeout if timeout is None else timeout):
                    timed_out = True
                    os.killpg(process.pid, signal.SIGKILL)
                    _, status, usage = os.wait4(process.pid, 0)
                    break
                time.sleep(0.01)
            process.returncode = os.waitstatus_to_exitcode(status)
            stdout.seek(0)
            stderr.seek(0)
            out, err = stdout.read(), stderr.read()
        result = {"label": label, "command": command, "exit_code": process.returncode,
                  "elapsed_ms": round((time.monotonic() - start) * 1000, 3),
                  "peak_rss_kib": usage.ru_maxrss, "stdout_bytes": len(out), "stderr_bytes": len(err),
                  "timed_out": timed_out}
        if err:
            result["stderr_excerpt"] = err.decode("utf-8", errors="replace")[:500]
        self.commands.append(result)
        (self.output / "commands.json").write_text(json.dumps(self.commands,ensure_ascii=False,indent=2)+"\n")
        return result, out, err

    def compile_probe(self) -> None:
        cargo = shutil.which("cargo") or str(Path.home() / ".cargo/bin/cargo")
        command = [cargo,"build","--workspace","--locked","--message-format=json"]
        if self.binary_profile == "release":
            command.append("--release")
        before_build = source_fingerprints()
        result,out,err = self.run(command,"bind_workspace_build_artifacts",timeout=300)
        if result["exit_code"]: raise RuntimeError(err.decode())
        self.check(source_fingerprints(),before_build,"source unchanged during Cargo artifact build","provenance")
        libraries = {}
        executable = None
        for line in out.splitlines():
            event = json.loads(line)
            if event.get("reason") != "compiler-artifact": continue
            name = event["target"]["name"]
            if name in ["untack_core","serde_json"]:
                matches = [Path(p) for p in event["filenames"] if p.endswith(".rlib")]
                if matches: libraries[name] = matches[0]
            if name == "untack" and event.get("executable"): executable=Path(event["executable"])
        if set(libraries) != {"untack_core","serde_json"} or executable is None:
            raise RuntimeError("Cargo did not identify all required build artifacts")
        self.check(sha256(executable),sha256(self.binary),"supplied CLI matches exact Cargo build artifact","provenance")
        self.provenance["binary_sha256"] = sha256(self.binary)
        self.provenance["source_files"] = source_fingerprints()
        self.provenance["rlibs"] = {name:{"path":str(path),"sha256":sha256(path)} for name,path in libraries.items()}
        source = self.output / "library_probe.rs"
        source.write_text(PROBE_SOURCE, encoding="utf-8")
        rustc = shutil.which("rustc") or str(Path.home() / ".cargo/bin/rustc")
        command = [rustc, "--edition=2024", "-C", "debuginfo=0"]
        for directory in sorted({path.parent for path in libraries.values()}):
            command += ["-L", f"dependency={directory}"]
        linker = os.environ.get("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER")
        if linker:
            command += ["-C", f"linker={linker}"]
        for name, path in libraries.items():
            command += ["--extern", f"{name}={path}"]
        command += [str(source), "-o", str(self.probe)]
        result, _, err = self.run(command, "compile_library_probe", timeout=120)
        if result["exit_code"]:
            raise RuntimeError(err.decode())
        self.provenance["probe_sha256"] = sha256(self.probe)
        self.provenance["probe_source_sha256"] = sha256(source)

    def fixture_path(self, identifier: str) -> Path:
        record = self.records[identifier]
        return ROOT / record.get("path", record.get("local_path", ""))

    def cli(self, args: list[str], label: str, expected_error: str | None = None) -> tuple[dict, dict | None]:
        result, out, err = self.run([str(self.binary), *args], label)
        if expected_error:
            self.check(result["exit_code"], 1, label + " exit", "stress")
            self.check(out, b"", label + " empty stdout", "stress")
            error = json.loads(err)["error"]
            self.check(error["code"], expected_error, label + " diagnostic", "stress")
            return result, None
        if result["exit_code"] not in [0, 2]:
            raise AssertionError(f"{label}: CLI failed: {err.decode(errors='replace')}")
        self.check(err, b"", label + " clean operational stream", "transport")
        data = json.loads(out)
        self.check(out.endswith(b"\n"), True, label + " JSON newline", "transport")
        return result, data

    def pages(self, args: list[str], label: str, options: list[str] | None = None) -> list[dict]:
        base = [*args, *(options or []), "--page-size", "1000", "--text-limit", "65536", "--array-limit", "1000"]
        if args[0] == "inspect":
            # Preserve this workflow's full preview request under the explicit preview cap.
            limits = self.output / "inspect-preview-limits.json"
            limits.write_text(json.dumps({"max_preview_chars": 65536}) + "\n")
            base += ["--limits", str(limits)]
        items = []
        token = None
        while True:
            request = [*base, *(["--continuation", token] if token else [])]
            _, response = self.cli(request, label)
            assert response is not None
            self.check(response["start_index"], len(items), label + " stable page position", "transport")
            items += response["items"]
            token = response["continuation"]
            if token is None:
                self.check(len(items), response["total_items"], label + " all items recovered", "transport")
                return items
            if not response["items"]:
                raise AssertionError(label + ": empty continuation page")

    def book(self, identifier: str) -> dict:
        if identifier in self.books:
            return self.books[identifier]
        record = self.records[identifier]
        path = self.fixture_path(identifier)
        expected_path = ROOT / record["expectations"]
        mode = "selected" if identifier == "government-contract" else "all"
        result, out, err = self.run([str(self.probe), str(path), mode, str(expected_path)], "library:" + identifier)
        if result["exit_code"]:
            raise AssertionError(f"{identifier}: library failed: {err.decode(errors='replace')}")
        envelope = json.loads(out)
        self.books[identifier] = envelope
        return envelope

    def check_cell(self, actual: dict, wanted: dict, context: str, workbook: dict, sheet: dict) -> None:
        stored = actual["stored"]
        typed = evidence_value(actual)
        for key, value in wanted.get("attributes", {}).items():
            observed = {"r": actual["address"], "s": None if actual["style"] is None else str(actual["style"]["style_index"]), "t": stored["type_attribute"]}.get(key)
            self.check(observed, value, context + " attribute " + key)
        if "v" in wanted:
            states = {"missing": "missing", "present_empty": "empty", "present": "text"}
            self.check(stored["raw_value"]["state"], states[wanted["v"]["state"]], context + " raw scalar presence")
            if "text" in wanted["v"]:
                self.check(stored["raw_value"].get("text", ""), wanted["v"]["text"], context + " raw scalar text")
            if wanted["v"]["state"] == "present_empty" and stored["type_attribute"] == "str":
                self.check(typed,{"type":"string","value":""},context+" typed empty saved string")
            elif wanted["v"]["state"] == "present_empty" and actual["formula"] is not None:
                self.check(typed,None,context+" empty numeric cache remains unavailable")
            if wanted["v"]["state"] == "present":
                storage = stored["type_attribute"]
                raw = wanted["v"]["text"]
                if storage in [None, "n"]:
                    self.check(typed, {"type": "number", "value": float(raw)}, context + " numeric projection")
                elif storage == "e":
                    self.check(typed, {"type": "error", "value": raw}, context + " typed error")
                elif storage == "b":
                    self.check(typed, {"type": "boolean", "value": raw == "1"}, context + " boolean projection")
        if "stored_kind" in wanted:
            kind = "blank" if wanted["stored_kind"] == "explicit_blank" else wanted["stored_kind"]
            self.check(None if typed is None else typed["type"], kind, context + " typed storage")
        if "text" in wanted or "text_repeat" in wanted:
            text = wanted.get("text", wanted.get("text_repeat", {}).get("text", "") * wanted.get("text_repeat", {}).get("count", 0))
            self.check(typed, {"type": "string", "value": text}, context + " complete string")
            if "utf8_bytes" in wanted:
                self.check(len(text.encode()), wanted["utf8_bytes"], context + " UTF8 bytes")
                self.check(len(text), wanted["unicode_scalar_count"], context + " Unicode scalars")
        if wanted.get("formula_absent"):
            self.check(actual["formula"], None, context + " no formula")
        if "formula" in wanted:
            formula = actual["formula"]
            self.check(formula is not None, True, context + " formula exists")
            self.check(formula["text"], wanted["formula"]["text"], context + " original expression")
            for key, value in wanted["formula"]["attributes"].items():
                self.check(formula["attributes"].get(key), value, context + " formula attribute " + key)
            for key in wanted["formula"].get("absent_attributes", []):
                self.check(formula["attributes"].get(key), None, context + " absent formula attribute " + key)
            self.check(formula["cache"]["raw"], stored["raw_value"], context + " cache raw parity")
            self.check(formula["cache"]["freshness"], "unknown", context + " cache freshness")
        if wanted.get("must_not_invent_result") or wanted.get("must_not_coerce_cache_to_zero"):
            self.check(actual["formula"]["cache"]["value"], None, context + " no invented cache")
        for key, actual_key in [("number_format_id", "number_format_id"), ("number_format", "number_format_code")]:
            if key in wanted:
                self.check(actual["style"][actual_key], wanted[key], context + " " + key)
        if "expected_diagnostic" in wanted:
            diagnostics = workbook["diagnostics"] + sheet["diagnostics"]
            code = {"unrecognized_error":"unknown_error_code", "missing_shared_index":"shared_formula_missing_index"}.get(wanted["expected_diagnostic"], wanted["expected_diagnostic"])
            self.check(any(d["code"] == code and d.get("source",{}).get("range") == actual["address"] for d in diagnostics), True, context + " diagnostic at affected cell")
        if "calendar_date" in wanted:
            serial = typed["value"]
            epoch = date(1904, 1, 1) if workbook["date_system"] == "excel1904" else date(1899, 12, 31)
            offset = int(serial) - (1 if workbook["date_system"] == "excel1900" and serial > 60 else 0)
            self.check((epoch + timedelta(days=offset)).isoformat(), wanted["calendar_date"], context + " independent date interpretation", "interpretation")
        if wanted.get("must_not_emit_real_calendar_date"):
            self.check(actual["derived"], [], context + " fictitious serial has no claimed calendar date")

    def verify_fixture(self, identifier: str) -> None:
        record = self.records[identifier]
        path = self.fixture_path(identifier)
        expected = load(ROOT / record["expectations"])
        start_facts = sum(self.facts.values())
        self.check(sha256(path), record["sha256"], identifier + " immutable input hash")
        support = record.get("expected_support_status")
        if support in ["failed", "unsupported"]:
            result, _ = self.cli(["extract", str(path)], "failure:" + identifier, "extraction_failed")
            if support == "unsupported":
                self.check("unsupported" in result.get("stderr_excerpt", "").lower(),True,identifier+" explicit unsupported format diagnosis","parser")
            self.fixture_results.append({"id":identifier, "kind":record["kind"], "expected_outcome":support,
                                         "exit_code":result["exit_code"], "passed":True})
            return
        envelope = self.book(identifier)
        workbook = envelope["workbook"]
        self.check(workbook["source"]["sha256"], record["sha256"], identifier + " library provenance")
        if support:
            self.check(workbook["extraction_status"], support, identifier + " extraction status")
        if identifier != "government-contract":
            _, canonical = self.cli(["extract", str(path)], "canonical-parity:" + identifier)
            self.check(canonical, workbook, identifier + " library / CLI canonical parity", "parity")
        else:
            # The canonical JSON is intentionally larger than the default output cap.
            self.cli(["extract", str(path)], "canonical-output-limit:" + identifier, "output_limit")
        if "sheet_names_in_order" in expected:
            self.check([s["name"] for s in workbook["sheets"]], expected["sheet_names_in_order"], identifier + " sheet order")
        if "workbook" in expected:
            wanted = expected["workbook"]
            if "date1904_attribute" in wanted:
                self.check(workbook["date_system_attribute"], wanted["date1904_attribute"], identifier + " raw date system")
            if "date_system" in wanted:
                self.check(workbook["date_system"], "excel" + wanted["date_system"], identifier + " date system")
            for name in wanted.get("defined_names", []):
                actual = next(n for n in workbook["defined_names"] if n["name"] == name["name"])
                self.check(actual["definition"], name["text"], identifier + " named definition")
                scope = {"kind":"sheet", "sheet_id":"sheet:" + str(int(name["localSheetId"]) + 1)} if "localSheetId" in name else {"kind":"workbook"}
                self.check(actual["scope"], scope, identifier + " name scope")
                self.check(actual["hidden"], name.get("hidden") == "1", identifier + " name visibility")
        for key, wanted_parts in expected.get("package", {}).items():
            if key in ["parts_present", "parts_absent"]:
                parts = {p["path"] for p in workbook["package_parts"]}
                for part in wanted_parts:
                    self.check(part in parts, key == "parts_present", identifier + " inventory " + part)
        for feature in expected.get("expected_unsupported_coverage", []):
            self.check(next(c["status"] for c in workbook["coverage"] if c["feature"] == feature), "present_but_unsupported", identifier + " coverage " + feature)
        for wanted_sheet in expected.get("sheets", []):
            sheet = next(s for s in workbook["sheets"] if s["name"] == wanted_sheet["name"])
            context = identifier + ":" + sheet["name"]
            for key, actual_key in [("sheet_id","source_sheet_id"), ("part","part"), ("declared_dimension","declared_bounds_raw")]:
                if key in wanted_sheet:
                    self.check(sheet[actual_key], wanted_sheet[key], context + " " + key)
            if "visibility" in wanted_sheet:
                self.check(sheet["visibility"], wanted_sheet["visibility"].replace("veryHidden", "very_hidden"), context + " visibility")
            if "observed_dimension" in wanted_sheet:
                expected_range = wanted_sheet["observed_dimension"]
                if ":" in expected_range and len(set(expected_range.split(":"))) == 1:
                    expected_range = expected_range.split(":")[0]
                self.check(sheet["observed_bounds"], expected_range, context + " observed bounds")
            if "explicit_cell_count" in wanted_sheet:
                actual_count = next(s["cells"] for s in envelope["sheets"] if s["id"] == sheet["id"])
                self.check(actual_count, wanted_sheet["explicit_cell_count"], context + " sparse record count")
            cells = {c["address"]: c for c in sheet["cells"]}
            for address in wanted_sheet.get("absent_cells", []):
                self.check(address in cells, False, context + " absent " + address)
            for address, wanted in wanted_sheet.get("cells", {}).items():
                self.check(address in cells, True, context + " cell exists " + address)
                self.check_cell(cells[address], wanted, context + "!" + address, workbook, sheet)
            if "merged_ranges" in wanted_sheet:
                self.check([m["range"] for m in sheet["merges"]], wanted_sheet["merged_ranges"], context + " merge ranges")
                for merge in sheet["merges"]:
                    self.check(merge["anchor"], merge["range"].split(":")[0], context + " original merge anchor")
            for row in wanted_sheet.get("hidden_rows", []):
                self.check(any(r["row"] == row and r["hidden"] for r in sheet["rows"]), True, context + " hidden row")
            for column in wanted_sheet.get("hidden_columns", []):
                self.check(any(c["first"] == column["min"] and c["last"] == column["max"] and c["hidden"] for c in sheet["columns"]), True, context + " hidden column")
            for wanted in wanted_sheet.get("comments", []):
                actual = next(c for c in cells[wanted["ref"]]["comments"] if c["text"] == wanted["text"])
                self.check(actual["author"], wanted["author"], context + " comment author")
                self.check(actual["source_part"], wanted["part"], context + " comment source")
            for wanted in wanted_sheet.get("hyperlinks", []):
                actual = next(h for h in sheet["hyperlinks"] if h["range"] == wanted["ref"])
                for key in ["relationship_id", "target", "location", "display", "tooltip"]:
                    if key in wanted:
                        self.check(actual[key], wanted[key], context + " hyperlink " + key)
        styles = expected.get("styles", {})
        if "effective_cell_xfs_count" in styles:
            self.check(len(workbook["styles"]["cell_formats"]), styles["effective_cell_xfs_count"], identifier + " effective styles")
            self.check([f["number_format_id"] for f in workbook["styles"]["cell_formats"]], styles["effective_cell_xfs_num_fmt_ids"], identifier + " effective format IDs")
            self.check({str(f["id"]):f["format_code"] for f in workbook["styles"]["number_formats"]}, styles["global_number_formats"], identifier + " global formats")
            self.check("differential_number_formats" in workbook["styles"], False,
                       identifier + " decorative differential formats omitted")
            declared = styles.get("declared_cell_xfs_count")
            actual = styles["effective_cell_xfs_count"]
            if declared is not None and int(declared) != actual:
                message = f"cellXfs declares count={declared}; parsed {actual} actual records"
                self.check(any(d["code"] == "declared_count_mismatch" and d["message"] == message
                               for d in workbook["diagnostics"]), True,
                           identifier + " cell format count mismatch diagnosed")
        for index, wanted in styles.get("selected_style_num_fmt_ids", {}).items():
            self.check(workbook["styles"]["cell_formats"][int(index)]["number_format_id"], wanted, identifier + " selected genuine style")
        if "explicit_cell_count" in expected:
            self.check(envelope["cells"], expected["explicit_cell_count"], identifier + " total stored records")
        self.fixture_results.append({"id":identifier, "kind":record["kind"], "passed":True,
            "extraction_status":workbook["extraction_status"], "cells":envelope["cells"],
            "checked_facts":sum(self.facts.values()) - start_facts})

    def source_check(self, item: dict, workbook: dict, group: str = "citations") -> None:
        source = item["source"]
        self.check(source["file_hash"], workbook["source"]["sha256"], "citation input hash", group)
        if "sheet_id" not in source:
            self.check("range" in source, False, "document source has no invented coordinate", group)
            return
        sheet = next(s for s in workbook["sheets"] if s["id"] == source["sheet_id"])
        if item["kind"] in ["cell", "match"]:
            address = item["data"].get("address", item["data"].get("cell", {}).get("address"))
            self.check(source["range"], address, "cell citation coordinate", group)
            self.check(any(c["address"] == address for c in sheet["cells"]), True, "citation resolves stored record", group)

    def task_workflows(self, require_genuine: bool) -> None:
        for task in load(ROOT / "fixtures/agent_tasks.json")["tasks"]:
            identifier = task["fixture"]
            if not self.fixture_path(identifier).is_file():
                if require_genuine:
                    raise AssertionError("Missing agent task input " + identifier)
                self.task_results.append({"id":task["id"], "status":"not_run_input_unavailable"})
                continue
            workbook = self.book(identifier)["workbook"]
            path = self.fixture_path(identifier)
            reference = task["reference"]
            before = sum(self.facts.values())
            if task["id"].startswith("T"):
                self.table_task(task,workbook)
                self.task_results.append({"id":task["id"],"fixture":identifier,"kind":task["kind"],"status":"passed","checked_facts":sum(self.facts.values())-before})
                continue
            sheet_requests = reference.get("sheets", {reference.get("sheet", ""):reference})
            for name, wanted in sheet_requests.items():
                sheet = next(s for s in workbook["sheets"] if s["name"] == name)
                cells = wanted.get("cells", {k:v for k,v in wanted.items() if k not in ["visibility"]})
                cells = {k:v for k,v in cells.items() if k and k[0].isalpha() and any(ch.isdigit() for ch in k)}
                addresses = list(cells)
                selected = wanted.get("range", reference.get("range"))
                if selected is None:
                    selected = ":".join([addresses[0], addresses[-1]]) if len(addresses)>1 else addresses[0]
                if "label" in reference:
                    items = self.pages(["find",str(path),"--query",reference["label"]["text"],"--sheet",name], task["id"] + ":find")
                    for item in items: self.source_check(item,workbook)
                    self.check(any(i["kind"] == "match" and i["source"].get("range") == reference["label"]["address"] for i in items),True,task["id"] + " label discovered","workflow")
                items = self.pages(["read",str(path),"--sheet",name,"--range",selected], task["id"] + ":read")
                actual = {i["data"]["address"]:i["data"] for i in items if i["kind"] == "cell"}
                for item in items:
                    self.source_check(item,workbook)
                if "visibility" in wanted:
                    self.check(sheet["visibility"],wanted["visibility"],task["id"] + " visibility","workflow")
                for address, facts in cells.items():
                    if facts == "absent":
                        self.check(address in actual,False,task["id"] + " absent","workflow")
                        continue
                    cell = actual[address]
                    self.check(cell,next(c for c in sheet["cells"] if c["address"]==address),task["id"] + " CLI/library cell parity","parity")
                    if isinstance(facts,(int,float)):
                        facts = {"number":facts}
                    if isinstance(facts,str):
                        kinds = {"explicit_blank":{"type":"blank"},"empty_string":{"type":"string","value":""},"numeric_zero":{"type":"number","value":0.0}}
                        self.check(evidence_value(cell),kinds[facts],task["id"] + " distinction","workflow")
                        continue
                    for key,value in facts.items():
                        if key == "number": self.check(evidence_value(cell),{"type":"number","value":value},task["id"] + " number","workflow")
                        elif key == "formula": self.check(cell["formula"]["text"],value,task["id"] + " formula","workflow")
                        elif key == "formula_type": self.check(cell["formula"]["type_attribute"],value,task["id"] + " formula type","workflow")
                        elif key == "formula_range": self.check(cell["formula"]["reference"],value,task["id"] + " formula range","workflow")
                        elif key == "shared_index": self.check(cell["formula"]["shared_index"],int(value),task["id"] + " shared index","workflow")
                        elif key == "error": self.check(evidence_value(cell),{"type":"error","value":value},task["id"] + " error","workflow")
                        elif key == "cache": self.check(cell["formula"]["cache"]["raw"]["state"],{"missing":"missing","present_empty":"empty","present":"text"}[value],task["id"] + " cache","workflow")
                        elif key == "storage_type": self.check(cell["stored"]["type_attribute"],value,task["id"] + " storage type","workflow")
                        elif key == "saved_result_freshness": self.check(cell["formula"]["cache"]["freshness"],value,task["id"] + " cache freshness","workflow")
                        elif key == "number_format": self.check(cell["style"]["number_format_code"],value,task["id"] + " format","workflow")
                        elif key == "number_format_id": self.check(cell["style"]["number_format_id"],value,task["id"] + " format ID","workflow")
                        elif key == "style_index": self.check(cell["style"]["style_index"],value,task["id"] + " style","workflow")
                        elif key == "date_system": self.check(workbook["date_system"],"excel"+value,task["id"] + " date system","workflow")
                        elif key == "duration_hours": self.check(evidence_value(cell)["value"]*24,value,task["id"] + " independently computed hours","interpretation")
                        elif key == "generated_text": self.check(f'{int(evidence_value(cell)["value"]):06d}',value,task["id"] + " independently formatted identifier","interpretation")
                        elif key == "generated_date": self.check((date(1899,12,31)+timedelta(days=int(evidence_value(cell)["value"])-1)).isoformat(),value,task["id"] + " independently interpreted date","interpretation")
                        elif key == "column_hidden": self.check(any(c["first"]<=4<=c["last"] and c["hidden"] for c in sheet["columns"]),value,task["id"] + " hidden duration column","workflow")
                        else: raise AssertionError("Unvalidated task fact: "+key)
                    if cell["formula"]:
                        self.check(cell["formula"]["cache"]["freshness"],"unknown",task["id"] + " no freshness claim","workflow")
                if "operands" in reference:
                    numbers = [evidence_value(i["data"])["value"] for i in items if i["kind"]=="cell"]
                    self.check(numbers,reference["operands"],task["id"] + " selected arithmetic operands","workflow")
                    self.check(sum(numbers),reference["sum"],task["id"] + " independent sum","interpretation")
                if "computed_difference" in reference:
                    self.check(evidence_value(actual["E6"])["value"]-evidence_value(actual["E5"])["value"],reference["computed_difference"],task["id"] + " independent difference","interpretation")
                for row in reference.get("hidden_rows",[]):
                    self.check(any(r["row"]==row and r["hidden"] for r in sheet["rows"]),True,task["id"] + " hidden row policy","workflow")
            self.task_results.append({"id":task["id"],"fixture":identifier,"kind":task["kind"],"status":"passed","checked_facts":sum(self.facts.values())-before})

    def table_task(self, task: dict, workbook: dict) -> None:
        identifier=task["fixture"]
        path=self.fixture_path(identifier)
        reference=task["reference"]
        sheet=next(s for s in workbook["sheets"] if s["name"]==reference["sheet"])
        before=len(self.commands)
        self.pages(["inspect",str(path)],task["id"]+":baseline_inspect")
        query=reference.get("title",{}).get("text","항목")
        self.pages(["find",str(path),"--query",query,"--sheet",sheet["name"]],task["id"]+":baseline_find")
        original=self.pages(["read",str(path),"--sheet",sheet["name"],"--range","A1:G11"],task["id"]+":baseline_read")
        for item in original: self.source_check(item,workbook)
        baseline=self.commands[before:]
        before=len(self.commands)
        _,tables=self.cli(["tables",str(path),"--sheet",sheet["name"]],task["id"]+":tables")
        _,markdown=self.cli(["read-table",str(path),"--sheet",sheet["name"],"--range","A1:G11"],task["id"]+":read_table")
        intervention=self.commands[before:]
        cells={c["address"]:c for c in sheet["cells"]}
        suggestions=[]
        for candidate in tables["candidates"]:
            self.check(candidate["source"]["file_hash"],workbook["source"]["sha256"],task["id"]+" inferred region original identity","citations")
            self.check(bool(candidate["uncertainty"]),True,task["id"]+" region inference identified","table")
            self.check(candidate["source"]["sheet_id"],sheet["id"],task["id"]+" region sheet","citations")
            for role in ["headers","repeated_headers","titles","units","notes","totals"]:
                for suggestion in candidate[role]:
                    suggestions.append(suggestion)
                    self.check(bool(suggestion["uncertainty"]),True,task["id"]+" tentative role","table")
                    self.check(bool(suggestion["sources"]),True,task["id"]+" role grounded","citations")
                    for source in suggestion["sources"]:
                        self.check(source["file_hash"],workbook["source"]["sha256"],task["id"]+" role hash","citations")
                        self.check(source["sheet_id"],sheet["id"],task["id"]+" role sheet","citations")
                        self.check(source["range"] in cells,True,task["id"]+" role resolves original cell","citations")
        self.check(markdown["complete_for_requested_range"],True,task["id"]+" Markdown range complete","table")
        self.check(len(markdown["cell_sources"]),77,task["id"]+" every coordinate cited","table")
        self.check({s["range"] for s in markdown["cell_sources"]}.issuperset(cells),True,task["id"]+" every stored record retained","table")
        for source in markdown["cell_sources"]:
            self.check(source["file_hash"],workbook["source"]["sha256"],task["id"]+" Markdown source hash","citations")
            self.check(source["sheet_id"],sheet["id"],task["id"]+" Markdown source sheet","citations")
        for role in ["title","unit","note"]:
            if role in reference:
                wanted=reference[role]
                self.check(any(s["text"]==wanted["text"] and any(r["range"]==wanted["address"] for r in s["sources"]) for s in suggestions),True,task["id"]+" referenced "+role,"table")
        for key in ["left","right","hidden_cells"]:
            for address,value in reference.get(key,{}).items():
                self.check(evidence_value(cells[address]),{"type":"number","value":value},task["id"]+" preserved "+address,"table")
                self.check(f'{value} [{address}]' in markdown["markdown"],True,task["id"]+" Markdown preserves "+address,"table")
        for address,value in reference.get("conflicting_units",{}).items():
            self.check(evidence_value(cells[address]),{"type":"string","value":value},task["id"]+" original unit "+address,"table")
        if reference.get("combined_extent_ambiguous"):
            self.check(any(c["conflicting_units"] and c["contains_hidden_rows"] for c in tables["candidates"]),True,task["id"]+" conflict and hidden detail flagged","table")
        for row in reference.get("hidden_rows",[]):
            self.check(f'{row} (hidden)' in markdown["markdown"],True,task["id"]+" hidden row annotation","table")
        if "blank_separator_row" in reference:
            row=reference["blank_separator_row"]
            self.check(any(c["address"].endswith(str(row)) for c in sheet["cells"]),False,task["id"]+" blank separator preserved","table")
        if reference.get("merged_values_stay_at_anchor"):
            self.check("B1" in cells or "C1" in cells,False,task["id"]+" merge does not fabricate stored cells","table")
        self.table_comparisons.append({"task":task["id"],"baseline_tool_calls":len(baseline),"baseline_response_bytes":sum(c["stdout_bytes"] for c in baseline),
            "intervention_tool_calls":len(intervention),"intervention_response_bytes":sum(c["stdout_bytes"] for c in intervention),
            "original_cell_retention":"all_verified","source_reference_resolvability":"all_verified","model_agent_quality":"not_measured"})

    def stress(self) -> None:
        path = self.fixture_path("agent-report")
        workbook = self.book("agent-report")["workbook"]
        base = ["read",str(path),"--sheet","사업비","--range","A1:D13","--page-size","3","--text-limit","16","--max-output-bytes","4096"]
        token, items = None, []
        first_token = None
        while True:
            result,response = self.cli([*base,*(["--continuation",token] if token else [])],"stress:item_pagination")
            self.check(result["stdout_bytes"]<=4096,True,"bounded page bytes including newline","stress")
            for item in response["items"]: self.source_check(item,workbook)
            self.check(response["start_index"],len(items),"continuation position","stress")
            items += response["items"]
            token = response["continuation"]
            first_token = first_token or token
            if not token:
                self.check(len(items),response["total_items"],"pagination recovered every item","stress")
                break
        self.cli([*base,"--continuation",first_token,"--exclude-hidden"],"stress:changed_request","changed_request")
        changed = self.output / "changed-input.cell"
        with zipfile.ZipFile(path) as source, zipfile.ZipFile(changed,"w") as target:
            for info in source.infolist():
                data = source.read(info.filename)
                if info.filename == "xl/worksheets/sheet1.xml": data=data.replace(b"<v>3000</v>",b"<v>3001</v>")
                target.writestr(info,data)
        self.cli(["read",str(changed),*base[2:],"--continuation",first_token],"stress:changed_input","changed_input")
        self.cli(["read",str(path),"--sheet","사업비","--range","B11","--text-offset","1"],"stress:missing_recovery_hash","missing_expected_hash")
        chunks,offset = [],0
        while True:
            args=["read",str(path),"--sheet","사업비","--range","B11","--text-limit","257","--expected-file-hash",workbook["source"]["sha256"],"--text-offset",str(offset)]
            _,response=self.cli(args,"stress:unicode_recovery")
            item=next(i for i in response["items"] if i["kind"]=="cell")
            self.source_check(item,workbook)
            window=next(w for w in item["text_windows"] if w["path"]=="/stored/value/value")
            self.check(window["offset"],offset,"Unicode chunk offset","stress")
            chunks.append(item["data"]["stored"]["value"]["value"])
            if window["next_offset"] is None: break
            offset=window["next_offset"]
        self.check("".join(chunks),"한글😀"*2000,"recover complete authored Unicode content","stress")
        self.cli(["inspect",str(path),"--max-output-bytes","1"],"stress:tiny_output","output_limit")
        visible = self.pages(["read",str(path),"--sheet","사업비","--range","B4:B6"],"stress:hidden_rows",["--exclude-hidden"])
        self.check([i["data"]["address"] for i in visible if i["kind"]=="cell"],["B4","B5"],"hidden row excluded from selected evidence","stress")
        self.cli(["read",str(path),"--sheet","보관","--range","B2","--exclude-hidden"],"stress:hidden_sheet","hidden_sheet_excluded")
        configurations=[("input", "agent-report",{"max_input_bytes":1}),("entries","limit-entries",{"max_zip_entries":10}),
            ("text","limit-text",{"max_string_bytes":1024}),("cells","sparse-bounds",{"max_cells":1}),
            ("shared_strings","cell-semantics",{"max_shared_strings":0}),("elapsed","agent-report",{"max_processing_millis":0}),
            ("xml_nodes","agent-report",{"max_xml_nodes":2}),("expanded","agent-report",{"max_expanded_bytes":1})]
        for name,fixture,configuration in configurations:
            config=self.output/("limits-"+name+".json")
            config.write_text(json.dumps(configuration))
            result,_=self.cli(["inspect",str(self.fixture_path(fixture)),"--limits",str(config)],"stress:limit_"+name,"extraction_failed")
            self.check("limit" in result.get("stderr_excerpt", "").lower(),True,name+" explicit limit message","stress")
            self.stress_results.append({"scenario":"limit_"+name,"passed":True})
        self.stress_results += [{"scenario":s,"passed":True} for s in ["pagination","changed_request","changed_input","unicode_recovery","output_budget"]]

    def scan_corpus(self) -> None:
        records=[json.loads(line) for line in (ROOT/"data/corpus/manifest.jsonl").read_text().splitlines()]
        self.expected_corpus_files = len(records)
        for index,record in enumerate(sorted(records,key=lambda r:r["sha256"]),1):
            path=ROOT/record["local_path"]
            self.check(sha256(path),record["sha256"],"corpus immutable hash","corpus")
            result,out,err=self.run([str(self.probe),str(path),"summary"],"corpus:"+record["sha256"])
            row={"sha256":record["sha256"],"file_bytes":path.stat().st_size,"elapsed_ms":result["elapsed_ms"],"peak_rss_kib":result["peak_rss_kib"],"exit_code":result["exit_code"]}
            if result["exit_code"]==0:
                data=json.loads(out)
                self.check(data["sha256"],record["sha256"],"corpus returned input identity","corpus")
                self.check(data["cells"],record["audit"]["cell_count"],"independent corpus cell inventory count","corpus")
                self.check(len(data["sheets"]),record["audit"]["sheet_count"],"independent corpus sheet inventory count","corpus")
                row.update({"outcome":data["extraction_status"],"cells":data["cells"],"coverage":dict(Counter(c["status"] for c in data["coverage"])),"diagnostic_codes":dict(Counter(data["diagnostic_codes"]))})
            else:
                message=err.decode(errors="replace")
                try: error_class=json.loads(message).get("error_class","parser_failure")
                except (ValueError,TypeError): error_class="parser_failure"
                row.update({"outcome":"external_timeout" if result["timed_out"] else "resource_limit" if error_class=="resource_limit" else "parser_failure","error":message[:1000]})
                if row["outcome"] in ["parser_failure","external_timeout"]:
                    self.failures.append(f'unexpected corpus {row["outcome"]}: {record["sha256"]}')
            self.corpus_results.append(row)
            (self.output/"corpus.json").write_text(json.dumps(self.corpus_results,ensure_ascii=False,indent=2)+"\n")
            if index%10==0 or index==len(records):
                print(json.dumps({"corpus_progress":index,"total":len(records),"outcomes":dict(Counter(r["outcome"] for r in self.corpus_results))}),flush=True)

    def install(self) -> dict:
        cargo=shutil.which("cargo") or str(Path.home()/".cargo/bin/cargo")
        command = [cargo, "metadata", "--locked", "--offline", "--no-deps", "--format-version", "1"]
        result, out, _ = self.run(command, "install_metadata")
        self.check(result["exit_code"], 0, "Cargo metadata exit", "installation")
        version = next(package["version"] for package in json.loads(out)["packages"]
                       if package["name"] == "untack-cli")
        with tempfile.TemporaryDirectory(prefix="untack-clean-install-") as directory:
            directory=Path(directory)
            command=[cargo,"install","--locked","--offline","--path",str(ROOT/"crates/untack-cli"),"--root",str(directory/"install"),"--target-dir",str(directory/"target")]
            result,_,err=self.run(command,"clean_install",timeout=300)
            self.check(result["exit_code"],0,"clean cargo install","installation")
            installed=directory/"install/bin/untack"
            result,out,_=self.run([str(installed),"--version"],"installed_version")
            self.check(result["exit_code"],0,"installed version exit","installation")
            self.check(out.decode().strip(),f"untack {version}","installed version","installation")
            result,out,err=self.run([str(installed),"read",str(self.fixture_path("agent-report")),"--sheet","사업비","--range","B8"],"installed_read")
            self.check(result["exit_code"] in [0,2],True,"installed read exit","installation")
            cell=next(i for i in json.loads(out)["items"] if i["kind"]=="cell")
            self.check(evidence_value(cell["data"]),{"type":"number","value":3000},"installed saved result","installation")
            self.check(cell["source"]["file_hash"],self.records["agent-report"]["sha256"],"installed citation","installation")
            retained = self.output / "installed-untack"
            shutil.copy2(installed, retained)
            installed_hash = sha256(installed)
            self.check(sha256(retained),installed_hash,"retained actual installed executable","installation")
            size=sum(p.stat().st_size for p in (directory/"target").rglob("*") if p.is_file())
            return {"status":"passed","fresh_target":True,"offline_registry_cache":True,"target_bytes_before_cleanup":size,"temporary_target_removed":True,
                    "installed_binary_sha256":installed_hash,"retained_installed_binary":str(retained)}

    def report(self) -> dict:
        aggregate={"status":"not_run"}
        if self.corpus_results:
            aggregate={"status":"completed" if len(self.corpus_results)==self.expected_corpus_files else "incomplete","expected_files":self.expected_corpus_files,"files":len(self.corpus_results),"outcomes":dict(Counter(r["outcome"] for r in self.corpus_results)),
                "total_elapsed_ms":round(sum(r["elapsed_ms"] for r in self.corpus_results),3),
                "max_peak_rss_kib":max(r["peak_rss_kib"] for r in self.corpus_results),
                "median_elapsed_ms":statistics.median(r["elapsed_ms"] for r in self.corpus_results),
                "failed_files":[r for r in self.corpus_results if r["outcome"] in ["parser_failure","resource_limit","external_timeout"]]}
        if sha256(self.binary) != self.provenance["binary_sha256"]: self.failures.append("CLI binary changed during validation")
        if source_fingerprints() != self.provenance["source_files"]: self.failures.append("Production source changed during validation")
        return {"protocol_version":"1","provenance":self.provenance,"binary_sha256":self.provenance["binary_sha256"],"binary_profile":self.binary_profile,
            "method":"authored facts and direct original XML checked independently; production library and real CLI compared",
            "checked_facts":dict(self.facts),"failures":self.failures,"fixtures":self.fixture_results,
            "scripted_agent_tasks":self.task_results,"model_agent_evaluation":{"status":"not_run_by_this_script","accuracy":None},
            "stress":self.stress_results,"table_comparison":self.table_comparisons,"corpus":aggregate,"raw_results_path":str(self.output.relative_to(ROOT)) if self.output.is_relative_to(ROOT) else str(self.output)}


def main() -> int:
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary",type=Path,help="Path to the CLI (defaults to target/debug/untack or target/release/untack)")
    parser.add_argument("--profile",choices=["dev","release"],
                        help="Cargo profile of the supplied CLI. By default, infer release from a release directory and use dev otherwise.")
    parser.add_argument("--output",type=Path,default=ROOT/"data/release-validation")
    parser.add_argument("--mode",choices=["fixtures","corpus","install","all"],default="fixtures")
    parser.add_argument("--require-genuine",action="store_true")
    parser.add_argument("--tests",action="store_true",help="Run required workspace tests first")
    parser.add_argument("--timeout",type=float,default=90)
    parser.add_argument("--summary",type=Path,help="Write a compact public summary only after completing this run")
    args=parser.parse_args()
    default_directory = "release" if args.profile == "release" else "debug"
    binary = args.binary or ROOT / "target" / default_directory / "untack"
    validator=Validator(binary,args.output,args.timeout,args.profile)
    report={}
    try:
        if args.tests:
            cargo=shutil.which("cargo") or str(Path.home()/".cargo/bin/cargo")
            result,_,err=validator.run([cargo,"test","--workspace","--locked"],"workspace_tests",timeout=300)
            validator.check(result["exit_code"],0,"workspace regression gate","tests")
        if args.mode in ["fixtures","all"]:
            command=["python3",str(ROOT/"scripts/check_fixtures.py"),"--require-genuine" if args.require_genuine else "--genuine"]
            result,out,err=validator.run(command,"independent_xml_oracle",timeout=120)
            validator.check(result["exit_code"],0,"independent fixture XML oracle","oracle")
            report["independent_xml_oracle"]=json.loads(out)
        if args.mode in ["fixtures","corpus","all"]:
            validator.compile_probe()
        if args.mode in ["fixtures","all"]:
            for identifier in validator.records:
                if not validator.fixture_path(identifier).is_file():
                    if args.require_genuine: raise AssertionError("Required fixture absent: "+identifier)
                    validator.fixture_results.append({"id":identifier,"status":"not_run_input_unavailable"})
                    continue
                try:
                    validator.verify_fixture(identifier)
                except (AssertionError,KeyError,StopIteration) as error:
                    validator.failures.append(f"fixture {identifier}: {error}")
                print(json.dumps({"fixture_progress":identifier,"failures":validator.failures[-1:]}),flush=True)
            validator.task_workflows(args.require_genuine)
            validator.stress()
        if args.mode in ["corpus","all"]:
            validator.scan_corpus()
        if args.mode in ["install","all"]:
            report["installation"]=validator.install()
    except Exception as error:
        validator.failures.append(type(error).__name__+": "+str(error))
    report.update(validator.report())
    (validator.output/"commands.json").write_text(json.dumps(validator.commands,ensure_ascii=False,indent=2)+"\n")
    (validator.output/"corpus.json").write_text(json.dumps(validator.corpus_results,ensure_ascii=False,indent=2)+"\n")
    (validator.output/"results.json").write_text(json.dumps(report,ensure_ascii=False,indent=2)+"\n")
    if args.summary:
        args.summary.write_text(json.dumps(report,ensure_ascii=False,indent=2)+"\n")
    print(json.dumps({"result":str(validator.output/"results.json"),"failures":validator.failures,"checked_facts":dict(validator.facts)},ensure_ascii=False),flush=True)
    return bool(validator.failures)


if __name__=="__main__":
    raise SystemExit(main())
