mod support;

use serde_json::{Value, json};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use support::{TestDirectory, fixture as synthetic};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn fixture() -> PathBuf {
    synthetic("agent-report")
}
fn session(input: &[u8], args: &[&str]) -> Output {
    session_at(&fixture(), input, args)
}
fn session_at(path: &Path, input: &[u8], args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("session")
        .arg(path)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn formula_cache_pages_exchange_tokens_with_one_shot_queries() {
    let path = synthetic("cell-semantics");
    let one_shot = |continuation: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_untack"));
        command.arg("formula-caches").arg(&path).args([
            "--sheet-id",
            "sheet:1",
            "--state",
            "empty",
            "--page-size",
            "1",
        ]);
        if let Some(token) = continuation {
            command.args(["--continuation", token]);
        }
        command.output().unwrap()
    };
    let first = one_shot(None);
    assert_eq!(first.status.code(), Some(2));
    let page: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(page["items"][0]["source"]["range"], "B2");

    let mut request = json!({"operation":"formula-caches", "sheet_id":"sheet:1", "state":"empty",
        "options":{"page_size":1}});
    let first_request = format!("{request}\n");
    request["options"]["continuation"] = page["continuation"].clone();
    let output = session_at(&path, format!("{first_request}{request}\n").as_bytes(), &[]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stderr.is_empty());
    let mut replies = output.stdout.split_inclusive(|byte| *byte == b'\n');
    let first_reply = replies.next().unwrap();
    assert_eq!(first_reply, first.stdout);
    let session_page: Value = serde_json::from_slice(first_reply).unwrap();
    let last = one_shot(session_page["continuation"].as_str());
    assert_eq!(last.status.code(), Some(2));
    assert_eq!(replies.next().unwrap(), last.stdout);
    assert!(replies.next().is_none());
    let page: Value = serde_json::from_slice(&last.stdout).unwrap();
    assert_eq!(page["items"][0]["source"]["range"], "B8");
    assert_eq!(page["extraction_status"], "partial");
    assert_eq!(page["response_status"], "complete");
    assert!(page["continuation"].is_null());
}

#[test]
fn invalid_formula_cache_requests_leave_the_session_usable() {
    let requests = concat!(
        "{\"operation\":\"formula-caches\",\"state\":\"recalculated\"}\n",
        "{\"operation\":\"formula-caches\",\"state\":{\"missing\":null}}\n",
        "{\"operation\":\"formula-caches\",\"state\":{\"missing\":{}}}\n",
        "{\"operation\":\"formula-caches\",\"sheet\":\"Meaning\",\"sheet_id\":\"sheet:1\"}\n",
        "{\"operation\":\"formula-caches\",\"options\":{\"max_output_bytes\":0}}\n",
        "{\"operation\":\"formula-caches\",\"sheet_id\":\"sheet:1\",\"state\":\"missing\"}\n",
    );
    let output = session_at(&synthetic("cell-semantics"), requests.as_bytes(), &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    let lines: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 6);
    for line in &lines[..4] {
        assert_eq!(line["error"]["code"], "invalid_request");
    }
    assert_eq!(lines[4]["error"]["code"], "invalid_limit");
    assert_eq!(lines[5]["operation"], "formula-caches");
    assert_eq!(lines[5]["total_items"], 1);
    assert_eq!(lines[5]["items"][0]["source"]["range"], "B1");
}

#[test]
fn session_named_reads_exchange_pages_with_the_same_physical_range() {
    let path = fixture();
    let one_shot = |selection: &[&str], token: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_untack"));
        command
            .arg("read")
            .arg(&path)
            .args(["--sheet-id", "sheet:1", "--page-size", "1", "--cells-only"])
            .args(selection);
        if let Some(token) = token {
            command.args(["--continuation", token]);
        }
        command.output().unwrap()
    };
    let first = one_shot(&["--defined-name", "BudgetRecords"], None);
    assert_eq!(first.status.code(), Some(2));
    let first_response: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first_response["items"][0]["source"]["range"], "B4");
    let token = first_response["continuation"].as_str().unwrap();
    let last = one_shot(&["--range", "B4:B5"], Some(token));
    assert_eq!(last.status.code(), Some(0));
    let last_response: Value = serde_json::from_slice(&last.stdout).unwrap();
    assert_eq!(last_response["items"][0]["source"]["range"], "B5");

    let mut request = json!({"operation":"read", "sheet_id":"sheet:1", "cells_only":true,
        "defined_name":"BudgetRecords", "options":{"page_size":1}});
    let first_request = request.clone();
    request["options"]["continuation"] = json!(token);
    let mut conflict = request.clone();
    conflict["range"] = json!("B4:B5");
    let mut wrong_name = request.clone();
    wrong_name["defined_name"] = json!("LocalReserve");
    let lines = [first_request, conflict, wrong_name, request]
        .map(|line| format!("{line}\n"))
        .concat();
    let output = session_at(&path, lines.as_bytes(), &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    let replies: Vec<_> = output
        .stdout
        .split_inclusive(|byte| *byte == b'\n')
        .collect();
    assert_eq!(replies.len(), 4);
    assert_eq!(replies[0], first.stdout);
    for (line, code) in [
        (replies[1], "invalid_request"),
        (replies[2], "changed_request"),
    ] {
        let error: Value = serde_json::from_slice(line).unwrap();
        assert_eq!(error["error"]["code"], code);
    }
    assert_eq!(replies[3], last.stdout);
}

fn chunk_page(path: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("chunks")
        .arg(path)
        .args(args)
        .output()
        .unwrap()
}

fn one_shot_find(path: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("find")
        .arg(path)
        .args(args)
        .output()
        .unwrap()
}

fn inspect(path: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("inspect")
        .arg(path)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn session_inspect_selection_exchanges_tokens_with_one_shot_on_its_snapshot() {
    let directory = TestDirectory::new("untack-session-inspect-selection");
    let path = directory.path.join("book.cell");
    std::fs::copy(fixture(), &path).unwrap();
    let flags = [
        "--sheet-id",
        "sheet:2",
        "--kind",
        "sheet",
        "--kind",
        "preview_cell",
        "--preview-cells",
        "1",
        "--page-size",
        "1",
    ];
    let one_shot = inspect(&path, &flags);
    assert_eq!(one_shot.status.code(), Some(2));
    let one_shot_page: Value = serde_json::from_slice(&one_shot.stdout).unwrap();
    let one_shot_token = one_shot_page["continuation"].as_str().unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("session")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut send = |request: &Value| {
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
        let mut line = Vec::new();
        assert_ne!(output.read_until(b'\n', &mut line).unwrap(), 0);
        line
    };

    let default = inspect(&path, &["--page-size", "1"]);
    assert_eq!(default.status.code(), Some(2));
    let mut request = json!({"operation":"inspect", "options":{"page_size":1}});
    assert_eq!(send(&request), default.stdout);
    request["kinds"] = json!([]);
    assert_eq!(send(&request), default.stdout);

    let mut request = json!({"operation":"inspect", "sheet_id":"sheet:2", "preview_cells":1,
        "kinds":["preview_cell", "sheet", "preview_cell"], "options":{"page_size":1}});
    let first = send(&request);
    assert_eq!(first, one_shot.stdout);
    let first: Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(first["total_items"], 2);
    assert_eq!(first["items"][0]["data"]["visibility"], "hidden");
    let token = first["continuation"].as_str().unwrap();
    let resumed = inspect(&path, &[&flags[..], &["--continuation", token]].concat());
    assert_eq!(resumed.status.code(), Some(0));

    std::fs::remove_file(&path).unwrap();
    request["options"]["continuation"] = json!(one_shot_token);
    request["kinds"] = json!(["sheet", "preview_cell"]);
    let last = send(&request);
    assert_eq!(last, resumed.stdout);
    let last: Value = serde_json::from_slice(&last).unwrap();
    assert_eq!(last["items"][0]["kind"], "preview_cell");
    assert_eq!(last["items"][0]["source"]["sheet_id"], "sheet:2");
    assert_eq!(last["items"][0]["source"]["file_hash"], first["file_hash"]);
    assert_eq!(last["continuation"], Value::Null);

    let mut same_sheet_by_name_or_id = request.clone();
    let fields = same_sheet_by_name_or_id.as_object_mut().unwrap();
    let id = fields.remove("sheet_id").unwrap();
    fields.insert("sheet".into(), id);
    for changed in [same_sheet_by_name_or_id, {
        let mut changed = request.clone();
        changed["kinds"] = json!(["sheet", "Preview_Cell"]);
        changed
    }] {
        let error: Value = serde_json::from_slice(&send(&changed)).unwrap();
        assert_eq!(error["error"]["code"], "changed_request");
    }
    assert_eq!(send(&request), resumed.stdout);
    drop(input);
    assert_eq!(child.wait().unwrap().code(), Some(1));
}

#[test]
fn session_inspect_selection_obeys_native_sheet_scope_and_exact_response_limits() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/ledger-native.cell");
    let args = [
        "--sheet",
        "Ledger",
        "--kind",
        "sheet",
        "--preview-cells",
        "0",
        "--exclude-hidden",
    ];
    let one_shot = inspect(&path, &args);
    assert_eq!(one_shot.status.code(), Some(2));
    assert!(one_shot.stderr.is_empty());
    let expected: Value = serde_json::from_slice(&one_shot.stdout).unwrap();
    assert_eq!(expected["total_items"], 1);
    assert_eq!(expected["items"][0]["data"]["name"], "Ledger");
    assert_eq!(expected["items"][0]["source"]["sheet_id"], "sheet2");

    let cap = one_shot.stdout.len();
    let valid = json!({"operation":"inspect", "sheet":"Ledger", "kinds":["sheet"], "preview_cells":0,
        "options":{"include_hidden":false, "max_output_bytes":cap}});
    let mut short = valid.clone();
    short["options"]["max_output_bytes"] = json!(cap - 1);
    let requests = [
        valid.clone(),
        short,
        json!({"operation":"inspect", "sheet":"Ledger", "sheet_id":"sheet2"}),
        json!({"operation":"inspect", "kinds":"sheet"}),
        json!({"operation":"inspect", "sheet_id":"Ledger"}),
        json!({"operation":"inspect", "sheet":"Private Notes", "options":{"include_hidden":false}}),
        json!({"operation":"inspect", "sheet":"Ledger", "options":{"expected_file_hash":"0".repeat(64)}}),
        json!({"operation":"inspect", "sheet":"Ledger", "options":{"max_output_bytes":8388609}}),
        json!({"operation":"inspect", "sheet":"Ledger", "kinds":["Sheet"]}),
        valid,
    ];
    let input = requests
        .iter()
        .map(|request| format!("{request}\n"))
        .collect::<String>();
    let result = session_at(&path, input.as_bytes(), &[]);
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stderr.is_empty());
    let lines: Vec<_> = result
        .stdout
        .split_inclusive(|byte| *byte == b'\n')
        .collect();
    assert_eq!(lines.len(), requests.len());
    assert_eq!(lines[0], one_shot.stdout);
    for (line, code) in lines[1..8].iter().zip([
        "output_limit",
        "invalid_request",
        "invalid_request",
        "unknown_sheet",
        "hidden_sheet_excluded",
        "changed_input",
        "invalid_limit",
    ]) {
        let error: Value = serde_json::from_slice(line).unwrap();
        assert_eq!(error["error"]["code"], code, "{error}");
    }
    let empty: Value = serde_json::from_slice(lines[8]).unwrap();
    assert_eq!(empty["items"], json!([]));
    assert_eq!(empty["total_items"], 0);
    assert_eq!(lines[9], one_shot.stdout);
}

fn links(path: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("links")
        .arg(path)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn links_exchange_one_shot_tokens_and_keep_the_live_snapshot() {
    let directory = TestDirectory::new("untack-session-links");
    let path = directory.path.join("book.cell");
    std::fs::copy(fixture(), &path).unwrap();
    let options = ["--sheet-id", "sheet:1", "--page-size", "1"];
    let one_shot = links(&path, &options);
    assert_eq!(one_shot.status.code(), Some(2));
    let one_shot_page: Value = serde_json::from_slice(&one_shot.stdout).unwrap();
    let one_shot_token = one_shot_page["continuation"].as_str().unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("session")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut send = |request: &Value| {
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
        let mut line = Vec::new();
        assert_ne!(output.read_until(b'\n', &mut line).unwrap(), 0);
        line
    };
    let mut request = json!({"operation":"links", "sheet_id":"sheet:1", "options":{"page_size":1}});
    let first = send(&request);
    assert_eq!(first, one_shot.stdout);
    let page: Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(page["items"][0]["source"]["range"], "A12");
    let token = page["continuation"].as_str().unwrap();
    let resumed = links(&path, &[&options[..], &["--continuation", token]].concat());
    assert_eq!(resumed.status.code(), Some(0));

    std::fs::remove_file(&path).unwrap();
    request["options"]["continuation"] = json!(one_shot_token);
    let second = send(&request);
    assert_eq!(second, resumed.stdout);
    let next: Value = serde_json::from_slice(&second).unwrap();
    assert_eq!(next["items"][0]["source"]["range"], "A13");
    assert_eq!(next["items"][0]["data"]["location"], "'보관'!B2");
    assert_eq!(next["continuation"], Value::Null);
    let sheets: Value = serde_json::from_slice(&send(&json!({"operation":"sheets"}))).unwrap();
    assert_eq!(next["items"][0]["source"]["file_hash"], sheets["file_hash"]);
    drop(input);
    assert_eq!(child.wait().unwrap().code(), Some(2));
}

#[test]
fn links_respect_windows_hashes_and_exact_page_caps_after_invalid_requests() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    for (name, hash, id) in [
        (
            "ledger-native.cell",
            "14a19d17da924abe2e47be16cdff3305e51b61045cd0367f1ed62e5f6b893951",
            "sheet2",
        ),
        (
            "ledger-ooxml.cell",
            "9ce219274647702c97adbdf0d2de85736f6e3671d0e56da8cdbb2ba530894615",
            "sheet:2",
        ),
    ] {
        let path = directory.join(name);
        let query = "invalid/untack";
        let args = [
            "--sheet",
            "Ledger",
            "--query",
            query,
            "--exclude-hidden",
            "--text-limit",
            "5",
            "--text-offset",
            "8",
            "--expected-file-hash",
            hash,
        ];
        let one_shot = links(&path, &args);
        assert_eq!(one_shot.status.code(), Some(2));
        assert!(one_shot.stderr.is_empty());
        let response: Value = serde_json::from_slice(&one_shot.stdout).unwrap();
        assert_eq!(response["include_hidden"], false);
        assert_eq!(response["total_items"], 1);
        let item = &response["items"][0];
        assert_eq!(
            item["source"],
            json!({"file_hash":hash, "sheet_id":id, "range":"B14"})
        );
        assert_eq!(item["data"]["target"], "examp");
        assert!(
            item["text_windows"]
                .as_array()
                .unwrap()
                .iter()
                .any(|window| {
                    window["path"] == "/target"
                        && window["offset"] == 8
                        && window["next_offset"] == 13
                })
        );

        let exact = one_shot.stdout.len();
        let good = json!({"operation":"links", "sheet":"Ledger", "query":query, "options":{
            "include_hidden":false, "text_limit":5, "text_offset":8,
            "expected_file_hash":hash, "max_output_bytes":exact,
        }});
        let mut short = good.clone();
        short["options"]["max_output_bytes"] = json!(exact - 1);
        let requests = [
            good.clone(),
            short,
            json!({"operation":"links", "query":""}),
            json!({"operation":"links", "sheet":"Ledger", "sheet_id":id}),
            json!({"operation":"links", "sheet":"Private Notes", "options":{"include_hidden":false}}),
            json!({"operation":"links", "options":{"expected_file_hash":"00".repeat(32)}}),
            json!({"operation":"links", "options":{"text_offset":8}}),
            json!({"operation":"links", "options":{"max_output_bytes":0}}),
            good,
        ];
        let input = requests
            .iter()
            .map(|request| format!("{request}\n"))
            .collect::<String>();
        let result = session_at(&path, input.as_bytes(), &[]);
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stderr.is_empty());
        let lines: Vec<_> = result
            .stdout
            .split_inclusive(|byte| *byte == b'\n')
            .collect();
        assert_eq!(lines.len(), requests.len());
        assert_eq!(lines[0], one_shot.stdout);
        for (line, code) in lines[1..8].iter().zip([
            "output_limit",
            "empty_query",
            "invalid_request",
            "hidden_sheet_excluded",
            "changed_input",
            "missing_expected_hash",
            "invalid_limit",
        ]) {
            let error: Value = serde_json::from_slice(line).unwrap();
            assert_eq!(error["error"]["code"], code, "{error}");
        }
        assert_eq!(lines[8], one_shot.stdout);
    }
}

#[test]
fn session_sheet_pages_exchange_tokens_with_one_shot_and_retain_the_snapshot() {
    let directory = TestDirectory::new("untack-session-sheet-pages");
    let path = directory.path.join("snapshot.cell");
    std::fs::copy(fixture(), &path).unwrap();
    let one_shot = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_untack"))
            .arg("sheets")
            .arg(&path)
            .args(args)
            .output()
            .unwrap()
    };
    let expected = one_shot(&["--page-size", "1"]);
    assert_eq!(expected.status.code(), Some(2));

    let mut child = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("session")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut send = |request: &Value| {
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
        let mut line = Vec::new();
        assert_ne!(output.read_until(b'\n', &mut line).unwrap(), 0);
        line
    };
    let first = send(&json!({
        "operation": "sheets", "page_size": 1, "max_output_bytes": expected.stdout.len(),
    }));
    assert_eq!(first, expected.stdout);
    let first: Value = serde_json::from_slice(&first).unwrap();
    let first_token = first["continuation"].as_str().unwrap();
    let second = one_shot(&["--page-size", "1", "--continuation", first_token]);
    assert_eq!(second.status.code(), Some(2));
    let second_page: Value = serde_json::from_slice(&second.stdout).unwrap();
    let second_token = second_page["continuation"].as_str().unwrap();
    let last = one_shot(&["--page-size", "1", "--continuation", second_token]);
    assert_eq!(last.status.code(), Some(0));
    let last_page: Value = serde_json::from_slice(&last.stdout).unwrap();
    assert_eq!(last_page["start_index"], 2);
    assert_eq!(last_page["sheets"][0]["visibility"], "very_hidden");
    assert!(last_page["continuation"].is_null());

    std::fs::copy(synthetic("cell-semantics"), &path).unwrap();
    let resume =
        |token: &str| json!({"operation": "sheets", "page_size": 1, "continuation": token});
    assert_eq!(send(&resume(first_token)), second.stdout);
    assert_eq!(send(&resume(second_token)), last.stdout);
    drop(input);
    assert_eq!(child.wait().unwrap().code(), Some(2));

    let changed = session_at(&path, format!("{}\n", resume(first_token)).as_bytes(), &[]);
    assert_eq!(changed.status.code(), Some(1));
    assert!(changed.stderr.is_empty());
    let error: Value = serde_json::from_slice(&changed.stdout).unwrap();
    assert_eq!(error["error"]["code"], "changed_input");
}

#[test]
fn inventory_hash_guard_failure_leaves_the_snapshot_usable() {
    let path = fixture();
    let plain = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("sheets")
        .arg(&path)
        .args(["--page-size", "1"])
        .output()
        .unwrap();
    assert_eq!(plain.status.code(), Some(2));
    let first: Value = serde_json::from_slice(&plain.stdout).unwrap();
    let mut request = json!({"operation":"sheets", "page_size":1,
        "expected_file_hash":"0".repeat(64)});
    let stale = format!("{request}\n");
    request["expected_file_hash"] = first["file_hash"].clone();
    let response = session_at(&path, format!("{stale}{request}\n").as_bytes(), &[]);
    assert_eq!(response.status.code(), Some(1));
    assert!(response.stderr.is_empty());
    let mut lines = response.stdout.split_inclusive(|byte| *byte == b'\n');
    let error: Value = serde_json::from_slice(lines.next().unwrap()).unwrap();
    assert_eq!(error["error"]["code"], "changed_input");
    assert_eq!(lines.next().unwrap(), plain.stdout);
    assert!(lines.next().is_none());
}

#[test]
fn session_sheet_page_errors_allow_later_inventory_and_cell_requests() {
    let cases = [
        (
            json!({"operation": "sheets", "continuation": "bad"}),
            "invalid_request",
        ),
        (
            json!({"operation": "sheets", "page_size": 0}),
            "invalid_request",
        ),
        (
            json!({"operation": "sheets", "page_size": 1001}),
            "invalid_limit",
        ),
        (
            json!({"operation": "sheets", "page_size": 1, "max_output_bytes": 1}),
            "output_limit",
        ),
        (
            json!({"operation": "sheets", "page_size": 1, "continuation": "bad"}),
            "invalid_continuation",
        ),
    ];
    let requests: String = cases
        .iter()
        .map(|(request, _)| format!("{request}\n"))
        .chain([
            "{\"operation\":\"sheets\",\"page_size\":1,\"include_hidden\":false}\n".into(),
            "{\"operation\":\"read\",\"sheet_id\":\"sheet:1\",\"range\":\"A1\",\"cells_only\":true}\n".into(),
        ])
        .collect();
    let result = session(requests.as_bytes(), &[]);
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stderr.is_empty());
    let replies = serde_json::Deserializer::from_slice(&result.stdout)
        .into_iter::<Value>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(replies.len(), cases.len() + 2);
    for (reply, (_, error)) in replies.iter().zip(&cases) {
        assert_eq!(reply["error"]["code"], *error);
    }
    let [inventory, read] = &replies[cases.len()..] else {
        unreachable!()
    };
    assert_eq!(inventory["schema_version"], "untack.sheets.page.v1");
    assert_eq!(inventory["total_items"], 1);
    assert_eq!(inventory["sheets"][0]["name"], "사업비");
    assert_eq!(inventory["include_hidden"], false);
    assert!(inventory["continuation"].is_null());
    assert_eq!(read["items"][0]["source"]["sheet_id"], "sheet:1");
    assert_eq!(read["file_hash"], inventory["file_hash"]);
}

#[test]
fn session_axis_ranges_exchange_continuations_with_expanded_ranges() {
    let path = synthetic("sparse-bounds");
    let run = |request: &Value| session_at(&path, format!("{request}\n").as_bytes(), &[]);
    for (mut axis, option_path) in [
        (
            json!({"operation":"read","sheet_id":"sheet:1","range":"$a:$XFD","cells_only":true,
            "options":{"page_size":1}}),
            "/options",
        ),
        (
            json!({"operation":"chunks","sheet_id":"sheet:1","range":"$1:$1048576",
                "page_size":1,"chunk_bytes":8}),
            "",
        ),
    ] {
        let mut explicit = axis.clone();
        explicit["range"] = json!("A1:XFD1048576");
        let first = run(&axis);
        assert_eq!(first.status.code(), Some(2));
        assert!(first.stderr.is_empty());
        assert_eq!(first.stdout, run(&explicit).stdout);
        let page: Value = serde_json::from_slice(&first.stdout).unwrap();
        let token = &page["continuation"];
        assert!(token.is_string());
        axis.pointer_mut(option_path).unwrap()["continuation"] = token.clone();
        explicit.pointer_mut(option_path).unwrap()["continuation"] = token.clone();
        let last = run(&axis);
        assert_eq!(last.status.code(), Some(0));
        assert_eq!(last.stdout, run(&explicit).stdout);
    }
}

#[test]
fn plain_chunks_skip_only_styled_blanks_and_preserve_session_pages() {
    let directory = TestDirectory::new("untack-styled-chunks");
    let path = directory.path.join("sparse.xlsx");
    let mut source = ZipArchive::new(fs::File::open(synthetic("settlement")).unwrap()).unwrap();
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    for index in 0..source.len() {
        let mut part = source.by_index(index).unwrap();
        let name = part.name().unwrap();
        zip.start_file(name.as_ref(), SimpleFileOptions::default())
            .unwrap();
        if name == "xl/worksheets/sheet1.xml" {
            zip.write_all(
                br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                <sheetData>
                  <row r="1"><c r="A1" s="0"><v>0</v></c><c r="B1" s="1"/>
                    <c r="C1" t="inlineStr"><is><t/></is></c><c r="D1" t="str"><f>""</f><v/></c>
                    <c r="E1" s="1"/><c r="F1" s="1"/><c r="G1" s="1"/></row>
                  <row r="2" hidden="1"><c r="A2" s="1"/><c r="B2" s="0"><v>-0.0</v></c></row>
                </sheetData></worksheet>"#,
            )
            .unwrap();
        } else {
            io::copy(&mut part, &mut zip).unwrap();
        }
    }
    zip.finish().unwrap();

    let stream = chunk_page(&path, &["--exclude-hidden"]);
    assert_eq!(stream.status.code(), Some(0));
    let record: Value = serde_json::from_slice(&stream.stdout).unwrap();
    assert_eq!(record["text"], "0\t[empty string]\t[empty saved result]");
    assert_eq!(record["cells"][0]["address"], "A1");
    assert_eq!(record["cells"][1]["address"], "C1");
    assert_eq!(record["cells"][2]["address"], "D1");
    assert_eq!(record["cells"][2]["formula_cache"]["state"], "empty");

    let page = chunk_page(&path, &["--page-size", "1"]);
    let session = session_at(&path, b"{\"operation\":\"chunks\",\"page_size\":1}\n", &[]);
    assert_eq!(page.status.code(), Some(2));
    assert_eq!(session.stdout, page.stdout);
    let first: Value = serde_json::from_slice(&page.stdout).unwrap();
    assert_eq!(first["records"][0]["cells"][3]["row_hidden"], true);
    assert!(
        first["records"][0]["text"]
            .as_str()
            .unwrap()
            .ends_with("-0.0")
    );

    let limits = directory.path.join("limits.json");
    fs::write(&limits, r#"{"max_cells":13}"#).unwrap();
    let failed = chunk_page(&path, &["--limits", limits.to_str().unwrap()]);
    assert_eq!(failed.status.code(), Some(1));
    assert!(failed.stdout.is_empty());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("cells: 14 > 13"));
}

#[test]
fn session_and_one_shot_chunk_pages_exchange_tokens_during_a_live_session() {
    let path = fixture();
    let mut child = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("session")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut send = |request: &Value| {
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
        let mut line = Vec::new();
        assert_ne!(output.read_until(b'\n', &mut line).unwrap(), 0);
        line
    };

    let sheets: Value = serde_json::from_slice(&send(&json!({"operation":"sheets"}))).unwrap();
    let sheet_id = sheets["sheets"][0]["id"].as_str().unwrap();
    let mut session_args = json!({"operation":"chunks","sheet_id":sheet_id,
        "range":"$a$1:$d$10","page_size":1,"chunk_bytes":32});
    let one_shot_args = [
        "--sheet",
        sheet_id,
        "--range",
        "A1:D10",
        "--chunk-bytes",
        "32",
    ];
    let first = send(&session_args);
    let one_shot = chunk_page(&path, &[&one_shot_args[..], &["--page-size", "1"]].concat());
    assert_eq!(one_shot.status.code(), Some(2));
    assert_eq!(first, one_shot.stdout);
    let page: Value = serde_json::from_slice(&first).unwrap();
    let token = page["continuation"].as_str().unwrap();

    let read = send(&json!({"operation":"read","sheet":sheet_id,
        "range":page["records"][0]["cells"][0]["address"],"cells_only":true}));
    let read: Value = serde_json::from_slice(&read).unwrap();
    assert_eq!(read["items"][0]["source"]["file_hash"], page["file_hash"]);

    let next = chunk_page(
        &path,
        &[
            &one_shot_args[..],
            &["--page-size", "2", "--continuation", token],
        ]
        .concat(),
    );
    assert_eq!(next.status.code(), Some(2));
    session_args["continuation"] = json!(token);
    session_args["page_size"] = json!(2);
    assert_eq!(send(&session_args), next.stdout);
    let next: Value = serde_json::from_slice(&next.stdout).unwrap();
    let token = next["continuation"].as_str().unwrap();
    session_args["continuation"] = json!(token);
    session_args["page_size"] = json!(1000);
    session_args["max_output_bytes"] = json!(65536);
    let last = send(&session_args);
    let one_shot = chunk_page(
        &path,
        &[
            &one_shot_args[..],
            &[
                "--page-size",
                "1000",
                "--continuation",
                token,
                "--max-output-bytes",
                "65536",
            ],
        ]
        .concat(),
    );
    assert_eq!(one_shot.status.code(), Some(0));
    assert_eq!(last, one_shot.stdout);
    drop(input);
    assert_eq!(child.wait().unwrap().code(), Some(2));
}

#[test]
fn chunk_session_rejects_a_mismatched_hash_and_resumes_the_same_snapshot() {
    let path = synthetic("settlement");
    let first = chunk_page(&path, &["--page-size", "1"]);
    assert_eq!(first.status.code(), Some(2));
    let page: Value = serde_json::from_slice(&first.stdout).unwrap();
    let token = page["continuation"].as_str().unwrap();
    let next = chunk_page(&path, &["--page-size", "1000", "--continuation", token]);
    assert_eq!(next.status.code(), Some(0));

    let mut request = json!({
        "operation": "chunks",
        "page_size": 1000,
        "continuation": token,
        "expected_file_hash": "00".repeat(32),
    });
    let mismatch = request.to_string();
    request["expected_file_hash"] = json!("bad hash");
    let malformed = request.to_string();
    request["expected_file_hash"] = page["file_hash"].clone();
    let result = session_at(
        &path,
        format!("{mismatch}\n{malformed}\n{request}\n").as_bytes(),
        &[],
    );
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stderr.is_empty());
    let mut lines = result.stdout.split_inclusive(|byte| *byte == b'\n');
    let changed: Value = serde_json::from_slice(lines.next().unwrap()).unwrap();
    assert_eq!(changed["error"]["code"], "changed_input");
    let invalid: Value = serde_json::from_slice(lines.next().unwrap()).unwrap();
    assert_eq!(invalid["error"]["code"], "invalid_request");
    assert_eq!(lines.next().unwrap(), next.stdout);
    assert!(lines.next().is_none());
}

#[test]
fn picture_fragments_page_with_a_byte_budget_and_resume_in_a_session() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/pictures-native.cell");
    let selection = [
        "--sheet-id",
        "sheet1",
        "--range",
        "B22",
        "--exclude-hidden",
        "--chunk-bytes",
        "4",
        "--include-pictures",
    ];
    let jsonl = chunk_page(&path, &selection);
    assert_eq!(jsonl.status.code(), Some(2));
    let expected = std::str::from_utf8(&jsonl.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(expected.len(), 4);
    assert_eq!(
        expected
            .iter()
            .map(|record| record["text"].as_str().unwrap())
            .collect::<String>(),
        "Visible badge"
    );

    let paging = ["--page-size", "1000", "--max-output-bytes", "700"];
    let first = chunk_page(&path, &[selection.as_slice(), &paging].concat());
    assert_eq!(first.status.code(), Some(2));
    assert!(first.stdout.len() <= 700);
    let first: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first["response_status"], "truncated");
    assert_eq!(first["records"], json!([expected[0]]));
    let token = first["continuation"].as_str().unwrap();
    let resume = json!({"operation":"chunks","sheet_id":"sheet1","range":"B22","chunk_bytes":4,
        "page_size":1000,"include_hidden":false,"continuation":token});
    let mut with_pictures = resume.clone();
    with_pictures["include_pictures"] = json!(true);
    let requests = format!("{resume}\n{with_pictures}\n");
    let result = session_at(&path, requests.as_bytes(), &[]);
    let replies = std::str::from_utf8(&result.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["error"]["code"], "changed_request");
    assert_eq!(replies[1]["response_status"], "complete");
    assert_eq!(replies[1]["records"], json!(expected[1..]));
}

#[test]
fn session_chunk_pages_check_limits_and_recover_after_bad_requests() {
    let argument_scope = ["--page-size", "1", "--sheet", "sheet:2"];
    let included = chunk_page(&fixture(), &argument_scope);
    let excluded = chunk_page(
        &fixture(),
        &[&argument_scope[..], &["--exclude-hidden"]].concat(),
    );
    assert_eq!(included.status.code(), Some(0));
    assert_eq!(excluded.status.code(), Some(0));
    assert_ne!(included.stdout, excluded.stdout);
    let bytes = excluded.stdout.len();
    let requests = [
        json!({"operation":"chunks","page_size":1,"sheet_id":"sheet:2"}),
        json!({"operation":"chunks","page_size":0}),
        json!({"operation":"chunks","continuation":"opaque"}),
        json!({"operation":"chunks","page_size":1001}),
        json!({"operation":"chunks","page_size":1,"range":"A1"}),
        json!({"operation":"chunks","page_size":1,"sheet_id":"사업비"}),
        json!({"operation":"chunks","page_size":1,"continuation":"opaque"}),
        json!({"operation":"chunks","page_size":1,"max_output_bytes":0}),
        json!({"operation":"chunks","page_size":1,"max_output_bytes":8388609}),
        json!({"operation":"chunks","page_size":1,"sheet_id":"sheet:2",
            "include_hidden":false,"max_output_bytes":bytes - 1}),
        json!({"operation":"chunks","page_size":1,"sheet_id":"sheet:2",
            "include_hidden":false,"max_output_bytes":bytes}),
    ];
    let input: String = requests.iter().map(|r| format!("{r}\n")).collect();
    let result = session(input.as_bytes(), &[]);
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stderr.is_empty());
    let lines: Vec<_> = result
        .stdout
        .split_inclusive(|byte| *byte == b'\n')
        .collect();
    assert_eq!(lines.len(), requests.len());
    assert_eq!(lines[0], included.stdout);
    for (line, code) in lines[1..lines.len() - 1].iter().zip([
        "invalid_request",
        "invalid_request",
        "invalid_limit",
        "invalid_request",
        "unknown_sheet",
        "invalid_continuation",
        "invalid_limit",
        "invalid_limit",
        "output_limit",
    ]) {
        let error: Value = serde_json::from_slice(line).unwrap();
        assert_eq!(error["error"]["code"], code, "{error}");
    }
    assert_eq!(*lines.last().unwrap(), excluded.stdout);

    let temp = TestDirectory::new("untack-session-chunk-limit");
    let limits = temp.path.join("limits.json");
    std::fs::write(&limits, json!({"max_output_bytes":bytes}).to_string()).unwrap();
    let mut bounded = requests.last().unwrap().clone();
    bounded.as_object_mut().unwrap().remove("max_output_bytes");
    let result = session(
        format!("{bounded}\n").as_bytes(),
        &["--limits", limits.to_str().unwrap()],
    );
    assert_eq!(result.status.code(), Some(0));
    assert_eq!(result.stdout, excluded.stdout);
}

#[test]
fn session_chunk_pages_keep_cursor_identity_and_partial_extraction_status() {
    let page = chunk_page(&fixture(), &["--page-size", "1", "--chunk-bytes", "32"]);
    assert_eq!(page.status.code(), Some(2));
    let page: Value = serde_json::from_slice(&page.stdout).unwrap();
    let token = page["continuation"].as_str().unwrap();
    let request = json!({"operation":"chunks","page_size":1,"chunk_bytes":32,
        "include_hidden":false,"continuation":token});
    let input = format!("{request}\n");
    for (path, code) in [
        (fixture(), "changed_request"),
        (synthetic("cell-semantics"), "changed_input"),
    ] {
        let result = session_at(&path, input.as_bytes(), &[]);
        assert_eq!(result.status.code(), Some(1));
        let error: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(error["error"]["code"], code);
    }

    let path = synthetic("cell-semantics");
    let result = session_at(
        &path,
        b"{\"operation\":\"chunks\",\"page_size\":1000}\n",
        &[],
    );
    let one_shot = chunk_page(&path, &["--page-size", "1000"]);
    assert_eq!(result.status.code(), Some(2));
    assert_eq!(result.stdout, one_shot.stdout);
    let page: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(page["extraction_status"], "partial");
    assert_eq!(page["response_status"], "complete");
}

#[test]
fn session_and_one_shot_use_the_same_cursor_error_precedence_for_unknown_sheets() {
    let temp = TestDirectory::new("untack-session-chunk-missing-sheet");
    let path = temp.path.join("book.cell");
    std::fs::copy(fixture(), &path).unwrap();
    let first = chunk_page(
        &path,
        &[
            "--sheet",
            "sheet:1",
            "--page-size",
            "1",
            "--chunk-bytes",
            "32",
        ],
    );
    assert_eq!(first.status.code(), Some(2));
    let page: Value = serde_json::from_slice(&first.stdout).unwrap();
    let token = page["continuation"].as_str().unwrap();

    let check = |page_size: u64, continuation: &str, code: &str| {
        let one_shot = chunk_page(
            &path,
            &[
                "--sheet",
                "sheet:999",
                "--page-size",
                &page_size.to_string(),
                "--chunk-bytes",
                "32",
                "--continuation",
                continuation,
            ],
        );
        assert_eq!(one_shot.status.code(), Some(1));
        assert!(one_shot.stdout.is_empty());
        let expected: Value = serde_json::from_slice(&one_shot.stderr).unwrap();
        assert_eq!(expected["error"]["code"], code);

        let request = json!({"operation":"chunks","page_size":page_size,"chunk_bytes":32,
            "sheet_id":"sheet:999","continuation":continuation});
        let result = session_at(&path, format!("{request}\n").as_bytes(), &[]);
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stderr.is_empty());
        let error: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(error["error"]["code"], code, "{error}");
    };
    check(1, token, "unknown_sheet");
    check(1, "malformed", "unknown_sheet");
    std::fs::copy(synthetic("cell-semantics"), &path).unwrap();
    check(1, token, "changed_input");
    check(1001, token, "unknown_sheet");
}

#[test]
fn session_responses_match_separate_commands_and_recover_after_bad_requests() {
    let requests = [
        json!({"operation":"sheets"}),
        json!({"operation":"inspect"}),
        json!({"operation":"find","query":"총사업비","context_radius":1}),
        json!({"operation":"read","sheet":"사업비","range":"A8:B8","cells_only":true}),
    ];
    let args = [
        vec!["sheets"],
        vec!["inspect"],
        vec!["find", "--query", "총사업비", "--context", "1"],
        vec![
            "read",
            "--sheet",
            "사업비",
            "--range",
            "A8:B8",
            "--cells-only",
        ],
    ];
    let input = requests
        .iter()
        .map(|r| format!("{r}\n"))
        .collect::<String>();
    let result = session(input.as_bytes(), &[]);
    let lines: Vec<_> = result.stdout.split_inclusive(|b| *b == b'\n').collect();
    assert_eq!(lines.len(), 4);
    let mut expected_status = 0;
    for (line, args) in lines.iter().zip(args) {
        let output = Command::new(env!("CARGO_BIN_EXE_untack"))
            .arg(args[0])
            .arg(fixture())
            .args(&args[1..])
            .output()
            .unwrap();
        assert_eq!(*line, output.stdout);
        let status = output.status.code().unwrap();
        assert!(matches!(status, 0 | 2));
        expected_status = expected_status.max(status);
    }
    assert_eq!(result.status.code(), Some(expected_status));
    let result = session(
        b"{bad}\n{\"operation\":\"sheets\",\"typo\":1}\n{\"operation\":\"sheets\"}\n",
        &[],
    );
    assert_eq!(result.status.code(), Some(1));
    let lines: Vec<Value> = String::from_utf8(result.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["error"]["code"], "invalid_request");
    assert_eq!(lines[1]["error"]["code"], "invalid_request");
    assert!(
        lines[1]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("typo")
    );
    assert_eq!(lines[2]["operation"], "sheets");
}

#[test]
fn session_recovers_when_a_request_diagnostic_exceeds_the_output_limit() {
    let directory = support::TestDirectory::new("untack-session-output-limit");
    let limits = directory.path.join("limits.json");
    let ceiling = 1024;
    std::fs::write(&limits, json!({"max_output_bytes": ceiling}).to_string()).unwrap();
    let good = json!({"operation":"sheets", "max_output_bytes": ceiling});
    let bad = json!({"operation": "워크시트".repeat(128)});
    let output = session(
        format!("{good}\n{bad}\n{good}\n").as_bytes(),
        &["--limits", limits.to_str().unwrap()],
    );
    let one_shot = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("sheets")
        .arg(fixture())
        .arg("--limits")
        .arg(limits)
        .arg("--max-output-bytes")
        .arg(ceiling.to_string())
        .output()
        .unwrap();
    assert_eq!(one_shot.status.code(), Some(0));
    let lines: Vec<_> = output.stdout.split_inclusive(|b| *b == b'\n').collect();
    assert_eq!(
        lines.len(),
        3,
        "session stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    assert!(
        lines
            .iter()
            .all(|line| line.len() <= ceiling && line.ends_with(b"\n"))
    );
    assert_eq!(lines[0], one_shot.stdout);
    assert_eq!(lines[2], one_shot.stdout);
    let error: Value = serde_json::from_slice(lines[1]).unwrap();
    assert_eq!(error["error"]["code"], "invalid_request");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("output budget")
    );
}

#[test]
fn session_stops_when_the_output_limit_cannot_fit_an_error() {
    let directory = support::TestDirectory::new("untack-session-no-response");
    let limits = directory.path.join("limits.json");
    std::fs::write(&limits, r#"{"max_output_bytes":8}"#).unwrap();
    let output = session(b"{bad}\n", &["--limits", limits.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], "output_limit");
}

#[test]
fn transport_limits_stop_before_unbounded_lines_or_extra_requests() {
    for (input, args) in [
        (&b"123456789"[..], vec!["--max-request-bytes", "8"]),
        (
            &b"{\"operation\":\"sheets\"}\n{\"operation\":\"sheets\"}\n"[..],
            vec!["--max-requests", "1"],
        ),
    ] {
        let output = session(input, &args);
        assert_eq!(output.status.code(), Some(1));
        assert!(
            String::from_utf8(output.stderr)
                .unwrap()
                .contains("session_limit")
        );
    }
    let output = session(
        b"{\"operation\":\"sheets\",\"max_output_bytes\":999999999}\n",
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("invalid_limit")
    );
}

#[test]
fn requests_use_the_same_snapshot_after_the_original_path_disappears() {
    let path = std::env::temp_dir().join(format!("untack-session-{}.cell", std::process::id()));
    std::fs::copy(fixture(), &path).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("session")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    input.write_all(b"{\"operation\":\"sheets\"}\n").unwrap();
    input.flush().unwrap();
    let mut first = String::new();
    output.read_line(&mut first).unwrap();
    std::fs::remove_file(path).unwrap();
    input.write_all(b"{\"operation\":\"sheets\"}\n").unwrap();
    drop(input);
    let mut second = String::new();
    output.read_line(&mut second).unwrap();
    assert_eq!(first, second);
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[test]
fn session_continuations_and_expected_hashes_obey_the_snapshot_contract() {
    let first = session("{\"operation\":\"read\",\"sheet\":\"사업비\",\"range\":\"A1:D10\",\"cells_only\":true,\"options\":{\"page_size\":1}}\n".as_bytes(), &[]);
    assert_eq!(first.status.code(), Some(2));
    let page: Value = serde_json::from_slice(&first.stdout).unwrap();
    let token = page["continuation"].as_str().unwrap();
    let request = json!({"operation":"read","sheet":"사업비","range":"A1:D10","cells_only":true,
        "options":{"page_size":1,"continuation":token}});
    let next = session(format!("{request}\n").as_bytes(), &[]);
    let one_shot = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("read")
        .arg(fixture())
        .args([
            "--sheet",
            "사업비",
            "--range",
            "A1:D10",
            "--cells-only",
            "--page-size",
            "1",
            "--continuation",
            token,
        ])
        .output()
        .unwrap();
    assert_eq!(next.stdout, one_shot.stdout);
    let mismatch = json!({"operation":"read","sheet":"사업비","range":"A1:D10","options":{"expected_file_hash":"00".repeat(32)}});
    let bad = session(format!("{mismatch}\n").as_bytes(), &[]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(
        serde_json::from_slice::<Value>(&bad.stdout)
            .unwrap()
            .get("error")
            .is_some()
    );
}

#[test]
fn encrypted_session_retains_source_and_continuations_after_inputs_are_removed() {
    let directory =
        std::env::temp_dir().join(format!("untack-encrypted-session-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let workbook = directory.join("book.xlsx");
    let password = directory.join("password");
    let secret = "authored-session-password";
    let cache = directory.join("cache");
    std::fs::write(
        &workbook,
        msoffice_crypto::encrypt_ooxml(&std::fs::read(fixture()).unwrap(), secret).unwrap(),
    )
    .unwrap();
    std::fs::write(&password, format!("{secret}\r\n")).unwrap();
    let expected = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("read")
        .arg(&workbook)
        .args([
            "--sheet",
            "사업비",
            "--range",
            "A1:D10",
            "--cells-only",
            "--page-size",
            "1",
            "--password-file",
        ])
        .arg(&password)
        .output()
        .unwrap();
    assert_eq!(expected.status.code(), Some(2));
    let first_page: Value = serde_json::from_slice(&expected.stdout).unwrap();
    let token = first_page["continuation"].as_str().unwrap();
    let next = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("read")
        .arg(&workbook)
        .args([
            "--sheet",
            "사업비",
            "--range",
            "A1:D10",
            "--cells-only",
            "--page-size",
            "1",
            "--continuation",
            token,
            "--password-file",
        ])
        .arg(&password)
        .output()
        .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("session")
        .arg(&workbook)
        .arg("--cache-dir")
        .arg(&cache)
        .arg("--password-file")
        .arg(&password)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let request = json!({"operation":"read","sheet":"사업비","range":"A1:D10",
        "cells_only":true,"options":{"page_size":1}});
    writeln!(input, "{request}").unwrap();
    input.flush().unwrap();
    let mut first = String::new();
    output.read_line(&mut first).unwrap();
    assert_eq!(first.as_bytes(), expected.stdout);
    std::fs::remove_file(&workbook).unwrap();
    std::fs::remove_file(&password).unwrap();
    let request = json!({"operation":"read","sheet":"사업비","range":"A1:D10",
        "cells_only":true,"options":{"page_size":1,"continuation":token}});
    writeln!(input, "{request}").unwrap();
    drop(input);
    let mut second = String::new();
    output.read_line(&mut second).unwrap();
    assert_eq!(second.as_bytes(), next.stdout);
    assert!(!second.contains(secret));
    assert_eq!(child.wait().unwrap().code(), Some(2));
    assert!(!cache.exists());
    std::fs::remove_dir(directory).unwrap();
}

#[test]
fn session_find_can_opt_in_to_saved_annotations() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/drawings-native.cell");
    let cell_only = json!({"operation":"find","query":"Review note","sheet_id":"sheet1"});
    let mut annotated = cell_only.clone();
    annotated["include_annotations"] = json!(true);
    let result = session_at(&path, format!("{cell_only}\n{annotated}\n").as_bytes(), &[]);
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stderr.is_empty());
    let mut lines = result.stdout.split_inclusive(|byte| *byte == b'\n');
    let default: Value = serde_json::from_slice(lines.next().unwrap()).unwrap();
    assert_eq!(default["total_items"], 0);
    let one_shot = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("find")
        .arg(&path)
        .args([
            "--query",
            "Review note",
            "--sheet-id",
            "sheet1",
            "--annotations",
        ])
        .output()
        .unwrap();
    assert_eq!(one_shot.status.code(), Some(2));
    assert_eq!(lines.next().unwrap(), one_shot.stdout);
    assert!(lines.next().is_none());
}

#[test]
fn session_calendar_find_exchanges_tokens_and_bounds_derived_date_windows() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/dates-1900-native.cell");
    let query = "1900-02-28";
    let args = [
        "--query",
        query,
        "--context",
        "0",
        "--sheet-id",
        "sheet1",
        "--calendar-dates",
        "--normalize-nfc",
        "--page-size",
        "1",
        "--text-limit",
        "10",
    ];
    let unbounded = one_shot_find(&path, &args);
    assert_eq!(unbounded.status.code(), Some(2));
    let budget = unbounded.stdout.len();
    let budget_text = budget.to_string();
    let args = [&args[..], &["--max-output-bytes", &budget_text]].concat();
    let one_shot = one_shot_find(&path, &args);
    assert_eq!(one_shot.status.code(), Some(2));
    assert_eq!(one_shot.stdout.len(), budget);
    let page: Value = serde_json::from_slice(&one_shot.stdout).unwrap();
    let token = page["continuation"].as_str().unwrap();
    let first = &page["items"][0];
    assert_eq!(first["source"]["range"], "B6");
    assert_eq!(first["data"]["calendar_date"], query);
    assert!(
        first["text_windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|window| { window["path"] == "/calendar_date" && window["next_offset"] == 10 })
    );
    let initial = json!({"operation":"find", "query":query, "sheet_id":"sheet1", "context_radius":0,
        "calendar_dates":true, "normalize_nfc":true,
        "options":{"page_size":1, "text_limit":10, "max_output_bytes":budget}});
    let mut too_small = initial.clone();
    too_small["options"]["max_output_bytes"] = json!(budget - 1);
    let mut resume = initial.clone();
    resume["options"]["continuation"] = json!(token);
    let mut changed = resume.clone();
    changed["calendar_dates"] = json!(false);
    let input = format!("{too_small}\n{initial}\n{changed}\n{resume}\n");
    let response = session_at(&path, input.as_bytes(), &[]);
    assert_eq!(response.status.code(), Some(1));
    assert!(response.stderr.is_empty());
    let mut lines = response.stdout.split_inclusive(|byte| *byte == b'\n');
    let error: Value = serde_json::from_slice(lines.next().unwrap()).unwrap();
    assert_eq!(error["error"]["code"], "output_limit");
    let session_first = lines.next().unwrap();
    assert_eq!(session_first, one_shot.stdout);
    let session_page: Value = serde_json::from_slice(session_first).unwrap();
    let session_token = session_page["continuation"].as_str().unwrap();
    let error: Value = serde_json::from_slice(lines.next().unwrap()).unwrap();
    assert_eq!(error["error"]["code"], "changed_request");
    let last = one_shot_find(
        &path,
        &[args.as_slice(), &["--continuation", session_token]].concat(),
    );
    assert_eq!(last.status.code(), Some(2));
    assert_eq!(lines.next().unwrap(), last.stdout);
    assert!(lines.next().is_none());
    let last: Value = serde_json::from_slice(&last.stdout).unwrap();
    assert_eq!(last["items"][0]["source"]["range"], "B7");
    assert_eq!(last["continuation"], Value::Null);
}

#[test]
fn session_find_nfc_matches_korean_with_the_exact_one_shot_byte_budget() {
    let path = fixture();
    let query = "총사업비";
    let flags = ["--query", query, "--context", "0"];
    let literal = one_shot_find(&path, &flags);
    let expected = one_shot_find(&path, &[flags.as_slice(), &["--normalize-nfc"]].concat());
    assert_eq!(expected.status.code(), Some(0));
    let budget = expected.stdout.len();
    let literal_request = json!({"operation": "find", "query": query, "context_radius": 0});
    let mut nfc_request = literal_request.clone();
    nfc_request["normalize_nfc"] = json!(true);
    nfc_request["options"] = json!({"max_output_bytes": budget});
    let mut too_small = nfc_request.clone();
    too_small["options"]["max_output_bytes"] = json!(budget - 1);
    let mut unknown = nfc_request.clone();
    unknown["unknown"] = json!(true);
    let batch =
        format!("{literal_request}\n{nfc_request}\n{too_small}\n{unknown}\n{nfc_request}\n");
    let output = session_at(&path, batch.as_bytes(), &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    let mut lines = output.stdout.split_inclusive(|byte| *byte == b'\n');
    assert_eq!(lines.next().unwrap(), literal.stdout);
    let nfc_with_budget = one_shot_find(
        &path,
        &[
            flags.as_slice(),
            &["--normalize-nfc", "--max-output-bytes", &budget.to_string()],
        ]
        .concat(),
    );
    let matched = lines.next().unwrap();
    assert_eq!(matched, nfc_with_budget.stdout);
    assert_eq!(matched, expected.stdout);
    let response: Value = serde_json::from_slice(matched).unwrap();
    let item = &response["items"][0];
    assert_eq!(
        item["source"],
        json!({
            "file_hash": untack_core::images::sha256_hex(&fs::read(&path).unwrap()),
            "sheet_id": "sheet:1", "range": "A8",
        })
    );
    assert_eq!(item["data"]["cell"]["stored"]["value"]["value"], "총사업비");
    for code in ["output_limit", "invalid_request"] {
        let error: Value = serde_json::from_slice(lines.next().unwrap()).unwrap();
        assert_eq!(error["error"]["code"], code);
    }
    assert_eq!(lines.next().unwrap(), expected.stdout);
    assert!(lines.next().is_none());
}

#[test]
fn session_find_nfc_exchanges_tokens_with_one_shot_and_keeps_literal_mode() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/csv-import-native.cell");
    let query = "CAFE\u{301}";
    let mut child = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("session")
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut send = |request: &Value| {
        writeln!(input, "{request}").unwrap();
        input.flush().unwrap();
        let mut line = Vec::new();
        assert_ne!(output.read_until(b'\n', &mut line).unwrap(), 0);
        line
    };

    let args = [
        "--query",
        query,
        "--ignore-case",
        "--sheet-id",
        "sheet1",
        "--context",
        "0",
        "--page-size",
        "1",
    ];
    let mut nfc = json!({
        "operation": "find", "query": query, "case_sensitive": false,
        "normalize_nfc": true, "sheet_id": "sheet1", "context_radius": 0,
        "options": {"page_size": 1},
    });
    let first = send(&nfc);
    assert_eq!(send(&nfc), first);
    let one_shot_first = one_shot_find(&path, &[&args[..], &["--normalize-nfc"]].concat());
    assert_eq!(first, one_shot_first.stdout);
    let page: Value = serde_json::from_slice(&first).unwrap();
    let one_shot_page: Value = serde_json::from_slice(&one_shot_first.stdout).unwrap();
    let token = page["continuation"].as_str().unwrap();
    assert_eq!(page["total_items"], 2);
    assert_eq!(
        page["items"][0]["data"]["cell"]["stored"]["value"]["value"],
        "café"
    );

    let mut literal = nfc.clone();
    literal["normalize_nfc"] = json!(false);
    let ordinary = send(&literal);
    assert_eq!(ordinary, one_shot_find(&path, &args).stdout);
    let ordinary: Value = serde_json::from_slice(&ordinary).unwrap();
    assert_eq!(ordinary["total_items"], 1);
    assert_eq!(ordinary["items"][0]["source"]["range"], "B4");
    literal["options"]["continuation"] = json!(token);
    let wrong_mode: Value = serde_json::from_slice(&send(&literal)).unwrap();
    assert_eq!(wrong_mode["error"]["code"], "changed_request");

    nfc["options"]["continuation"] = one_shot_page["continuation"].clone();
    let mut wrong_selector = nfc.clone();
    wrong_selector.as_object_mut().unwrap().remove("sheet_id");
    wrong_selector["sheet"] = json!("Imported Data");
    let wrong_selector: Value = serde_json::from_slice(&send(&wrong_selector)).unwrap();
    assert_eq!(wrong_selector["error"]["code"], "changed_request");
    let second = send(&nfc);
    let one_shot_second = one_shot_find(
        &path,
        &[&args[..], &["--normalize-nfc", "--continuation", token]].concat(),
    );
    assert_eq!(second, one_shot_second.stdout);
    let second: Value = serde_json::from_slice(&second).unwrap();
    assert_eq!(second["start_index"], 1);
    assert!(second["continuation"].is_null());
    assert_eq!(second["items"][0]["source"]["range"], "B4");
    assert_eq!(
        second["items"][0]["data"]["cell"]["stored"]["value"]["value"],
        "cafe\u{301}"
    );

    literal["query"] = json!("caf");
    literal["options"]
        .as_object_mut()
        .unwrap()
        .remove("continuation");
    let first_literal = send(&literal);
    literal.as_object_mut().unwrap().remove("normalize_nfc");
    assert_eq!(send(&literal), first_literal);
    let mut literal_args = args;
    literal_args[1] = "caf";
    assert_eq!(first_literal, one_shot_find(&path, &literal_args).stdout);
    let first_literal: Value = serde_json::from_slice(&first_literal).unwrap();
    assert!(first_literal["continuation"].is_string());
    drop(input);
    let exit = child.wait_with_output().unwrap();
    assert_eq!(exit.status.code(), Some(1));
    assert!(exit.stderr.is_empty());
}

#[test]
fn session_find_nfc_can_match_saved_native_annotations() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/drawings-native.cell");
    let query = "한글";
    let annotated = json!({
        "operation": "find", "query": query, "sheet_id": "sheet1",
        "normalize_nfc": true, "include_annotations": true,
    });
    let output = session_at(&path, format!("{annotated}\n").as_bytes(), &[]);
    let one_shot = one_shot_find(
        &path,
        &[
            "--query",
            query,
            "--sheet-id",
            "sheet1",
            "--normalize-nfc",
            "--annotations",
        ],
    );
    assert_eq!(output.status.code(), one_shot.status.code());
    assert_eq!(output.stdout, one_shot.stdout);
    let found: Value = serde_json::from_slice(&output.stdout).unwrap();
    let annotation = found["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "annotation_match")
        .unwrap();
    assert_eq!(annotation["source"]["range"], "D3:E5");
    assert_eq!(annotation["data"]["text"], "한글 🚀");

    let hidden_query = "Hidden drawing content";
    let mut visible = annotated.clone();
    visible["query"] = json!(hidden_query);
    visible["options"] = json!({"include_hidden": false});
    let output = session_at(&path, format!("{visible}\n").as_bytes(), &[]);
    let one_shot = one_shot_find(
        &path,
        &[
            "--query",
            hidden_query,
            "--sheet-id",
            "sheet1",
            "--normalize-nfc",
            "--annotations",
            "--exclude-hidden",
        ],
    );
    assert_eq!(output.status.code(), one_shot.status.code());
    assert_eq!(output.stdout, one_shot.stdout);
    let found: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(found["total_items"], 0);
}

#[test]
fn session_find_nfc_preserves_formula_text_and_respects_sheet_visibility() {
    let directory = TestDirectory::new("untack-session-nfc-formula");
    let path = directory.path.join("accent.xlsx");
    let mut source = ZipArchive::new(fs::File::open(synthetic("settlement")).unwrap()).unwrap();
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    let formula = "B4*2+LEN(\"cafe\u{301}\")";
    for index in 0..source.len() {
        let mut part = source.by_index(index).unwrap();
        let name = part.name().unwrap().into_owned();
        let archive = name == "xl/worksheets/sheet2.xml";
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        if archive {
            let mut xml = String::new();
            part.read_to_string(&mut xml).unwrap();
            let xml = xml.replace("B4*2</f>", &format!("{formula}</f>"));
            zip.write_all(xml.as_bytes()).unwrap();
        } else {
            io::copy(&mut part, &mut zip).unwrap();
        }
    }
    zip.finish().unwrap();
    let request = json!({
        "operation": "find", "query": "café", "normalize_nfc": true,
        "include_formulas": true, "sheet": "Archive", "context_radius": 0,
    });
    let mut hidden = request.clone();
    hidden["options"] = json!({"include_hidden": false});
    let batch = format!("{request}\n{hidden}\n");
    let output = session_at(&path, batch.as_bytes(), &[]);
    let flags = [
        "--query",
        "café",
        "--normalize-nfc",
        "--formulas",
        "--sheet",
        "Archive",
        "--context",
        "0",
    ];
    let expected = one_shot_find(&path, &flags);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    let mut lines = output.stdout.split_inclusive(|byte| *byte == b'\n');
    let first = lines.next().unwrap();
    assert_eq!(first, expected.stdout);
    let response: Value = serde_json::from_slice(first).unwrap();
    let item = &response["items"][0];
    assert_eq!(item["source"]["sheet_id"], "sheet:2");
    assert_eq!(item["source"]["range"], "B3");
    assert_eq!(item["data"]["matched_fields"], json!(["formula.text"]));
    assert_eq!(item["data"]["cell"]["formula"]["text"], formula);
    let expected = one_shot_find(&path, &[&flags[..], &["--exclude-hidden"]].concat());
    assert_eq!(expected.status.code(), Some(1));
    let error = lines.next().unwrap();
    assert_eq!(error, expected.stderr);
    let error: Value = serde_json::from_slice(error).unwrap();
    assert_eq!(error["error"]["code"], "hidden_sheet_excluded");
    assert!(lines.next().is_none());
}

#[test]
fn ranged_find_exchanges_cursors_between_session_and_one_shot() {
    let path = synthetic("agent-tables");
    let range = "A1:C7";
    let bounds: untack_core::address::CellRange = range.parse().unwrap();
    let run_find = |continuation: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_untack"));
        command.arg("find").arg(&path).args([
            "--query",
            "항목",
            "--sheet-id",
            "sheet:1",
            "--range",
            range,
            "--context",
            "10",
            "--page-size",
            "1",
        ]);
        if let Some(token) = continuation {
            command.args(["--continuation", token]);
        }
        command.output().unwrap()
    };
    let one_shot_first = run_find(None);
    assert_eq!(one_shot_first.status.code(), Some(2));
    let first: Value = serde_json::from_slice(&one_shot_first.stdout).unwrap();
    let token = first["continuation"].as_str().unwrap();
    let one_shot_second = run_find(Some(token));
    assert_eq!(one_shot_second.status.code(), Some(0));

    let first_request = json!({"operation":"find","query":"항목","sheet_id":"sheet:1",
        "range":"$a$1:$c$7","context_radius":10,"options":{"page_size":1}});
    let mut resume = first_request.clone();
    resume["options"]["continuation"] = json!(token);
    let mut changed = resume.clone();
    changed["range"] = json!("A1:D7");
    let mut unbounded = resume.clone();
    unbounded.as_object_mut().unwrap().remove("range");
    let mut no_selector = first_request.clone();
    no_selector.as_object_mut().unwrap().remove("sheet_id");
    let mut reversed = first_request.clone();
    reversed["range"] = json!("C7:A1");
    let mut unknown_id = first_request.clone();
    unknown_id["sheet_id"] = json!("표문맥");
    let output = session_at(
        &path,
        format!("{first_request}\n{changed}\n{unbounded}\n{no_selector}\n{reversed}\n{unknown_id}\n{resume}\n")
            .as_bytes(),
        &[],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    let lines: Vec<_> = output
        .stdout
        .split_inclusive(|byte| *byte == b'\n')
        .collect();
    assert_eq!(lines.len(), 7);
    assert_eq!(lines[0], one_shot_first.stdout);
    assert_eq!(lines[6], one_shot_second.stdout);
    for (line, code) in lines[1..6].iter().zip([
        "changed_request",
        "changed_request",
        "invalid_request",
        "invalid_request",
        "unknown_sheet",
    ]) {
        let error: Value = serde_json::from_slice(line).unwrap();
        assert_eq!(error["error"]["code"], code);
    }
    let second: Value = serde_json::from_slice(lines[6]).unwrap();
    assert_eq!(first["items"][0]["source"]["range"], "A3");
    assert_eq!(second["items"][0]["source"]["range"], "A7");
    assert_eq!(first["total_items"], 2);
    assert_eq!(second["total_items"], 2);
    assert_eq!(second["start_index"], 1);
    assert!(second["continuation"].is_null());
    for page in [first, second] {
        let item = &page["items"][0];
        assert_eq!(item["source"]["sheet_id"], "sheet:1");
        assert_eq!(item["source"]["file_hash"], page["file_hash"]);
        let context = item["data"]["context"].as_array().unwrap();
        assert!(!context.is_empty());
        for item in context {
            assert!(bounds.contains(item["source"]["range"].as_str().unwrap().parse().unwrap()));
        }
    }
}

#[test]
fn ranged_find_preserves_sparse_formula_and_visibility_evidence() {
    let find = |book, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_untack"))
            .arg("find")
            .arg(synthetic(book))
            .args(args)
            .output()
            .unwrap()
    };
    let matches = |output: Output| -> Value {
        assert_eq!(output.status.code(), Some(0), "{:?}", output.stderr);
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let query = ["--query", "0.5", "--sheet", "사업비", "--range", "C5:D6"];
    let visible = matches(find(
        "agent-report",
        &[&query[..], &["--exclude-hidden"]].concat(),
    ));
    let all = matches(find("agent-report", &query));
    assert_eq!(all["items"][0]["source"]["range"], "C5");
    assert_eq!(all["items"][1]["source"]["range"], "D5");
    assert_eq!(visible["total_items"], 1);
    assert_eq!(visible["items"][0]["source"]["range"], "C5");
    assert_eq!(visible["items"][0]["data"]["context"], json!([]));

    let row = [
        "--query",
        "예비",
        "--sheet-id",
        "sheet:1",
        "--range",
        "A6:B6",
    ];
    assert_eq!(
        matches(find("agent-report", &row))["items"][0]["source"]["range"],
        "A6"
    );
    assert_eq!(
        matches(find(
            "agent-report",
            &[&row[..], &["--exclude-hidden"]].concat()
        ))["total_items"],
        0
    );

    let query = [
        "--query",
        "SUM(B4:B5)",
        "--formulas",
        "--sheet-id",
        "sheet:1",
        "--range",
    ];
    let sparse = matches(find(
        "agent-report",
        &[&query[..], &["A1:XFD1048576"]].concat(),
    ));
    assert_eq!(sparse["total_items"], 1);
    assert_eq!(sparse["items"][0]["source"]["range"], "B8");
    assert_eq!(
        sparse["items"][0]["data"]["matched_fields"],
        json!(["formula.text"])
    );
    let empty = matches(find(
        "agent-report",
        &[&query[..], &["XFD1048576"]].concat(),
    ));
    assert_eq!(empty["total_items"], 0);
    for args in [
        &["--query", "항목", "--range", "A1:C7"][..],
        &["--query", "항목", "--sheet-id", "sheet:1", "--range", "A:C"][..],
    ] {
        let error = find("agent-tables", args);
        assert_eq!(error.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&error.stderr).contains("invalid_arguments"));
    }
}

#[test]
fn context_session_pages_match_the_original_json_lines() {
    let path = synthetic("agent-tables");
    let full = chunk_page(&path, &["--with-context", "--chunk-bytes", "72"]);
    assert_eq!(full.status.code(), Some(0));
    let expected: Vec<Value> = std::str::from_utf8(&full.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let first = chunk_page(
        &path,
        &["--with-context", "--chunk-bytes", "72", "--page-size", "2"],
    );
    let page: Value = serde_json::from_slice(&first.stdout).unwrap();
    let mut req = json!({"operation":"chunks","with_context":true,"chunk_bytes":72,"page_size":2});
    let start = req.to_string();
    req["continuation"] = page["continuation"].clone();
    req["page_size"] = json!(1000);
    let result = session_at(&path, format!("{start}\n{req}\n").as_bytes(), &[]);
    assert_eq!(result.status.code(), Some(2));
    let pages: Vec<Value> = std::str::from_utf8(&result.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(pages[0], page);
    let joined: Vec<Value> = pages
        .iter()
        .flat_map(|p| p["records"].as_array().unwrap().iter().cloned())
        .collect();
    assert_eq!(joined, expected);
}

#[test]
fn delimited_sessions_reuse_the_selected_dialect_and_keep_caches_separate() {
    let directory = TestDirectory::new("untack-delimited-session");
    let path = directory.path.join("both.txt");
    fs::write(&path, "one,row\t1\ntwo,row\t2\n").unwrap();
    let cache = directory.path.join("cache");
    for format in ["csv", "tsv", "csv", "tsv"] {
        let sheet_id = format!("{format}:1");
        let requests = [
            json!({"operation":"chunks", "page_size":10, "with_context":true}),
            json!({"operation":"read", "sheet_id":sheet_id, "range":"A1", "cells_only":true}),
        ]
        .map(|value| format!("{value}\n"))
        .concat();
        let mut args = vec!["--input-format", format];
        if cfg!(unix) {
            args.extend(["--cache-dir", cache.to_str().unwrap()]);
        }
        let output = session_at(&path, requests.as_bytes(), &args);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let replies: Vec<Value> = output
            .stdout
            .split_inclusive(|b| *b == b'\n')
            .map(|line| serde_json::from_slice(line).unwrap())
            .collect();
        assert_eq!(replies[0]["records"][0]["sheet_id"], sheet_id);
        assert_eq!(
            replies[1]["items"][0]["data"]["stored"]["value"]["value"],
            if format == "csv" { "one" } else { "one,row" }
        );
    }
    if cfg!(unix) {
        assert_eq!(fs::read_dir(cache).unwrap().count(), 2);
    }
}

#[test]
fn delimited_inventory_and_range_pages_match_the_complete_session() {
    let directory = TestDirectory::new("untack-delimited-range");
    let path = directory.path.join("ragged.txt");
    for (format, separator) in [("csv", ","), ("tsv", "\t")] {
        let input = "id,note,value\r\n001,\"hello\r\n\"\"world\"\"\",\n002\n003,,3,extra\n";
        fs::write(&path, input.replace(',', separator)).unwrap();
        let flags = ["--input-format", format];
        let id = format!("{format}:1");
        let compare = |request: &Value, args: &[&str], code| -> Value {
            let session = session_at(&path, format!("{request}\n").as_bytes(), &flags);
            let once = Command::new(env!("CARGO_BIN_EXE_untack"))
                .args(flags)
                .arg(request["operation"].as_str().unwrap())
                .arg(&path)
                .args(args)
                .output()
                .unwrap();
            assert_eq!(session.status.code(), Some(code));
            assert_eq!(once.status.code(), Some(code));
            assert!(session.stderr.is_empty() && once.stderr.is_empty());
            assert_eq!(once.stdout, session.stdout);
            serde_json::from_slice(&once.stdout).unwrap()
        };
        let inventory = compare(&json!({"operation":"sheets"}), &[], 0);
        assert_eq!(inventory["sheets"][0]["stored_cell_count"], 11);
        assert_eq!(inventory["sheets"][0]["observed_bounds"], "A1:D4");
        for range in ["B2", "2:2", "C:C", "Z9"] {
            let request = json!({"operation":"read","sheet_id":id,"range":range});
            let page = compare(&request, &["--sheet-id", &id, "--range", range], 0);
            assert_eq!(page["coverage"]["extracted"], 1);
            let sheet = page["items"].as_array().unwrap().last().unwrap();
            assert_eq!(sheet["data"]["stored_cell_count"], 11);
        }
        let mut request = json!({"operation":"read","sheet_id":id,"range":"C2:C4",
            "cells_only":true,"options":{"page_size":1}});
        let mut args = vec![
            "--sheet-id",
            &id,
            "--range",
            "C2:C4",
            "--cells-only",
            "--page-size",
            "1",
        ];
        let first = compare(&request, &args, 2);
        assert_eq!(first["items"][0]["source"]["range"], "C2");
        assert_eq!(first["items"][0]["data"]["stored"]["value"]["value"], "");
        let token = first["continuation"].as_str().unwrap();
        request["options"]["continuation"] = json!(token);
        args.extend(["--continuation", token]);
        let last = compare(&request, &args, 0);
        assert_eq!(last["items"][0]["source"]["range"], "C4");
        assert_eq!(last["items"][0]["data"]["stored"]["value"]["value"], "3");
    }
}
