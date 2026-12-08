//! Compact sheet discovery keeps the full inventory and extraction caveats visible.

mod support;

use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};
use support::{TestDirectory, fixture};

fn cli(name: &str, arguments: &[&str]) -> Output {
    sheets(&fixture(name), arguments)
}

fn sheets(path: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("sheets")
        .arg(path)
        .args(arguments)
        .output()
        .unwrap()
}

fn decoded(output: &Output, exit: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(exit),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    assert_eq!(output.stdout.last(), Some(&b'\n'));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn assert_error(output: &Output, code: &str) {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], code);
}

#[test]
fn all_three_sheets_are_discoverable_in_one_small_response() {
    let output = cli("agent-report", &[]);
    let inventory = decoded(&output, 0);
    assert!(output.stdout.len() < 2048);
    assert_eq!(inventory["schema_version"], "untack.sheets.v1");
    assert_eq!(inventory["operation"], "sheets");
    assert_eq!(
        inventory["file_hash"],
        "ef94c2c0399b8108d3387a9e75724a12ce4f28344b4627e7870490a363914918"
    );
    assert_eq!(
        inventory["extraction_status"],
        "complete_for_supported_scope"
    );
    assert_eq!(inventory["response_status"], "complete");
    assert_eq!(inventory["include_hidden"], true);
    assert_eq!(inventory["coverage"]["details_operation"], "inspect");
    assert_eq!(
        inventory["sheets"],
        json!([
            {
                "id": "sheet:1", "name": "사업비", "order": 0,
                "visibility": "visible", "declared_bounds": "A1:D13",
                "observed_bounds": "A1:D13", "stored_cell_count": 23,
                "merged_range_count": 1,
            },
            {
                "id": "sheet:2", "name": "보관", "order": 1,
                "visibility": "hidden", "declared_bounds": "A1:B2",
                "observed_bounds": "A1:B2", "stored_cell_count": 3,
                "merged_range_count": 0,
            },
            {
                "id": "sheet:3", "name": "내부", "order": 2,
                "visibility": "very_hidden", "declared_bounds": "A2:B2",
                "observed_bounds": "A2:B2", "stored_cell_count": 2,
                "merged_range_count": 0,
            }
        ])
    );
    assert!(inventory.get("continuation").is_none());
    assert!(inventory.get("items").is_none());
    assert_eq!(output.stdout, cli("agent-report", &[]).stdout);

    let filtered = decoded(&cli("agent-report", &["--exclude-hidden"]), 0);
    assert_eq!(filtered["include_hidden"], false);
    assert_eq!(filtered["sheets"], json!([inventory["sheets"][0]]));
    // The filter applies to sheets; counts still describe all stored records.
    assert_eq!(filtered["sheets"][0]["stored_cell_count"], 23);
}

#[test]
fn name_filter_selects_exact_saved_names_before_the_byte_limit() {
    let full = cli("agent-report", &[]);
    let inventory = decoded(&full, 0);
    let first = cli("agent-report", &["--name-contains", "관"]);
    let filtered = decoded(&first, 0);
    assert_eq!(filtered["name_contains"], "관");
    assert_eq!(filtered["sheets"], json!([inventory["sheets"][1]]));
    assert_eq!(filtered["file_hash"], inventory["file_hash"]);
    assert_eq!(filtered["coverage"], inventory["coverage"]);

    let exact_limit = first.stdout.len().to_string();
    let exact = cli(
        "agent-report",
        &["--name-contains", "관", "--max-output-bytes", &exact_limit],
    );
    assert_eq!(decoded(&exact, 0), filtered);
    assert_error(
        &cli("agent-report", &["--max-output-bytes", &exact_limit]),
        "output_limit",
    );

    let hidden = cli(
        "agent-report",
        &["--name-contains", "관", "--exclude-hidden"],
    );
    assert_eq!(decoded(&hidden, 0)["sheets"], json!([]));
    let id_only = cli("agent-report", &["--name-contains", "sheet:2"]);
    assert_eq!(decoded(&id_only, 0)["sheets"], json!([]));
    assert_eq!(
        cli("agent-report", &["--name-contains", ""]).stdout,
        full.stdout
    );
}

#[test]
fn source_hash_pin_preserves_inventory_and_rejects_a_valid_replacement() {
    let original = cli("agent-report", &[]);
    let report = decoded(&original, 0);
    let hash = report["file_hash"].as_str().unwrap();
    let uppercase = hash.to_ascii_uppercase();
    let pinned = cli("agent-report", &["--expected-file-hash", &uppercase]);
    assert_eq!(decoded(&pinned, 0), report);
    assert_eq!(pinned.stdout, original.stdout);

    let page = cli("agent-report", &["--page-size", "1"]);
    decoded(&page, 2);
    let pinned_page = cli(
        "agent-report",
        &["--page-size", "1", "--expected-file-hash", hash],
    );
    assert_eq!(pinned_page.stdout, page.stdout);

    let other = decoded(&cli("cell-semantics", &[]), 2);
    assert_eq!(other["sheets"][0]["id"], report["sheets"][0]["id"]);
    assert_ne!(other["file_hash"], hash);
    assert_error(
        &cli(
            "cell-semantics",
            &["--expected-file-hash", hash, "--name-contains", "no match"],
        ),
        "changed_input",
    );
    assert_error(
        &cli("agent-report", &["--expected-file-hash", "malformed"]),
        "invalid_arguments",
    );
}

#[test]
fn sparse_bounds_and_partial_coverage_do_not_become_full_sheet_claims() {
    let sparse = decoded(&cli("sparse-bounds", &[]), 0);
    assert_eq!(sparse["sheets"][0]["declared_bounds"], "A1");
    assert_eq!(sparse["sheets"][0]["observed_bounds"], "A1:XFD1048576");
    assert_eq!(sparse["sheets"][0]["stored_cell_count"], 2);
    assert_eq!(sparse["sheets"][1]["declared_bounds"], "A1:XFD1048576");
    assert_eq!(sparse["sheets"][1]["observed_bounds"], "B2");
    assert_eq!(sparse["sheets"][1]["stored_cell_count"], 1);

    let partial = decoded(&cli("unsupported-features", &[]), 2);
    assert_eq!(partial["extraction_status"], "partial");
    assert_eq!(partial["response_status"], "complete");
    assert!(
        partial["coverage"]["present_but_unsupported"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(partial["sheets"][0]["name"], "기능");
    let filtered = decoded(&cli("unsupported-features", &["--exclude-hidden"]), 2);
    assert_eq!(filtered["sheets"], json!([]));
    assert_eq!(filtered["extraction_status"], "partial");
    assert_eq!(filtered["coverage"], partial["coverage"]);
}

#[test]
fn byte_budget_includes_newline_and_never_returns_a_truncated_inventory() {
    let output = cli("agent-report", &[]);
    decoded(&output, 0);
    let exact = output.stdout.len().to_string();
    let short = (output.stdout.len() - 1).to_string();
    assert_eq!(
        cli("agent-report", &["--max-output-bytes", &exact]).stdout,
        output.stdout
    );
    assert_error(
        &cli("agent-report", &["--max-output-bytes", &short]),
        "output_limit",
    );
    for budget in ["0", "8388609"] {
        assert_error(
            &cli("agent-report", &["--max-output-bytes", budget]),
            "invalid_limit",
        );
    }
}

#[test]
fn pages_fit_exact_budgets_and_reconstruct_the_complete_inventory() {
    let full = decoded(&cli("agent-report", &[]), 0);
    let single = cli("agent-report", &["--page-size", "1"]);
    let exact = single.stdout.len().to_string();
    let first = cli(
        "agent-report",
        &["--page-size", "2", "--max-output-bytes", &exact],
    );
    assert_eq!(first.stdout.len(), single.stdout.len());
    let first = decoded(&first, 2);
    assert_eq!(first["schema_version"], "untack.sheets.page.v1");
    assert_eq!(first["operation"], "sheets");
    assert_eq!(first["response_status"], "truncated");
    assert_eq!(first["start_index"], 0);
    assert_eq!(first["total_items"], 3);
    assert_eq!(first["sheets"], json!([full["sheets"][0]]));
    let token = first["continuation"].as_str().unwrap();
    let last = decoded(
        &cli(
            "agent-report",
            &["--page-size", "2", "--continuation", token],
        ),
        0,
    );
    assert_eq!(last["start_index"], 1);
    assert_eq!(last["total_items"], 3);
    assert_eq!(last["response_status"], "complete");
    assert!(last.get("continuation").unwrap().is_null());
    let mut all = Vec::new();
    for page in [first, last] {
        for key in [
            "file_hash",
            "extraction_status",
            "coverage",
            "include_hidden",
        ] {
            assert_eq!(page[key], full[key], "{key}");
        }
        all.extend_from_slice(page["sheets"].as_array().unwrap());
    }
    assert_eq!(all, *full["sheets"].as_array().unwrap());

    let short = (single.stdout.len() - 1).to_string();
    assert_error(
        &cli(
            "agent-report",
            &["--page-size", "2", "--max-output-bytes", &short],
        ),
        "output_limit",
    );
}

#[test]
fn sheet_continuations_bind_the_source_bytes_and_request() {
    let first = decoded(&cli("agent-report", &["--page-size", "1"]), 2);
    let token = first["continuation"].as_str().unwrap();
    for args in [
        &["--page-size", "2", "--continuation", token][..],
        &[
            "--page-size",
            "1",
            "--continuation",
            token,
            "--exclude-hidden",
        ][..],
    ] {
        assert_error(&cli("agent-report", args), "changed_request");
    }
    assert_error(
        &cli(
            "agent-report",
            &["--page-size", "1", "--continuation", "not-hex"],
        ),
        "invalid_continuation",
    );
    assert_error(
        &cli("agent-report", &["--continuation", token]),
        "invalid_arguments",
    );
    assert_error(
        &cli("agent-report", &["--page-size", "0"]),
        "invalid_arguments",
    );
    assert_error(
        &cli("agent-report", &["--page-size", "1001"]),
        "invalid_limit",
    );

    let directory = TestDirectory::new("untack-sheet-inventory-zip-comment");
    let changed = directory.path.join("comment.xlsx");
    let mut bytes = fs::read(fixture("agent-report")).unwrap();
    let end = bytes.len() - 22;
    assert_eq!(&bytes[end..end + 4], b"PK\x05\x06");
    assert_eq!(bytes[end + 20..], [0, 0]);
    bytes[end + 20] = 1;
    bytes.push(b'x');
    fs::write(&changed, bytes).unwrap();
    let with_comment = decoded(&sheets(&changed, &["--page-size", "1"]), 2);
    assert_eq!(with_comment["sheets"], first["sheets"]);
    assert_ne!(with_comment["file_hash"], first["file_hash"]);
    assert_error(
        &sheets(&changed, &["--page-size", "1", "--continuation", token]),
        "changed_input",
    );
}

#[test]
fn pages_keep_hidden_filtering_and_partial_extraction_status() {
    let visible = decoded(
        &cli("agent-report", &["--page-size", "1", "--exclude-hidden"]),
        0,
    );
    assert_eq!(visible["total_items"], 1);
    assert_eq!(visible["sheets"][0]["name"], "사업비");
    assert!(visible["continuation"].is_null());

    let partial = decoded(
        &cli(
            "unsupported-features",
            &["--page-size", "1", "--exclude-hidden"],
        ),
        2,
    );
    assert_eq!(partial["extraction_status"], "partial");
    assert_eq!(partial["response_status"], "complete");
    assert_eq!(partial["sheets"], json!([]));
    assert_eq!(partial["total_items"], 0);
    assert_eq!(partial["start_index"], 0);
    assert!(partial["continuation"].is_null());
}

#[test]
fn encrypted_pages_keep_the_encrypted_source_hash() {
    let directory = TestDirectory::new("untack-sheet-inventory-encrypted");
    let workbook = directory.path.join("encrypted.xlsx");
    let password = directory.path.join("password");
    let secret = "authored-inventory-password";
    let bytes = msoffice_crypto::encrypt_ooxml(&fs::read(fixture("agent-report")).unwrap(), secret)
        .unwrap();
    let hash = untack_core::images::sha256_hex(&bytes);
    fs::write(&workbook, bytes).unwrap();
    fs::write(&password, format!("{secret}\r\n")).unwrap();
    let mut args = vec![
        "--password-file",
        password.to_str().unwrap(),
        "--page-size",
        "2",
    ];
    let first = decoded(&sheets(&workbook, &args), 2);
    let token = first["continuation"].as_str().unwrap();
    args.extend(["--continuation", token, "--expected-file-hash", &hash]);
    let last = decoded(&sheets(&workbook, &args), 0);
    assert_eq!(first["file_hash"], hash);
    assert_eq!(last["file_hash"], hash);
    assert_eq!(last["start_index"], 2);
    let expected = decoded(&cli("agent-report", &[]), 0);
    let received = [
        first["sheets"].as_array().unwrap().as_slice(),
        last["sheets"].as_array().unwrap().as_slice(),
    ]
    .concat();
    assert_eq!(received, *expected["sheets"].as_array().unwrap());
}

struct LimitsFile(PathBuf);

impl LimitsFile {
    fn new(contents: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "untack-sheet-limits-{}-{}.json",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&path, contents).unwrap();
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for LimitsFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn configured_limits_apply_to_inventory_and_workbook_extraction() {
    let output_limit = LimitsFile::new(r#"{"max_output_bytes":2048}"#);
    assert_error(
        &cli("agent-report", &["--limits", output_limit.path()]),
        "invalid_limit",
    );
    decoded(
        &cli(
            "agent-report",
            &[
                "--limits",
                output_limit.path(),
                "--max-output-bytes",
                "2048",
            ],
        ),
        0,
    );
    let page_limit = LimitsFile::new(r#"{"max_response_items":1}"#);
    assert_error(
        &cli(
            "agent-report",
            &["--limits", page_limit.path(), "--page-size", "2"],
        ),
        "invalid_limit",
    );
    decoded(&cli("agent-report", &["--limits", page_limit.path()]), 0);
    let sheets_limit = LimitsFile::new(r#"{"max_sheets":2}"#);
    assert_error(
        &cli("agent-report", &["--limits", sheets_limit.path()]),
        "extraction_failed",
    );
    let invalid = LimitsFile::new(r#"{"unknown_limit":1}"#);
    assert_error(
        &cli("agent-report", &["--limits", invalid.path()]),
        "invalid_limits",
    );
}
