mod support;

use std::{
    fs,
    io::{Cursor, Read, Write},
    process::Command,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

use support::{TestDirectory, fixture};

const DIRECTORY_PREFIX: &str = "untack-content-export";

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_untack"))
}

#[test]
fn markdown_stdout_and_atomic_file_are_identical_and_metadata_free() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = fixture("agent-tables");
    let path = directory.path.join("content.md");
    let stdout = cli().arg("export").arg(&input).output().unwrap();
    assert!(
        matches!(stdout.status.code(), Some(0 | 2)),
        "{:?}",
        stdout.stderr
    );
    let document = String::from_utf8(stdout.stdout).unwrap();
    assert!(document.starts_with("## "));
    for value in [
        "sha256:",
        "Source:",
        "Formula view:",
        "Extraction status:",
        "[explicit blank]",
    ] {
        assert!(!document.contains(value));
    }
    let saved = cli()
        .arg("export")
        .arg(&input)
        .arg("--output")
        .arg(&path)
        .output()
        .unwrap();
    assert_eq!(saved.status.code(), stdout.status.code());
    assert!(saved.stderr.is_empty());
    let receipt: serde_json::Value = serde_json::from_slice(&saved.stdout).unwrap();
    assert_eq!(receipt["saved"], true);
    assert_eq!(receipt["format"], "markdown");
    assert_eq!(fs::read_to_string(&path).unwrap(), document);
    let failed = cli()
        .arg("export")
        .arg(&input)
        .arg("--output")
        .arg(&path)
        .args(["--max-output-bytes", "1"])
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(1));
    assert!(failed.stdout.is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), document);
    assert_eq!(fs::read_dir(&directory.path).unwrap().count(), 1);
}

#[test]
#[cfg(unix)]
fn export_with_non_utf8_output_path_reports_an_error_before_writing() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let destination = directory.path.join(OsStr::from_bytes(b"output-\xff.md"));

    let output = cli()
        .arg("export")
        .arg(fixture("agent-tables"))
        .arg("--output")
        .arg(&destination)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], "serialization_error");
    assert_eq!(fs::read_dir(&directory.path).unwrap().count(), 0);
}

#[test]
fn export_refuses_source_overwrite_and_supports_sheet_selection() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = directory.path.join("source.cell");
    fs::copy(fixture("agent-tables"), &input).unwrap();
    let before = fs::read(&input).unwrap();
    let output = cli()
        .arg("export")
        .arg(&input)
        .arg("--output")
        .arg(&input)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(before, fs::read(&input).unwrap());
    let selected = cli()
        .arg("export")
        .arg(&input)
        .args(["--sheet", "표문맥"])
        .output()
        .unwrap();
    assert!(matches!(selected.status.code(), Some(0 | 2)));
    let text = String::from_utf8(selected.stdout).unwrap();
    assert_eq!(text.matches("## ").count(), 1);
    let missing = cli()
        .arg("export")
        .arg(&input)
        .args(["--sheet", "not a sheet"])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert!(missing.stdout.is_empty());
}

#[test]
fn view_is_the_existing_html_saved_values_presentation() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = fixture("agent-tables");
    let target = directory.path.join("view.html");
    let viewed = cli()
        .arg("view")
        .arg(&input)
        .args(["--sheet", "표문맥", "--range", "A1:C10"])
        .arg("--output")
        .arg(&target)
        .output()
        .unwrap();
    assert!(
        matches!(viewed.status.code(), Some(0 | 2)),
        "{:?}",
        viewed.stderr
    );
    let expected = cli()
        .arg("read-table")
        .arg(&input)
        .args([
            "--sheet",
            "표문맥",
            "--range",
            "A1:C10",
            "--format",
            "html",
            "--formula-view",
            "saved-values",
        ])
        .output()
        .unwrap();
    assert_eq!(expected.status.code(), viewed.status.code());
    let envelope: serde_json::Value = serde_json::from_slice(&expected.stdout).unwrap();
    assert_eq!(
        fs::read_to_string(target).unwrap(),
        envelope["html"].as_str().unwrap()
    );
}

#[test]
fn clear_and_encrypted_exports_do_not_expand_invisible_shared_expressions() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let template = fixture("cell-semantics");
    let mut archive = ZipArchive::new(Cursor::new(fs::read(template).unwrap())).unwrap();
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let mut sheet = format!(
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><f t="shared" si="0" ref="A1:A100">IF(B1,"{}",0)</f><v>1.00</v></c></row>"#,
        "x".repeat(500)
    );
    for row in 2..=100 {
        sheet.push_str(&format!(
            r#"<row r="{row}"><c r="A{row}"><f t="shared" si="0"/><v>1.00</v></c></row>"#
        ));
    }
    sheet.push_str("</sheetData></worksheet>");
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let name = part.name().unwrap().into_owned();
        writer
            .start_file(&name, SimpleFileOptions::default())
            .unwrap();
        let mut body = Vec::new();
        part.read_to_end(&mut body).unwrap();
        writer
            .write_all(if name == "xl/worksheets/sheet1.xml" {
                sheet.as_bytes()
            } else {
                &body
            })
            .unwrap();
    }
    let clear = writer.finish().unwrap().into_inner();
    let password = "synthetic-export-password";
    let secret = directory.path.join("password.txt");
    fs::write(&secret, password).unwrap();
    let limits = directory.path.join("limits.json");
    fs::write(&limits, r#"{"max_decoded_text_bytes":30000}"#).unwrap();
    let expected = untack_core::export::markdown(
        &untack_core::extract::extract_bytes(clear.clone(), &Default::default()).unwrap(),
        None,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(expected.matches("1.00").count(), 100);
    for encrypted in [false, true] {
        let source = directory.path.join(if encrypted {
            "encrypted.xlsx"
        } else {
            "clear.xlsx"
        });
        let input = if encrypted {
            msoffice_crypto::encrypt_ooxml(&clear, password).unwrap()
        } else {
            clear.clone()
        };
        fs::write(&source, &input).unwrap();
        for operation in ["export", "extract"] {
            let mut command = cli();
            command
                .arg(operation)
                .arg(&source)
                .arg("--limits")
                .arg(&limits);
            if encrypted {
                command.arg("--password-file").arg(&secret);
            }
            let output = command.output().unwrap();
            if operation == "export" {
                assert!(
                    matches!(output.status.code(), Some(0 | 2)),
                    "{:?}",
                    output.stderr
                );
                assert_eq!(output.stdout, expected.as_bytes());
                assert!(output.stderr.is_empty());
            } else {
                assert_eq!(output.status.code(), Some(1));
                assert!(output.stdout.is_empty());
                assert!(
                    String::from_utf8(output.stderr)
                        .unwrap()
                        .contains("decoded model text bytes")
                );
            }
        }
        assert_eq!(fs::read(source).unwrap(), input);
    }
}
