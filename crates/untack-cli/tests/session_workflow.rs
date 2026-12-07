mod support;

use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};
use support::{TestDirectory, fixture as synthetic};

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

fn chunk_page(path: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("chunks")
        .arg(path)
        .args(args)
        .output()
        .unwrap()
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
