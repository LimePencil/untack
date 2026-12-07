mod support;

use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    process::{Command, Output},
};
use support::{TestDirectory, fixture};
use untack_core::images::sha256_hex;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn cli(operation: &str, path: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg(operation)
        .arg(path)
        .args(args)
        .output()
        .unwrap()
}

fn decode(output: &Output) -> Value {
    assert!(
        matches!(output.status.code(), Some(0 | 2)),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    assert_eq!(output.stdout.last(), Some(&b'\n'));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn caches(path: &Path, args: &[&str]) -> Value {
    decode(&cli("formula-caches", path, args))
}

fn assert_error(output: &Output, code: &str) {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], code, "{error}");
}

fn addresses(response: &Value) -> Vec<&str> {
    response["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["source"]["range"].as_str().unwrap())
        .collect()
}

#[test]
fn audit_keeps_empty_untyped_and_missing_caches_distinct() {
    let path = fixture("cell-semantics");
    let audit = caches(&path, &[]);
    let hash = sha256_hex(&fs::read(&path).unwrap());
    assert_eq!(audit["file_hash"], hash);
    assert_eq!(audit["operation"], "formula-caches");
    assert_eq!(audit["response_status"], "complete");
    assert_eq!(
        addresses(&audit),
        ["B1", "C1", "D1", "B2", "C2", "B3", "C3", "B4", "B8"]
    );
    let read = decode(&cli(
        "read",
        &path,
        &["--sheet-id", "sheet:1", "--range", "A1:F8", "--cells-only"],
    ));
    for item in audit["items"].as_array().unwrap() {
        let source = &item["source"];
        let read_item = read["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|cell| cell["source"] == *source)
            .unwrap();
        assert_eq!(item["kind"], "formula_cache");
        assert_eq!(source["sheet_id"], "sheet:1");
        assert_eq!(source["file_hash"], hash);
        assert_eq!(item["data"]["cache"], read_item["data"]["formula"]["cache"]);
    }
    for (state, expected) in [
        ("missing", &["B1"][..]),
        ("empty", &["B2", "B8"][..]),
        ("error", &["B4"][..]),
        ("value", &["C1", "D1", "C2", "B3", "C3"][..]),
    ] {
        let filtered = caches(&path, &["--state", state]);
        assert_eq!(addresses(&filtered), expected);
        assert!(filtered["items"].as_array().unwrap().iter().all(|item| {
            item["data"]["state"] == state && item["data"]["cache"]["freshness"] == "unknown"
        }));
    }
    let empty = caches(&path, &["--state", "empty"]);
    assert_eq!(
        empty["items"][0]["data"]["cache"]["value"],
        json!({"type":"string","value":""})
    );
    assert!(empty["items"][1]["data"]["cache"]["value"].is_null());
}

#[test]
fn native_hancell_caches_cite_saved_numbers_errors_and_empty_strings() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/ledger-native.cell");
    let hash = sha256_hex(&fs::read(&path).unwrap());
    let audit = caches(&path, &["--sheet-id", "sheet2"]);
    assert_eq!(audit["response_status"], "complete");
    for (address, state, raw, value) in [
        (
            "E8",
            "value",
            json!({"state":"text","text":"12.5"}),
            json!({"type":"number","value":12.5}),
        ),
        (
            "E10",
            "error",
            json!({"state":"text","text":"#DIV/0!"}),
            json!({"type":"error","value":"#DIV/0!"}),
        ),
        (
            "F10",
            "empty",
            json!({"state":"empty"}),
            json!({"type":"string","value":""}),
        ),
    ] {
        let item = audit["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["source"]["range"] == address)
            .unwrap();
        assert_eq!(
            item["source"],
            json!({"file_hash":hash,"sheet_id":"sheet2","range":address})
        );
        assert_eq!(
            item["data"],
            json!({"state":state,"cache":{"raw":raw,"value":value,"freshness":"unknown"}})
        );
    }
}

#[test]
fn selectors_include_hidden_archive_until_visibility_excludes_it() {
    let path = fixture("settlement");
    let all = caches(&path, &[]);
    assert_eq!(addresses(&all), ["B2", "B3", "C3"]);
    let by_name = caches(&path, &["--sheet", "Archive"]);
    assert_eq!(by_name, caches(&path, &["--sheet-id", "sheet:2"]));
    assert_eq!(addresses(&by_name), ["B3", "C3"]);
    assert_eq!(addresses(&caches(&path, &["--exclude-hidden"])), ["B2"]);
    assert_error(
        &cli(
            "formula-caches",
            &path,
            &["--sheet", "Archive", "--exclude-hidden"],
        ),
        "hidden_sheet_excluded",
    );
    assert_error(
        &cli("formula-caches", &path, &["--sheet-id", "Archive"]),
        "unknown_sheet",
    );
}

#[test]
fn continuations_bind_the_state_operation_and_original_workbook() {
    let path = fixture("cell-semantics");
    let flags = ["--state", "value", "--page-size", "2"];
    let page = caches(&path, &flags);
    assert_eq!(addresses(&page), ["C1", "D1"]);
    let token = page["continuation"].as_str().unwrap();
    let next = caches(
        &path,
        &[flags.as_slice(), &["--continuation", token]].concat(),
    );
    assert_eq!(next["start_index"], 2);
    assert_eq!(addresses(&next), ["C2", "B3"]);
    let next_token = next["continuation"].as_str().unwrap();
    let last = caches(
        &path,
        &[flags.as_slice(), &["--continuation", next_token]].concat(),
    );
    assert_eq!(addresses(&last), ["C3"]);
    assert!(last["continuation"].is_null());
    assert_error(
        &cli(
            "formula-caches",
            &path,
            &[
                "--state",
                "missing",
                "--page-size",
                "2",
                "--continuation",
                token,
            ],
        ),
        "changed_request",
    );
    assert_error(
        &cli(
            "find",
            &path,
            &["--query", "1", "--page-size", "2", "--continuation", token],
        ),
        "changed_request",
    );
    assert_error(
        &cli(
            "formula-caches",
            &fixture("settlement"),
            &[flags.as_slice(), &["--continuation", token]].concat(),
        ),
        "changed_input",
    );
}

#[test]
fn saved_cache_text_uses_bounded_windows_and_requires_the_original_hash() {
    let path = fixture("cell-semantics");
    let args = ["--state", "error", "--text-limit", "3"];
    let output = cli("formula-caches", &path, &args);
    let first = decode(&output);
    let item = &first["items"][0];
    assert_eq!(item["data"]["state"], "error");
    assert_eq!(item["data"]["cache"]["raw"]["text"], "#DI");
    assert_eq!(item["data"]["cache"]["value"]["value"], "#DI");
    assert_eq!(item["text_windows"][0]["original_path"], "/cache/raw/text");
    assert_eq!(item["text_windows"][0]["next_offset"], 3);
    let limit = output.stdout.len().to_string();
    let exact = cli(
        "formula-caches",
        &path,
        &[args.as_slice(), &["--max-output-bytes", &limit]].concat(),
    );
    assert_eq!(exact.stdout, output.stdout);
    let small = (output.stdout.len() - 1).to_string();
    assert_error(
        &cli(
            "formula-caches",
            &path,
            &[args.as_slice(), &["--max-output-bytes", &small]].concat(),
        ),
        "output_limit",
    );

    let recover = [args.as_slice(), &["--text-offset", "3"]].concat();
    assert_error(
        &cli("formula-caches", &path, &recover),
        "missing_expected_hash",
    );
    let wrong = "0".repeat(64);
    assert_error(
        &cli(
            "formula-caches",
            &path,
            &[recover.as_slice(), &["--expected-file-hash", &wrong]].concat(),
        ),
        "changed_input",
    );
    let hash = first["file_hash"].as_str().unwrap();
    let second = caches(
        &path,
        &[recover.as_slice(), &["--expected-file-hash", hash]].concat(),
    );
    assert_eq!(second["items"][0]["data"]["cache"]["raw"]["text"], "V/0");
    assert_eq!(second["items"][0]["source"], item["source"]);
}

#[test]
fn sparse_visibility_and_missing_shared_followers_use_the_original_records() {
    let directory = TestDirectory::new("untack-formula-audit");
    let path = directory.path.join("visible-caches.xlsx");
    let mut source = ZipArchive::new(File::open(fixture("cell-semantics")).unwrap()).unwrap();
    let mut zip = ZipWriter::new(File::create(&path).unwrap());
    for index in 0..source.len() {
        let mut part = source.by_index(index).unwrap();
        let name = part.name().unwrap().into_owned();
        zip.start_file(&name, SimpleFileOptions::default()).unwrap();
        if name == "xl/worksheets/sheet1.xml" {
            let mut xml = String::new();
            part.read_to_string(&mut xml).unwrap();
            let xml = xml
                .replace(
                    "<sheetData>",
                    r#"<cols><col min="4" max="4" hidden="1"/></cols><sheetData>"#,
                )
                .replace(r#"<row r="2">"#, r#"<row r="2" hidden="1">"#)
                .replace(
                    r#"<c r="C2"><f t="shared" si="0"/><v>1</v></c>"#,
                    r#"<c r="C2"><f t="shared" si="0"/></c>"#,
                )
                .replace(
                    r#"<c r="B3"><f>1-1</f><v>0</v></c>"#,
                    r#"<c r="B3"><f>1-1</f><v>invalid number</v></c>"#,
                );
            zip.write_all(xml.as_bytes()).unwrap();
        } else {
            io::copy(&mut part, &mut zip).unwrap();
        }
    }
    zip.finish().unwrap();

    let missing = caches(&path, &["--state", "missing"]);
    assert_eq!(addresses(&missing), ["B1", "C2"]);
    assert!(missing["items"][1]["data"]["cache"]["value"].is_null());
    let visible = caches(&path, &["--exclude-hidden"]);
    assert_eq!(addresses(&visible), ["B1", "C1", "B3", "C3", "B4", "B8"]);
    assert_eq!(visible["items"][2]["data"]["state"], "value");
    assert_eq!(
        visible["items"][2]["data"]["cache"]["raw"]["text"],
        "invalid number"
    );
    assert_ne!(
        visible["items"][2]["data"]["cache"]["value"]["type"],
        "number"
    );
}
