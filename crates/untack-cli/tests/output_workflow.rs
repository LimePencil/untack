//! Direct table exports preserve evidence, exit status, and existing files on failure.

mod support;

use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use support::{TestDirectory, fixture};

const DIRECTORY_PREFIX: &str = "untack-output-test";

fn sorted_entries(path: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    paths.sort();
    paths
}

fn command(input: &Path, sheet: &str, range: &str, format: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_untack"));
    command
        .arg("read-table")
        .arg(input)
        .args(["--sheet", sheet, "--range", range, "--format", format]);
    command
}

fn success(output: &Output, status: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(status),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    serde_json::from_slice(&output.stdout).unwrap()
}

fn failure(output: &Output, code: &str) {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], code);
}

#[test]
fn direct_exports_match_json_fields_and_keep_complete_and_partial_exit_status() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    for (name, sheet, range, status) in [
        ("agent-tables", "표문맥", "A1:C10", 0),
        ("unsupported-features", "기능", "A1", 2),
    ] {
        for format in ["markdown", "html"] {
            let input = fixture(name);
            let before = fs::read(&input).unwrap();
            let baseline = command(&input, sheet, range, format).output().unwrap();
            let envelope = success(&baseline, status);
            let target = directory.path.join(format!("{name}.{format}"));
            let output = command(&input, sheet, range, format)
                .arg("--output")
                .arg(&target)
                .output()
                .unwrap();
            let receipt = success(&output, status);
            let rendered = envelope[format].as_str().unwrap().as_bytes();
            assert_eq!(fs::read(&target).unwrap(), rendered);
            assert_eq!(receipt["source"], envelope["source"]);
            assert_eq!(receipt["extraction_status"], envelope["extraction_status"]);
            assert_eq!(receipt["complete_for_requested_range"], true);
            assert_eq!(receipt["format"], format);
            assert_eq!(receipt["output_path"], target.to_str().unwrap());
            assert_eq!(receipt["bytes"], rendered.len());
            assert_eq!(receipt["saved"], true);
            assert_eq!(receipt["presentation"], envelope["presentation"]);
            assert_eq!(
                receipt["exit_status_reason"],
                if status == 2 {
                    "partial_workbook_extraction"
                } else {
                    "complete"
                }
            );
            assert_eq!(fs::read(&input).unwrap(), before);
        }
    }
    assert_eq!(sorted_entries(&directory.path).len(), 4);
}

#[test]
fn table_commands_bind_workbook_bytes_before_selecting_or_writing() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = directory.path.join("source.cell");
    let original = fs::read(fixture("agent-report")).unwrap();
    let replacement = fs::read(fixture("cell-semantics")).unwrap();
    let hash = untack_core::images::sha256_hex(&original);
    let replacement_hash = untack_core::images::sha256_hex(&replacement);
    assert_ne!(hash, replacement_hash);
    let uppercase = hash.to_ascii_uppercase();
    let pin = ["--expected-file-hash", uppercase.as_str()];
    for (operation, document_field, options) in [
        ("tables", None, &[][..]),
        ("read-table", Some("markdown"), &["--range", "A1:D2"][..]),
        (
            "read-table",
            Some("html"),
            &["--range", "A1:D2", "--format", "html"][..],
        ),
        ("view", Some("html"), &["--range", "A1:D2"][..]),
    ] {
        fs::write(&input, &original).unwrap();
        let run = |sheet_id, extra: &[&str]| {
            Command::new(env!("CARGO_BIN_EXE_untack"))
                .arg(operation)
                .arg(&input)
                .args(["--sheet-id", sheet_id])
                .args(options)
                .args(extra)
                .output()
                .unwrap()
        };
        let baseline = run("sheet:1", &[]);
        let expected = success(&baseline, 0);
        let pinned = run("sheet:1", &pin);
        success(&pinned, 0);
        assert_eq!(pinned.stdout, baseline.stdout, "{operation} {options:?}");
        failure(
            &run("sheet:1", &["--expected-file-hash", "bad"]),
            "invalid_arguments",
        );

        let target = directory
            .path
            .join(format!("{operation}.{}", document_field.unwrap_or("json")));
        let saved = document_field.map(|format| {
            let target = target.to_str().unwrap();
            let unpinned = run("sheet:1", &["--output", target]);
            let receipt = success(&unpinned, 0);
            let pinned = run("sheet:1", &["--output", target, pin[0], pin[1]]);
            success(&pinned, 0);
            assert_eq!(pinned.stdout, unpinned.stdout);
            let bytes = fs::read(target).unwrap();
            assert_eq!(bytes, expected[format].as_str().unwrap().as_bytes());
            assert_eq!(receipt["source"]["file_hash"], hash);
            assert_eq!(receipt["bytes"], bytes.len());
            bytes
        });
        assert_eq!(fs::read(&input).unwrap(), original);

        fs::write(&input, &replacement).unwrap();
        let next = success(&run("sheet:1", &[]), 2);
        if document_field.is_some() {
            assert_eq!(next["source"]["sheet_id"], expected["source"]["sheet_id"]);
            assert_eq!(next["source"]["range"], expected["source"]["range"]);
            assert_eq!(next["source"]["file_hash"], replacement_hash);
        } else {
            assert_eq!(next["file_hash"], replacement_hash);
        }
        failure(&run("sheet:1", &pin), "changed_input");
        failure(&run("sheet:missing", &pin), "changed_input");
        if let Some(saved) = saved {
            let absent = directory.path.join("absent");
            for output in [&target, &absent] {
                failure(
                    &run(
                        "sheet:1",
                        &["--output", output.to_str().unwrap(), pin[0], pin[1]],
                    ),
                    "changed_input",
                );
            }
            assert_eq!(fs::read(&target).unwrap(), saved);
            assert!(!absent.exists());
        }
    }
}

#[test]
fn password_table_pin_identifies_the_original_encrypted_container() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = directory.path.join("encrypted.xlsx");
    let password = directory.path.join("password");
    let secret = "authored-table-pin";
    let clear = fs::read(fixture("agent-report")).unwrap();
    let encrypted = msoffice_crypto::encrypt_ooxml(&clear, secret).unwrap();
    let clear_hash = untack_core::images::sha256_hex(&clear);
    let encrypted_hash = untack_core::images::sha256_hex(&encrypted);
    fs::write(&input, encrypted).unwrap();
    fs::write(&password, secret).unwrap();
    let run = |hash: &str| {
        command(&input, "사업비", "A1:D2", "html")
            .arg("--password-file")
            .arg(&password)
            .args(["--expected-file-hash", hash])
            .output()
            .unwrap()
    };
    let result = success(&run(&encrypted_hash), 0);
    assert_eq!(result["source"]["file_hash"], encrypted_hash);
    failure(&run(&clear_hash), "changed_input");
}

#[test]
fn regular_output_is_replaced_and_render_failures_preserve_existing_bytes() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let target = directory.path.join("report.md");
    fs::write(&target, b"previous report").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
    }
    let input = fixture("agent-tables");
    let written = command(&input, "표문맥", "A1:C10", "markdown")
        .arg("--output")
        .arg(&target)
        .output()
        .unwrap();
    success(&written, 0);
    let original = fs::read(&target).unwrap();
    assert!(original.starts_with(b"Source: sha256:"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
    for arguments in [vec!["--max-rows", "1"], vec!["--max-output-bytes", "256"]] {
        let rejected = command(&input, "표문맥", "A1:C10", "markdown")
            .args(arguments)
            .arg("--output")
            .arg(&target)
            .output()
            .unwrap();
        failure(&rejected, "table_request_failed");
        assert_eq!(fs::read(&target).unwrap(), original);
        assert_eq!(sorted_entries(&directory.path), vec![target.clone()]);
    }
    let missing = directory.path.join("not-created.html");
    let rejected = command(&input, "표문맥", "A1:B1", "html")
        .arg("--output")
        .arg(&missing)
        .output()
        .unwrap();
    failure(&rejected, "table_request_failed");
    assert!(!missing.exists());
    assert_eq!(sorted_entries(&directory.path), vec![target]);
}

#[test]
fn receipt_byte_limit_is_checked_before_changing_the_destination() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = fixture("agent-tables");
    let baseline = command(&input, "표문맥", "C1", "markdown")
        .output()
        .unwrap();
    success(&baseline, 0);
    let budget = baseline.stdout.len();
    let mut parent = directory.path.clone();
    // The path makes the receipt larger than the already validated table envelope.
    while parent.as_os_str().len() < budget + 100 {
        parent.push("long-directory-name-for-a-bounded-export-receipt");
    }
    fs::create_dir_all(&parent).unwrap();
    let target = parent.join("report.md");
    fs::write(&target, b"keep this report").unwrap();
    let rejected = command(&input, "표문맥", "C1", "markdown")
        .args(["--max-output-bytes", &budget.to_string()])
        .arg("--output")
        .arg(&target)
        .output()
        .unwrap();
    failure(&rejected, "output_limit");
    assert_eq!(fs::read(&target).unwrap(), b"keep this report");
    assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);
}

#[test]
fn input_paths_directories_and_missing_parents_are_refused_without_mutation() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = directory.path.join("source.cell");
    let original = fs::read(fixture("agent-tables")).unwrap();
    fs::write(&input, &original).unwrap();
    let child = directory.path.join("child");
    fs::create_dir(&child).unwrap();
    for target in [&input, &child.join("../source.cell"), &directory.path] {
        let rejected = command(&input, "표문맥", "A1:C10", "markdown")
            .arg("--output")
            .arg(target)
            .output()
            .unwrap();
        failure(&rejected, "invalid_output");
        assert_eq!(fs::read(&input).unwrap(), original);
    }
    let rejected = command(&input, "표문맥", "A1:C10", "markdown")
        .arg("--output")
        .arg(directory.path.join("missing/report.md"))
        .output()
        .unwrap();
    failure(&rejected, "output_io");
    assert_eq!(sorted_entries(&directory.path).len(), 2);
    assert!(fs::read_dir(child).unwrap().next().is_none());
}

#[cfg(unix)]
#[test]
fn symlink_and_hardlink_input_aliases_and_other_symlink_outputs_are_refused() {
    use std::os::unix::fs::symlink;
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = directory.path.join("source.cell");
    let original = fs::read(fixture("agent-tables")).unwrap();
    fs::write(&input, &original).unwrap();
    let hardlink = directory.path.join("hardlink.md");
    fs::hard_link(&input, &hardlink).unwrap();
    let softlink = directory.path.join("softlink.md");
    symlink(&input, &softlink).unwrap();
    let other = directory.path.join("existing-report.md");
    fs::write(&other, b"untouched report").unwrap();
    let other_link = directory.path.join("other-link.md");
    symlink(&other, &other_link).unwrap();
    let dangling = directory.path.join("dangling.md");
    symlink(directory.path.join("absent.md"), &dangling).unwrap();
    for target in [&hardlink, &softlink, &other_link, &dangling] {
        let rejected = command(&input, "표문맥", "A1:C10", "markdown")
            .arg("--output")
            .arg(target)
            .output()
            .unwrap();
        failure(&rejected, "invalid_output");
        assert_eq!(fs::read(&input).unwrap(), original);
        assert_eq!(fs::read(&other).unwrap(), b"untouched report");
    }
    assert_eq!(sorted_entries(&directory.path).len(), 6);
    assert_eq!(fs::read_link(&softlink).unwrap(), input);
    assert!(!directory.path.join("absent.md").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn failed_temporary_write_preserves_existing_output_and_removes_temporary_file() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let target = directory.path.join("report.html");
    fs::write(&target, b"previous report").unwrap();
    // A small file-size limit makes write_all fail after creating/writing the temporary file.
    // Ignore SIGXFSZ so the CLI receives EFBIG and exercises normal error cleanup.
    let rejected = Command::new("/bin/sh")
        .args([
            "-c",
            "trap '' XFSZ; ulimit -f 1; exec \"$@\"",
            "export-test",
        ])
        .arg(env!("CARGO_BIN_EXE_untack"))
        .arg("read-table")
        .arg(fixture("agent-tables"))
        .args([
            "--sheet",
            "표문맥",
            "--range",
            "A1:C10",
            "--format",
            "html",
            "--output",
        ])
        .arg(&target)
        .output()
        .unwrap();
    failure(&rejected, "output_io");
    assert_eq!(fs::read(&target).unwrap(), b"previous report");
    assert_eq!(sorted_entries(&directory.path), vec![target]);
}

#[test]
fn direct_document_budget_is_exact_utf8_bytes_and_stdout_stays_strict() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = fixture("agent-tables");
    for format in ["markdown", "html"] {
        for view in ["evidence", "saved-values"] {
            let baseline = command(&input, "표문맥", "A1:C10", format)
                .args(["--formula-view", view])
                .output()
                .unwrap();
            let envelope = success(&baseline, 0);
            let document = envelope[format].as_str().unwrap().as_bytes();
            let budget = document.len().to_string();
            assert!(baseline.stdout.len() > document.len());
            let target = directory.path.join(format!("{format}-{view}"));
            let written = command(&input, "표문맥", "A1:C10", format)
                .args(["--formula-view", view, "--max-output-bytes", &budget])
                .arg("--output")
                .arg(&target)
                .output()
                .unwrap();
            let receipt = success(&written, 0);
            assert_eq!(receipt["bytes"], document.len());
            assert!(written.stdout.len() <= document.len());
            assert_eq!(fs::read(&target).unwrap(), document);
            let strict = command(&input, "표문맥", "A1:C10", format)
                .args(["--formula-view", view, "--max-output-bytes", &budget])
                .output()
                .unwrap();
            failure(&strict, "table_request_failed");
            let short = command(&input, "표문맥", "A1:C10", format)
                .args([
                    "--formula-view",
                    view,
                    "--max-output-bytes",
                    &(document.len() - 1).to_string(),
                ])
                .arg("--output")
                .arg(&target)
                .output()
                .unwrap();
            failure(&short, "table_request_failed");
            assert_eq!(fs::read(&target).unwrap(), document);
        }
    }
    assert_eq!(sorted_entries(&directory.path).len(), 4);
}

#[test]
fn receipt_exact_boundary_includes_newline_and_failure_preserves_file() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = fixture("agent-tables");
    for format in ["markdown", "html"] {
        let mut parent = directory.path.clone();
        while parent.as_os_str().len() < 3000 {
            parent.push("long-directory-for-receipt-boundary");
        }
        fs::create_dir_all(&parent).unwrap();
        let target = parent.join(format!("report.{format}"));
        let baseline = command(&input, "표문맥", "C2", format)
            .arg("--output")
            .arg(&target)
            .output()
            .unwrap();
        let receipt = success(&baseline, 0);
        assert_eq!(baseline.stdout.last(), Some(&b'\n'));
        let budget = baseline.stdout.len();
        assert!(budget > receipt["bytes"].as_u64().unwrap() as usize);
        let exact = command(&input, "표문맥", "C2", format)
            .args(["--max-output-bytes", &budget.to_string()])
            .arg("--output")
            .arg(&target)
            .output()
            .unwrap();
        success(&exact, 0);
        assert_eq!(exact.stdout, baseline.stdout);
        fs::write(&target, b"keep previous bytes").unwrap();
        let short = command(&input, "표문맥", "C2", format)
            .args(["--max-output-bytes", &(budget - 1).to_string()])
            .arg("--output")
            .arg(&target)
            .output()
            .unwrap();
        failure(&short, "output_limit");
        assert_eq!(fs::read(&target).unwrap(), b"keep previous bytes");
        assert_eq!(
            fs::read_dir(&parent).unwrap().count(),
            if format == "markdown" { 1 } else { 2 }
        );
    }
}
