mod support;

use std::{
    fs,
    io::{Cursor, Write},
    path::Path,
    process::{Command, ExitStatus},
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

fn exported(input: &Path, args: &[&str]) -> (String, ExitStatus) {
    let result = cli().arg("export").arg(input).args(args).output().unwrap();
    assert!(
        matches!(result.status.code(), Some(0 | 2)) && result.stderr.is_empty(),
        "{}: {}",
        input.display(),
        String::from_utf8_lossy(&result.stderr)
    );
    (String::from_utf8(result.stdout).unwrap(), result.status)
}

#[test]
fn visible_markdown_is_byte_identical_when_all_content_is_visible() {
    let input = fixture("cell-semantics");
    assert_eq!(
        exported(&input, &["--exclude-hidden"]),
        exported(&input, &[])
    );
}

#[test]
fn visible_markdown_uses_saved_hancell_visibility() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    for (name, omitted, retained) in [
        (
            "ledger-native.cell",
            &["## Private Notes", "hidden source", "Unit Price"][..],
            &["## Ledger", "Reviewed in HanCell.", "Grand total|12.5"][..],
        ),
        (
            "ledger-ooxml.cell",
            &["## Private Notes", "hidden source", "Unit Price"],
            &["## Ledger", "Reviewed in HanCell.", "Grand total|12.5"],
        ),
        (
            "visibility-links-native.cell",
            &[
                "## 보관 원본",
                "## Draft Data",
                "Quality tag hidden row",
                "Quality tag hidden column",
            ],
            &[
                "## Ops' Review",
                "Stored note on blank cell",
                "https://example.invalid/reference",
            ],
        ),
        (
            "drawings-native.cell",
            &["Hidden drawing content"],
            &["Ordinary worksheet value", "Review note"],
        ),
        (
            "pictures-native.cell",
            &["[Image image1 at B7,", "[Image image2 at I6,"],
            &[
                "[Image image3 at B12:B14,",
                "[Image image4 at L6:N6,",
                "[Image image7 at B22,",
            ],
        ),
    ] {
        let input = fixtures.join(name);
        let (all, status) = exported(&input, &[]);
        let (visible, visible_status) = exported(&input, &["--exclude-hidden"]);
        assert_eq!(visible_status, status, "{name}");
        for text in omitted {
            assert!(all.contains(text), "{name}: missing source text {text}");
            assert!(!visible.contains(text), "{name}: retained {text}");
        }
        for text in retained {
            assert!(visible.contains(text), "{name}: lost {text}");
        }
    }

    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let destination = directory.path.join("exports.md");
    fs::write(&destination, "existing document").unwrap();
    for (selector, sheet) in [("--sheet", "Draft Data"), ("--sheet-id", "sheet1")] {
        let result = cli()
            .arg("export")
            .arg(fixtures.join("visibility-links-native.cell"))
            .args(["--exclude-hidden", selector, sheet, "--output"])
            .arg(&destination)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(result.stdout.is_empty());
        let error: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
        assert_eq!(error["error"]["code"], "hidden_sheet_excluded");
        assert_eq!(
            fs::read_to_string(&destination).unwrap(),
            "existing document"
        );
    }
}

fn workbook_with_sheet(template: &str, sheet: &str, extra_parts: &[(&str, &str)]) -> Vec<u8> {
    let template = fixture(template);
    let mut archive = ZipArchive::new(Cursor::new(fs::read(template).unwrap())).unwrap();
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let name = part.name().unwrap().into_owned();
        writer
            .start_file(&name, SimpleFileOptions::default())
            .unwrap();
        if name == "xl/worksheets/sheet1.xml" {
            writer.write_all(sheet.as_bytes()).unwrap();
        } else {
            std::io::copy(&mut part, &mut writer).unwrap();
        }
    }
    for &(name, body) in extra_parts {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(body.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn visible_markdown_uses_ooxml_cell_anchors_and_default_row_visibility() {
    let directory = TestDirectory::new(DIRECTORY_PREFIX);
    let input = directory.path.join("source.xlsx");
    let sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
        <sheetFormatPr defaultRowHeight="15" zeroHeight="1"/>
        <cols><col min="2" max="2" hidden="1"/></cols>
        <sheetData>
            <row r="1" hidden="0"><c r="B1" t="inlineStr"><is><t>Hidden merge anchor</t></is></c>
                <c r="C1" t="inlineStr"><is><t>Covered left</t></is></c>
                <c r="D1" t="inlineStr"><is><t>Covered right</t></is></c>
                <c r="E1"/><c r="F1"/><c r="G1"/><c r="H1"/>
            </row>
            <row r="3" hidden="0"><c r="C3" t="inlineStr"><is><t>Visible row</t></is></c></row>
            <row r="4" hidden="1"><c r="C4" t="inlineStr"><is><t>Hidden row value</t></is></c></row>
        </sheetData>
        <mergeCells count="1"><mergeCell ref="B1:D1"/></mergeCells>
        <hyperlinks>
            <hyperlink ref="A2:A3" location="D1" tooltip="Default hidden row link"/>
            <hyperlink ref="B1:C1" location="C1" display="Hidden column link"/>
            <hyperlink ref="C3" location="D1" tooltip="Visible link"/>
        </hyperlinks>
        <drawing r:id="drawing"/>
    </worksheet>"#;
    let bytes = workbook_with_sheet(
        "date1904",
        sheet,
        &[
            (
                "xl/worksheets/_rels/sheet1.xml.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="comments" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="../comments1.xml"/>
            <Relationship Id="threads" Type="http://schemas.microsoft.com/office/2017/10/relationships/threadedComment" Target="../threadedComments/threadedComment1.xml"/>
            <Relationship Id="drawing" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="../drawings/drawing1.xml"/>
        </Relationships>"#,
            ),
            (
                "xl/comments1.xml",
                r#"<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
            <authors><author>Reader</author></authors><commentList>
                <comment ref="B1" authorId="0"><text><t>Attached hidden comment</t></text></comment>
                <comment ref="A2" authorId="0"><text><t>Default hidden row comment</t></text></comment>
                <comment ref="C3" authorId="0"><text><t>Visible cell comment</t></text></comment>
            </commentList>
        </comments>"#,
            ),
            (
                "xl/threadedComments/threadedComment1.xml",
                r#"<ThreadedComments xmlns="http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments">
            <threadedComment ref="B3" id="{HIDDEN}" personId="{P}"><text>Hidden thread</text></threadedComment>
            <threadedComment id="{UNANCHORED}" personId="{P}"><text>Unanchored thread</text></threadedComment>
        </ThreadedComments>"#,
            ),
            (
                "xl/drawings/drawing1.xml",
                r#"<x:wsDr xmlns:x="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
            <x:oneCellAnchor><x:from><x:col>0</x:col><x:row>1</x:row></x:from>
                <x:sp><x:txBody><a:p><a:r><a:t>Default hidden row drawing</a:t></a:r></a:p></x:txBody></x:sp>
            </x:oneCellAnchor>
            <x:absoluteAnchor><x:sp><x:txBody><a:p><a:r><a:t>Unanchored drawing</a:t></a:r></a:p></x:txBody></x:sp></x:absoluteAnchor>
        </x:wsDr>"#,
            ),
        ],
    );
    fs::write(&input, &bytes).unwrap();
    let (all, all_status) = exported(&input, &[]);
    let (visible, visible_status) =
        exported(&input, &["--exclude-hidden", "--sheet-id", "sheet:1"]);
    assert_eq!(visible_status, all_status);
    for excluded in [
        "Hidden merge anchor",
        "Hidden row value",
        "Default hidden row link",
        "Hidden column link",
        "Attached hidden comment",
        "Default hidden row comment",
        "Hidden thread",
        "Default hidden row drawing",
    ] {
        assert!(all.contains(excluded), "missing source text {excluded}");
        assert!(!visible.contains(excluded), "retained {excluded}");
    }
    for retained in [
        "Covered left<br>Covered right",
        "Visible row<br>Comment (Reader): Visible cell comment<br>D1<br>Visible link",
        "Unanchored thread",
        "Unanchored drawing",
    ] {
        assert!(visible.contains(retained), "lost {retained}: {visible}");
    }

    let byte_limit = visible.len().to_string();
    assert_eq!(
        exported(
            &input,
            &["--exclude-hidden", "--max-output-bytes", &byte_limit]
        ),
        (visible.clone(), visible_status),
    );
    let destination = directory.path.join("content.md");
    let saved = cli()
        .arg("export")
        .arg(&input)
        .args(["--exclude-hidden", "--output"])
        .arg(&destination)
        .output()
        .unwrap();
    assert_eq!(saved.status, visible_status);
    assert!(saved.stderr.is_empty());
    let receipt: serde_json::Value = serde_json::from_slice(&saved.stdout).unwrap();
    assert_eq!(receipt["saved"], true);
    assert_eq!(receipt["format"], "markdown");
    assert_eq!(receipt["bytes"], visible.len());
    assert_eq!(fs::read(&destination).unwrap(), visible.as_bytes());
    assert_eq!(fs::read(&input).unwrap(), bytes);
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
    let clear = workbook_with_sheet("cell-semantics", &sheet, &[]);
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
