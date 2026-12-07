//! Pictures: listing, saving, selection, Markdown placeholders and query items.
mod support;

use serde_json::Value;
use std::{
    fs,
    io::{Cursor, Write},
    path::Path,
    process::{Command, Output},
};
use support::TestDirectory;
use zip::{ZipWriter, write::SimpleFileOptions};

const PREFIX: &str = "untack-images";

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_untack"))
}

fn png() -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend_from_slice(&3u32.to_be_bytes());
    bytes.extend_from_slice(&2u32.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    bytes
}

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn workbook() -> Vec<u8> {
    workbook_with(&png())
}

/// Two sheets. "Report" has one visible and one hidden picture of the stored
/// `picture`, and one linked picture; "Other" has none.
fn workbook_with(picture: &[u8]) -> Vec<u8> {
    workbook_with_report_state(picture, "visible")
}

fn workbook_with_report_state(picture: &[u8], report_state: &str) -> Vec<u8> {
    workbook_with_report(
        picture,
        report_state,
        r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Title</t></is></c></row></sheetData>"#,
    )
}

fn workbook_with_report(picture: &[u8], report_state: &str, report_cells: &str) -> Vec<u8> {
    let drawing = format!(
        r#"<xdr:wsDr xmlns:xdr="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{REL}">
<xdr:twoCellAnchor><xdr:from><xdr:col>1</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>2</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:to><xdr:col>3</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>5</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:to>
<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="2" name="Logo" descr="Company [logo]"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId1"/></xdr:blipFill><xdr:spPr/></xdr:pic><xdr:clientData/></xdr:twoCellAnchor>
<xdr:oneCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>9</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx="1" cy="1"/>
<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="3" name="Secret" hidden="1"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip r:embed="rId1"/></xdr:blipFill><xdr:spPr/></xdr:pic><xdr:clientData/></xdr:oneCellAnchor>
<xdr:absoluteAnchor><xdr:pos x="0" y="0"/><xdr:ext cx="1" cy="1"/>
<xdr:pic><xdr:nvPicPr><xdr:cNvPr id="4" name="Remote"/><xdr:cNvPicPr/></xdr:nvPicPr><xdr:blipFill><a:blip r:link="rId2"/></xdr:blipFill><xdr:spPr/></xdr:pic><xdr:clientData/></xdr:absoluteAnchor>
</xdr:wsDr>"#
    );
    let parts: Vec<(&str, Vec<u8>)> = vec![
        (
            "[Content_Types].xml",
            br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/drawings/drawing1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawing+xml"/></Types>"#.to_vec(),
        ),
        (
            "_rels/.rels",
            format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="rId1" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#).into_bytes(),
        ),
        (
            "xl/workbook.xml",
            format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Report" sheetId="1" state="{report_state}" r:id="rId1"/><sheet name="Other" sheetId="2" r:id="rId2"/></sheets></workbook>"#).into_bytes(),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="rId1" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{REL}/worksheet" Target="worksheets/sheet2.xml"/></Relationships>"#).into_bytes(),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}">{report_cells}<drawing r:id="rId1"/></worksheet>"#).into_bytes(),
        ),
        (
            "xl/worksheets/sheet2.xml",
            format!(r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Plain</t></is></c></row></sheetData></worksheet>"#).into_bytes(),
        ),
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="rId1" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#).into_bytes(),
        ),
        ("xl/drawings/drawing1.xml", drawing.into_bytes()),
        (
            "xl/drawings/_rels/drawing1.xml.rels",
            format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="rId1" Type="{REL}/image" Target="../media/image1.png"/><Relationship Id="rId2" Type="{REL}/image" Target="https://example.invalid/remote.png" TargetMode="External"/></Relationships>"#).into_bytes(),
        ),
        ("xl/media/image1.png", picture.to_vec()),
    ];
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in parts {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&body).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn json_output(command: &mut Command) -> (Value, i32) {
    let output = command.output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    (
        serde_json::from_str(&text).unwrap_or_else(|_| {
            panic!(
                "stdout: {text}\nstderr: {}",
                String::from_utf8_lossy(&output.stderr)
            )
        }),
        output.status.code().unwrap(),
    )
}

fn sha256(bytes: &[u8]) -> String {
    untack_core::images::sha256_hex(bytes)
}

fn assert_error(output: Output, code: &str) {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], code, "{error}");
}

#[test]
fn images_lists_metadata_without_writing_files() {
    let directory = TestDirectory::new(PREFIX);
    let file = directory.path.join("pictures.xlsx");
    fs::write(&file, workbook()).unwrap();
    let (listed, status) = json_output(cli().arg("images").arg(&file));
    // The workbook has unsupported drawing content, so extraction is partial.
    assert_eq!(status, 2);
    assert_eq!(listed["schema_version"], "untack.images.v1");
    assert_eq!(listed["images"].as_array().unwrap().len(), 3);
    assert!(listed.get("output_dir").is_none());
    let first = &listed["images"][0];
    assert_eq!(first["id"], "image1");
    assert_eq!(first["sheet_id"], "sheet:1");
    assert_eq!(first["sheet_name"], "Report");
    assert_eq!(first["name"], "Logo");
    assert_eq!(first["description"], "Company [logo]");
    assert_eq!(first["anchor"], "B3:D6");
    assert_eq!(first["format"], "png");
    assert_eq!(
        (first["width_px"].as_u64(), first["height_px"].as_u64()),
        (Some(3), Some(2))
    );
    assert_eq!(first["sha256"], sha256(&png()));
    assert_eq!(
        first["source"],
        serde_json::json!({"kind": "part", "path": "xl/media/image1.png"})
    );
    assert!(first.get("saved_path").is_none());
    assert_eq!(listed["images"][1]["hidden"], true);
    assert_eq!(
        listed["images"][2]["source"],
        serde_json::json!({"kind": "linked", "target": "https://example.invalid/remote.png"})
    );
    assert!(listed["images"][2]["sha256"].is_null());
    assert_eq!(fs::read_dir(&directory.path).unwrap().count(), 1);
}

#[test]
fn images_filters_by_sheet_hidden_state_and_id() {
    let directory = TestDirectory::new(PREFIX);
    let file = directory.path.join("pictures.xlsx");
    fs::write(&file, workbook()).unwrap();
    let count = |args: &[&str]| {
        json_output(cli().arg("images").arg(&file).args(args)).0["images"]
            .as_array()
            .unwrap()
            .len()
    };
    assert_eq!(count(&["--exclude-hidden"]), 2);
    assert_eq!(count(&["--sheet", "Report"]), 3);
    assert_eq!(count(&["--sheet-id", "sheet:1"]), 3);
    assert_eq!(count(&["--sheet-id", "sheet:2"]), 0);
    assert_eq!(count(&["--image", "image2", "--image", "image3"]), 2);

    for (args, code) in [
        (vec!["--image", "image9"], "unknown_image"),
        (vec!["--sheet", "Missing"], "unknown_sheet"),
        (
            vec!["--sheet", "Report", "--sheet-id", "sheet:1"],
            "invalid_arguments",
        ),
    ] {
        let output = cli().arg("images").arg(&file).args(&args).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(code),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn images_pin_listing_and_saving_to_the_original_workbook() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    let directory = TestDirectory::new(PREFIX);
    let book = directory.path.join("workbook.cell");
    fs::copy(fixtures.join("pictures-native.cell"), &book).unwrap();
    let hash = sha256(&fs::read(&book).unwrap());
    let output_dir = directory.path.join("out");
    let destination = output_dir.join("image1.png");
    let list = || {
        let mut command = cli();
        command.arg("images").arg(&book).args(["--image", "image1"]);
        command
    };
    let save = |path: &Path| {
        let mut command = list();
        command.arg("--output-dir").arg(path);
        command
    };

    let original = list().output().unwrap();
    let pinned = list()
        .args(["--expected-file-hash", &hash.to_ascii_uppercase()])
        .output()
        .unwrap();
    assert_eq!(original.status.code(), Some(2));
    assert_eq!(pinned.status, original.status);
    assert!(pinned.stderr.is_empty());
    assert_eq!(pinned.stdout, original.stdout);
    let inventory: Value = serde_json::from_slice(&pinned.stdout).unwrap();
    assert_eq!(inventory["file_hash"], hash);

    let original_save = save(&output_dir).output().unwrap();
    let old_picture = fs::read(&destination).unwrap();
    assert_eq!(original_save.status.code(), Some(2));
    assert_eq!(inventory["images"][0]["sha256"], sha256(&old_picture));
    let pinned_save = save(&output_dir)
        .args(["--expected-file-hash", &hash])
        .output()
        .unwrap();
    assert_eq!(pinned_save.status, original_save.status);
    assert!(pinned_save.stderr.is_empty());
    assert_eq!(pinned_save.stdout, original_save.stdout);
    assert_eq!(fs::read(&destination).unwrap(), old_picture);

    fs::copy(fixtures.join("picture-formats-native.cell"), &book).unwrap();
    let (replacement, _) = json_output(&mut list());
    assert_ne!(replacement["file_hash"], inventory["file_hash"]);
    assert_eq!(replacement["images"][0]["id"], inventory["images"][0]["id"]);
    assert_ne!(
        replacement["images"][0]["sha256"],
        inventory["images"][0]["sha256"]
    );
    let pin = ["--expected-file-hash", &hash];
    assert_error(list().args(pin).output().unwrap(), "changed_input");
    assert_error(
        list()
            .args(pin)
            .args(["--sheet", "Missing"])
            .output()
            .unwrap(),
        "changed_input",
    );
    assert_error(
        save(&output_dir).args(pin).output().unwrap(),
        "changed_input",
    );
    assert_eq!(fs::read(&destination).unwrap(), old_picture);
    assert_eq!(fs::read_dir(&output_dir).unwrap().count(), 1);

    let missing = directory.path.join("missing");
    assert_error(save(&missing).args(pin).output().unwrap(), "changed_input");
    assert_error(
        save(&missing)
            .args(["--expected-file-hash", "bad-hash"])
            .output()
            .unwrap(),
        "invalid_arguments",
    );
    assert!(!missing.exists());
}

#[test]
fn images_saves_bytes_and_reports_pictures_without_stored_bytes() {
    let directory = TestDirectory::new(PREFIX);
    let file = directory.path.join("pictures.xlsx");
    fs::write(&file, workbook()).unwrap();
    let output_dir = directory.path.join("out");
    let (saved, status) = json_output(
        cli()
            .arg("images")
            .arg(&file)
            .args(["--image", "image1", "--image", "image3", "--output-dir"])
            .arg(&output_dir),
    );
    // The linked picture has no stored bytes, so the command reports a partial result.
    assert_eq!(status, 2);
    assert_eq!(fs::read(output_dir.join("image1.png")).unwrap(), png());
    assert_eq!(
        saved["images"][0]["saved_path"],
        output_dir.join("image1.png").to_str().unwrap()
    );
    assert!(
        saved["images"][1]["error"]
            .as_str()
            .unwrap()
            .contains("linked")
    );
    assert!(!output_dir.join("image3.bin").exists());
    assert_eq!(fs::read_dir(&output_dir).unwrap().count(), 1);
}

#[test]
fn oversized_image_receipt_preserves_existing_destination() {
    let directory = TestDirectory::new(PREFIX);
    let file = directory.path.join("pictures.xlsx");
    fs::write(&file, workbook()).unwrap();
    let output_dir = directory.path.join("out");
    fs::create_dir(&output_dir).unwrap();
    let destination = output_dir.join("image1.png");
    let command = || {
        let mut command = cli();
        command
            .arg("images")
            .arg(&file)
            .args(["--image", "image1", "--output-dir"])
            .arg(&output_dir);
        command
    };
    let receipt = command().output().unwrap().stdout;
    assert!(!receipt.is_empty());
    fs::write(&destination, b"existing picture").unwrap();

    let output = command()
        .arg("--max-output-bytes")
        .arg((receipt.len() - 1).to_string())
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("output_limit"));
    assert_eq!(fs::read(&destination).unwrap(), b"existing picture");
    assert_eq!(fs::read_dir(&output_dir).unwrap().count(), 1);
}

#[test]
fn saved_pictures_stay_within_the_expanded_byte_limit() {
    let directory = TestDirectory::new(PREFIX);
    let file = directory.path.join("pictures.xlsx");
    // Two pictures show one 64 KiB part; saving both needs twice its size.
    let mut picture = png();
    picture.resize(64 * 1024, 0);
    fs::write(&file, workbook_with(&picture)).unwrap();
    let limits = directory.path.join("limits.json");
    fs::write(&limits, r#"{"max_expanded_bytes": 100000}"#).unwrap();
    let output_dir = directory.path.join("out");
    let (saved, status) = json_output(
        cli()
            .arg("images")
            .arg(&file)
            .args(["--image", "image1", "--image", "image2", "--output-dir"])
            .arg(&output_dir)
            .arg("--limits")
            .arg(&limits),
    );
    assert_eq!(status, 2);
    assert_eq!(fs::read(output_dir.join("image1.png")).unwrap(), picture);
    assert!(
        saved["images"][1]["error"]
            .as_str()
            .unwrap()
            .contains("expanded limit")
    );
    assert_eq!(fs::read_dir(&output_dir).unwrap().count(), 1);
}

#[test]
fn rejected_image_destination_leaves_budget_for_the_next_save() {
    let directory = TestDirectory::new(PREFIX);
    let file = directory.path.join("pictures.xlsx");
    let mut picture = png();
    picture.resize(64 * 1024, 0);
    fs::write(&file, workbook_with(&picture)).unwrap();
    let limits = directory.path.join("limits.json");
    fs::write(&limits, r#"{"max_expanded_bytes": 100000}"#).unwrap();
    let output_dir = directory.path.join("out");
    fs::create_dir_all(output_dir.join("image1.png")).unwrap();

    let (saved, status) = json_output(
        cli()
            .arg("images")
            .arg(&file)
            .args(["--image", "image1", "--image", "image2", "--output-dir"])
            .arg(&output_dir)
            .arg("--limits")
            .arg(&limits),
    );

    assert_eq!(status, 2);
    assert!(
        saved["images"][0]["error"]
            .as_str()
            .unwrap()
            .contains("regular file")
    );
    assert_eq!(saved["images"][1]["error"], Value::Null);
    assert_eq!(fs::read(output_dir.join("image2.png")).unwrap(), picture);
}

#[cfg(windows)]
#[test]
fn image_save_preserves_workbook_at_a_case_variant_of_the_destination() {
    let directory = TestDirectory::new(PREFIX);
    let file = directory.path.join("IMAGE1.PNG");
    let original = workbook();
    fs::write(&file, &original).unwrap();
    if !directory.path.join("image1.png").exists() {
        return;
    }

    let (saved, _) = json_output(
        cli()
            .arg("images")
            .arg(&file)
            .args(["--image", "image1", "--output-dir"])
            .arg(&directory.path),
    );
    assert!(
        saved["images"][0]["error"]
            .as_str()
            .unwrap()
            .contains("input workbook")
    );
    assert_eq!(fs::read(&file).unwrap(), original);
}

#[test]
fn images_without_pictures_lists_none_and_creates_no_directory() {
    let directory = TestDirectory::new(PREFIX);
    let output_dir = directory.path.join("out");
    let (listed, status) = json_output(
        cli()
            .arg("images")
            .arg(support::fixture("agent-report"))
            .arg("--output-dir")
            .arg(&output_dir),
    );
    assert_eq!(status, 0);
    assert!(listed["images"].as_array().unwrap().is_empty());
    assert!(!output_dir.exists());
}

#[test]
fn images_exclude_hidden_worksheets_even_when_selected_by_id() {
    let directory = TestDirectory::new(PREFIX);
    let file = directory.path.join("pictures.xlsx");
    fs::write(&file, workbook_with_report_state(&png(), "veryHidden")).unwrap();
    let (included, _) = json_output(cli().arg("images").arg(&file).args(["--image", "image1"]));
    assert_eq!(included["images"][0]["id"], "image1");

    let output_dir = directory.path.join("out");
    let (excluded, _) = json_output(
        cli()
            .arg("images")
            .arg(&file)
            .args([
                "--sheet-id",
                "sheet:1",
                "--image",
                "image1",
                "--exclude-hidden",
                "--output-dir",
            ])
            .arg(&output_dir),
    );
    assert_eq!(excluded["images"], serde_json::json!([]));
    assert!(!output_dir.exists());
}

#[test]
fn visible_markdown_omits_hidden_pictures_and_keeps_unanchored_pictures() {
    let directory = TestDirectory::new(PREFIX);
    let file = directory.path.join("pictures.xlsx");
    fs::write(&file, workbook()).unwrap();
    let export = |args: &[&str]| {
        let output = cli().arg("export").arg(&file).args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stderr.is_empty());
        String::from_utf8(output.stdout).unwrap()
    };
    let all = export(&[]);
    let visible = export(&["--exclude-hidden"]);
    assert!(all.contains("[Image image2 at A10,"));
    assert!(!visible.contains("[Image image2"));
    assert!(visible.contains("[Image image1 at B3:D6,"));
    assert!(
        visible.contains("[Image image3, linked to https://example.invalid/remote.png: Remote]")
    );
}

#[test]
fn images_exclude_fully_hidden_anchors_from_listing_and_saving() {
    let directory = TestDirectory::new(PREFIX);
    let file = directory.path.join("pictures.xlsx");
    for (case, cells, visible) in [
        (
            "hidden-rows",
            r#"<sheetData><row r="3" hidden="1"/><row r="4" hidden="1"/><row r="5" hidden="1"/><row r="6" hidden="1"/></sheetData>"#,
            false,
        ),
        (
            "hidden-columns",
            r#"<cols><col min="2" max="4" hidden="1"/></cols><sheetData/>"#,
            false,
        ),
        (
            "default-hidden-rows",
            r#"<sheetFormatPr defaultRowHeight="15" zeroHeight="1"/><sheetData/>"#,
            false,
        ),
        (
            "partly-visible",
            r#"<cols><col min="2" max="3" hidden="1"/></cols><sheetData><row r="3" hidden="1"/></sheetData>"#,
            true,
        ),
    ] {
        fs::write(&file, workbook_with_report(&png(), "visible", cells)).unwrap();
        let run = || {
            let mut command = cli();
            command.arg("images").arg(&file).args(["--image", "image1"]);
            command
        };
        let (included, _) = json_output(&mut run());
        assert_eq!(included["images"][0]["id"], "image1", "{case}");

        let (listed, _) = json_output(run().arg("--exclude-hidden"));
        let output_dir = directory.path.join(case);
        let (saved, _) = json_output(
            run()
                .args(["--exclude-hidden", "--output-dir"])
                .arg(&output_dir),
        );
        for (operation, receipt) in [("list", listed), ("save", saved)] {
            let ids: Vec<_> = receipt["images"]
                .as_array()
                .unwrap()
                .iter()
                .map(|image| image["id"].as_str().unwrap())
                .collect();
            let expected: &[_] = if visible { &["image1"] } else { &[] };
            assert_eq!(ids, expected, "{case}: {operation}");
        }
        if visible {
            assert_eq!(fs::read(output_dir.join("image1.png")).unwrap(), png());
        } else {
            assert!(!output_dir.exists(), "{case}");
        }
    }
}

#[test]
fn images_saves_from_a_password_protected_workbook_with_its_original_hash() {
    let directory = TestDirectory::new(PREFIX);
    let secret = "S3cret";
    let encrypted = directory.path.join("locked.xlsx");
    let clear = workbook();
    let original = msoffice_crypto::encrypt_ooxml(&clear, secret).unwrap();
    let original_hash = sha256(&original);
    fs::write(&encrypted, original).unwrap();
    let password_file = directory.path.join("password.txt");
    fs::write(&password_file, secret).unwrap();
    let output_dir = directory.path.join("out");
    let save = || {
        let mut command = cli();
        command
            .arg("--password-file")
            .arg(&password_file)
            .arg("images")
            .arg(&encrypted)
            .args(["--image", "image1", "--output-dir"])
            .arg(&output_dir);
        command
    };
    let (saved, _) = json_output(save().args(["--expected-file-hash", &original_hash]));
    assert_eq!(saved["file_hash"], original_hash);
    assert_eq!(saved["images"][0]["sha256"], sha256(&png()));
    let picture = output_dir.join("image1.png");
    assert_eq!(fs::read(&picture).unwrap(), png());
    assert_error(
        save()
            .args(["--expected-file-hash", &sha256(&clear)])
            .output()
            .unwrap(),
        "changed_input",
    );
    assert_eq!(fs::read(picture).unwrap(), png());
}

#[test]
fn export_marks_each_picture_with_its_id() {
    let directory = TestDirectory::new(PREFIX);
    let file = directory.path.join("pictures.xlsx");
    fs::write(&file, workbook()).unwrap();
    let plain = cli().arg("export").arg(&file).output().unwrap();
    let text = String::from_utf8(plain.stdout).unwrap();
    assert!(
        text.contains(r"[Image image1 at B3:D6, PNG, 3x2 px: Logo: Company \[logo]]"),
        "{text}"
    );
    assert!(
        text.contains("[Image image2 at A10, PNG, 3x2 px, hidden: Secret]"),
        "{text}"
    );
    assert!(
        text.contains("linked to https://example.invalid/remote.png: Remote]"),
        "{text}"
    );
}

#[test]
fn inspect_and_read_return_image_items() {
    let directory = TestDirectory::new(PREFIX);
    let file = directory.path.join("pictures.xlsx");
    fs::write(&file, workbook()).unwrap();
    let ids = |response: &Value| -> Vec<Value> {
        response["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["kind"] == "image")
            .map(|item| item["data"]["id"].clone())
            .collect()
    };
    let (read, _) = json_output(
        cli()
            .arg("read")
            .arg(&file)
            .args(["--sheet", "Report", "--range", "A1:E8"]),
    );
    // The picture anchored in the range and the unanchored linked picture
    // (unanchored items belong to every range), but not the picture at A10.
    assert_eq!(ids(&read), ["image1", "image3"], "{read}");
    let (inspect, _) = json_output(cli().arg("inspect").arg(&file).arg("--exclude-hidden"));
    assert_eq!(ids(&inspect), ["image1", "image3"], "{inspect}");
}

#[test]
fn hancell_saved_pictures_follow_anchors_for_listing_and_saving() {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    let directory = TestDirectory::new(PREFIX);
    for file in [
        "pictures-native.cell",
        "pictures-modern.cell",
        "pictures-excel.xls",
    ] {
        let source = fixtures.join(file);
        let (all, _) = json_output(cli().arg("images").arg(&source));
        assert_eq!(all["images"].as_array().unwrap().len(), 7, "{file}");
        let output_dir = directory.path.join(file);
        let (visible, _) = json_output(
            cli()
                .arg("images")
                .arg(&source)
                .args(["--exclude-hidden", "--output-dir"])
                .arg(&output_dir),
        );
        let images = visible["images"].as_array().unwrap();
        let names_and_anchors = images
            .iter()
            .map(|image| {
                (
                    image["name"].as_str().unwrap(),
                    image["anchor"].as_str().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            names_and_anchors,
            [
                ("Row placement 2", "B12:B14"),
                ("Column placement 2", "L6:N6"),
                ("Row placement 3", "B23"),
                ("Column placement 3", "U6"),
                ("Visible badge", "B22"),
            ],
            "{file}"
        );
        let (inspected, _) = json_output(cli().arg("inspect").arg(&source).args([
            "--exclude-hidden",
            "--preview-cells",
            "0",
        ]));
        let inspect_anchors = inspected["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["kind"] == "image")
            .map(|item| {
                (
                    item["data"]["name"].as_str().unwrap(),
                    item["source"]["range"].as_str().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(inspect_anchors, names_and_anchors, "{file}");
        for image in images {
            let path = image["saved_path"].as_str().unwrap();
            assert_eq!(
                image["sha256"],
                "475c55d1232acf8bfafa952061cb4f2f934efaa173f4bb1320c9f6fc321687bd"
            );
            assert_eq!(sha256(&fs::read(path).unwrap()), image["sha256"]);
        }
        assert_eq!(fs::read_dir(&output_dir).unwrap().count(), images.len());
    }
}

#[test]
fn hancell_picture_formats_report_dimensions_of_the_saved_media() {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    let directory = TestDirectory::new(PREFIX);
    for (file, ooxml) in [
        ("picture-formats-native.cell", false),
        ("picture-formats-ooxml.cell", true),
        ("picture-formats-biff8.xls", false),
    ] {
        let output_dir = directory.path.join(file);
        let (result, _) = json_output(
            cli()
                .arg("images")
                .arg(fixtures.join(file))
                .arg("--output-dir")
                .arg(&output_dir),
        );
        let images = result["images"].as_array().unwrap();
        assert_eq!(images.len(), 5);
        for (image, (name, format, width, height, anchor)) in images.iter().zip([
            ("PNG", "png", 17, 13, "B3:B5"),
            ("JPG", "jpeg", 19, 16, "B6:B8"),
            ("BMP", "png", 21, 19, "B9:B11"),
            ("GIF", if ooxml { "gif" } else { "png" }, 23, 22, "B12:B14"),
            ("TIF", if ooxml { "tiff" } else { "png" }, 25, 25, "B15:B17"),
        ]) {
            assert_eq!(image["name"], name, "{file}");
            assert_eq!(image["format"], format, "{file} {name}");
            assert_eq!(image["width_px"], width, "{file} {name}");
            assert_eq!(image["height_px"], height, "{file} {name}");
            assert_eq!(image["anchor"], anchor, "{file} {name}");
            let bytes = fs::read(image["saved_path"].as_str().unwrap()).unwrap();
            assert_eq!(sha256(&bytes), image["sha256"], "{file} {name}");
        }
        assert_eq!(fs::read_dir(output_dir).unwrap().count(), images.len());
    }
}
