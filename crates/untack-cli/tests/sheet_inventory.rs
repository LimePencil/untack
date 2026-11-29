//! Compact sheet discovery keeps the full inventory and extraction caveats visible.

use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/synthetic")
        .join(format!("{name}.cell"))
}

fn cli(name: &str, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("sheets")
        .arg(fixture(name))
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
