//! Formula presentation changes use saved evidence and leave the default CLI contract intact.

mod support;

use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use support::{TestDirectory, fixture};

const DIRECTORY_PREFIX: &str = "untack-formula-view-test";

fn command(input: &Path, sheet: &str, range: &str, format: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_untack"));
    command
        .arg("read-table")
        .arg(input)
        .args(["--sheet", sheet, "--range", range, "--format", format]);
    command
}

fn decoded(output: &Output) -> Value {
    assert!(
        matches!(output.status.code(), Some(0 | 2)),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn unescape(text: &str) -> String {
    text.replace("&#91;", "[")
        .replace("&#93;", "]")
        .replace("&#34;", "\"")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

// Requests in these tests contain one column, so the Markdown data cell is unambiguous.
fn displayed_cell(document: &str, address: &str, format: &str) -> String {
    let value = if format == "html" {
        document
            .split_once(&format!("data-address=\"{address}\""))
            .unwrap()
            .1
            .split_once("<span class=\"value\">")
            .unwrap()
            .1
            .split_once("</span>")
            .unwrap()
            .0
    } else {
        let row = address.trim_start_matches(|character: char| character.is_ascii_alphabetic());
        document
            .lines()
            .find_map(|line| line.strip_prefix(&format!("| {row} | ")))
            .unwrap()
            .strip_suffix(&format!(" [{address}] |"))
            .unwrap()
    };
    unescape(value)
}

#[test]
fn default_and_explicit_evidence_keep_identical_envelopes_and_presentation_receipts() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = fixture("agent-report");
    for format in ["markdown", "html"] {
        let baseline = command(&input, "사업비", "B8", format).output().unwrap();
        let evidence = command(&input, "사업비", "B8", format)
            .args(["--formula-view", "evidence"])
            .output()
            .unwrap();
        let response = decoded(&baseline);
        assert_eq!(evidence.status.code(), baseline.status.code());
        assert_eq!(evidence.stdout, baseline.stdout);
        assert!(evidence.stderr.is_empty());
        assert!(response.get("formula_view").is_none());
        assert!(
            displayed_cell(response[format].as_str().unwrap(), "B8", format)
                .contains("formula: SUM(B4:B5); saved: 3000; freshness: unknown")
        );

        let target = directory.path.join(format!("report.{format}"));
        let saved = command(&input, "사업비", "B8", format)
            .arg("--output")
            .arg(&target)
            .output()
            .unwrap();
        let explicit = command(&input, "사업비", "B8", format)
            .args(["--formula-view", "evidence"])
            .arg("--output")
            .arg(&target)
            .output()
            .unwrap();
        let receipt = decoded(&saved);
        assert_eq!(receipt["saved"], true);
        assert_eq!(receipt["presentation"], response["presentation"]);
        assert_eq!(receipt["presentation"]["original_formula_records"], 1);
        assert_eq!(receipt["presentation"]["formulas_evaluated"], false);
        assert!(receipt.get("formula_view").is_none());
        assert_eq!(explicit.stdout, saved.stdout);
        assert_eq!(explicit.status.code(), saved.status.code());
        assert!(explicit.stderr.is_empty());
        assert_eq!(fs::read_to_string(&target).unwrap(), response[format]);
    }
}

#[test]
fn saved_values_show_cached_numbers_and_preserve_missing_empty_and_error_states() {
    for format in ["markdown", "html"] {
        let input = fixture("cell-semantics");
        let output = command(&input, "의미", "B1:B4", format)
            .args(["--formula-view", "saved-values"])
            .output()
            .unwrap();
        let response = decoded(&output);
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(response["formula_view"], "saved_values");
        let document = response[format].as_str().unwrap();
        assert_eq!(
            displayed_cell(document, "B1", format),
            "[missing saved result]"
        );
        assert!(displayed_cell(document, "B2", format).contains("[present-empty saved result]"));
        assert_eq!(displayed_cell(document, "B3", format), "0");
        assert_eq!(
            displayed_cell(document, "B4", format),
            "[saved error] #DIV/0!"
        );
        assert!(document.contains("No formulas are evaluated."));
        assert!(document.contains("freshness is unknown"));
        let original = unescape(document);
        assert!(original.contains("\"text\":\"1+1\""));
        assert!(original.contains("\"text\":\"1-1\""));
        assert!(original.contains("\"text\":\"1/0\""));
        assert!(original.contains("\"freshness\":\"unknown\""));
        if format == "html" {
            assert_eq!(
                document
                    .matches("<details class=\"formula-evidence\">")
                    .count(),
                4
            );
        } else {
            assert!(document.contains("## Original formula evidence"));
            assert!(document.contains("Formula [B3] — Source: sha256:"));
        }

        let input = fixture("agent-report");
        let output = command(&input, "사업비", "B8", format)
            .args(["--formula-view", "saved-values"])
            .output()
            .unwrap();
        let response = decoded(&output);
        assert_eq!(
            displayed_cell(response[format].as_str().unwrap(), "B8", format),
            "3000"
        );
    }
}

#[test]
fn saved_value_exports_identify_view_and_preserve_input_and_output_on_failures() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = fixture("cell-semantics");
    let original = fs::read(&input).unwrap();
    for format in ["markdown", "html"] {
        let target = directory.path.join(format!("report.{format}"));
        let baseline = command(&input, "의미", "B1:B4", format)
            .args(["--formula-view", "saved-values"])
            .output()
            .unwrap();
        let response = decoded(&baseline);
        let output = command(&input, "의미", "B1:B4", format)
            .args(["--formula-view", "saved-values"])
            .arg("--output")
            .arg(&target)
            .output()
            .unwrap();
        let receipt = decoded(&output);
        let exported = fs::read(&target).unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert_eq!(receipt["formula_view"], "saved_values");
        assert_eq!(receipt["source"], response["source"]);
        assert_eq!(receipt["extraction_status"], "partial");
        assert_eq!(receipt["complete_for_requested_range"], true);
        assert_eq!(receipt["bytes"], exported.len());
        assert_eq!(exported, response[format].as_str().unwrap().as_bytes());
        for (arguments, code) in [
            (vec!["--formula-view", "recalculate"], "invalid_arguments"),
            (
                vec!["--formula-view", "saved-values", "--max-cell-bytes", "32"],
                "table_request_failed",
            ),
        ] {
            let rejected = command(&input, "의미", "B1:B4", format)
                .args(arguments)
                .arg("--output")
                .arg(&target)
                .output()
                .unwrap();
            assert_eq!(rejected.status.code(), Some(1));
            assert!(rejected.stdout.is_empty());
            let error: Value = serde_json::from_slice(&rejected.stderr).unwrap();
            assert_eq!(error["error"]["code"], code);
            assert_eq!(fs::read(&target).unwrap(), exported);
        }
    }
    assert_eq!(fs::read(&input).unwrap(), original);
    assert_eq!(fs::read_dir(&directory.path).unwrap().count(), 2);
}
