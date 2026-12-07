mod support;

use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output},
};
use support::TestDirectory;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const UNRELATED_CELL: &str = "UNRELATED_WORKSHEET_CELL_7879";

fn workbook(cell_text: &str) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let mut part = |path: &str, contents: &str| {
        zip.start_file(path, SimpleFileOptions::default()).unwrap();
        zip.write_all(contents.as_bytes()).unwrap();
    };
    part(
        "[Content_Types].xml",
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
</Types>"#,
    );
    part(
        "_rels/.rels",
        &format!(
            r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="book" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
        ),
    );
    part(
        "xl/workbook.xml",
        &format!(
            r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Report" sheetId="8" r:id="report"/><sheet name="Archive" sheetId="2" state="hidden" r:id="archive"/></sheets></workbook>"#
        ),
    );
    part(
        "xl/_rels/workbook.xml.rels",
        &format!(
            r#"<Relationships xmlns="{PACKAGE_REL}">
<Relationship Id="report" Type="{REL}/worksheet" Target="worksheets/report.xml"/>
<Relationship Id="archive" Type="{REL}/worksheet" Target="worksheets/archive.xml"/>
</Relationships>"#
        ),
    );

    let mut chart_sheet = |name: &str, worksheet: &str, frames: &[(u32, &str, &str)]| {
        part(&format!("xl/worksheets/{name}.xml"), worksheet);
        part(
            &format!("xl/worksheets/_rels/{name}.xml.rels"),
            &format!(
                r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="drawing" Type="{REL}/drawing" Target="../drawings/{name}.xml"/></Relationships>"#
            ),
        );
        let mut drawing =
            format!(r#"<x:wsDr xmlns:x="{XDR}" xmlns:a="{A}" xmlns:c="{C}" xmlns:r="{REL}">"#);
        let mut relationships = format!(r#"<Relationships xmlns="{PACKAGE_REL}">"#);
        for (id, anchor_kind, markers) in frames {
            drawing.push_str(&format!(
                r#"<x:{anchor_kind}>{markers}<x:graphicFrame><a:graphic><a:graphicData uri="{C}"><c:chart r:id="chart{id}"/></a:graphicData></a:graphic></x:graphicFrame><x:clientData/></x:{anchor_kind}>"#
            ));
            relationships.push_str(&format!(
                r#"<Relationship Id="chart{id}" Type="{REL}/chart" Target="../charts/chart{id}.xml"/>"#
            ));
        }
        drawing.push_str("</x:wsDr>");
        relationships.push_str("</Relationships>");
        part(&format!("xl/drawings/{name}.xml"), &drawing);
        part(
            &format!("xl/drawings/_rels/{name}.xml.rels"),
            &relationships,
        );
    };

    chart_sheet(
        "report",
        &format!(
            r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}">
<cols><col min="1" max="2" hidden="1"/></cols>
<sheetData><row r="1"><c r="B1" t="inlineStr"><is><t>{cell_text}</t></is></c></row></sheetData>
<drawing r:id="drawing"/></worksheet>"#
        ),
        &[
            (
                1,
                "twoCellAnchor",
                "<x:from><x:col>1</x:col><x:row>2</x:row></x:from><x:to><x:col>3</x:col><x:row>4</x:row></x:to>",
            ),
            (
                2,
                "oneCellAnchor",
                r#"<x:from><x:col>0</x:col><x:row>7</x:row></x:from><x:ext cx="1" cy="1"/>"#,
            ),
            (
                3,
                "absoluteAnchor",
                r#"<x:pos x="1" y="1"/><x:ext cx="1" cy="1"/>"#,
            ),
        ],
    );
    chart_sheet(
        "archive",
        &format!(
            r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}"><sheetData/><drawing r:id="drawing"/></worksheet>"#
        ),
        &[(
            4,
            "oneCellAnchor",
            r#"<x:from><x:col>7</x:col><x:row>0</x:row></x:from><x:ext cx="1" cy="1"/>"#,
        )],
    );
    for (id, title, points) in [
        (
            1,
            "한😀매출",
            r#"<pt idx="0"><v>12.50</v></pt><pt idx="2"><v>-0.00</v></pt><pt idx="3"><v>7</v></pt><pt idx="7"><v>19.0</v></pt>"#,
        ),
        (2, "Column A", r#"<pt idx="0"><v>2</v></pt>"#),
        (3, "Absolute", r#"<pt idx="0"><v>3</v></pt>"#),
        (4, "Archive", r#"<pt idx="0"><v>4</v></pt>"#),
    ] {
        part(
            &format!("xl/charts/chart{id}.xml"),
            &format!(
                r#"<chartSpace xmlns="{C}"><chart><title><tx><v>{title}</v></tx></title><plotArea><lineChart><ser>
<tx><v>Revenue</v></tx>
<cat><strLit><pt idx="0"><v>Jan</v></pt><pt idx="2"><v>Mar</v></pt></strLit></cat>
<val><numRef><f>Report!B1:B8</f><numCache>{points}</numCache></numRef></val>
</ser></lineChart></plotArea></chart></chartSpace>"#
            ),
        );
    }
    zip.finish().unwrap().into_inner()
}

fn cli(operation: &str, path: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_untack"));
    command.arg(operation).arg(path);
    command
}

fn json_output(output: &Output, expected_exit: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(expected_exit),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    assert_eq!(output.stdout.last(), Some(&b'\n'));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn assert_error(command: &mut Command, code: &str) -> Value {
    let output = command.output().unwrap();
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "{error}");
    assert!(output.stdout.is_empty());
    assert_eq!(error["error"]["code"], code, "{error}");
    error
}

fn write_workbook(directory: &TestDirectory) -> (PathBuf, String) {
    let path = directory.path.join("saved-charts.xlsx");
    let bytes = workbook(UNRELATED_CELL);
    let hash = untack_core::images::sha256_hex(&bytes);
    fs::write(&path, bytes).unwrap();
    (path, hash)
}

#[test]
fn chart_mode_binds_inspection_when_only_a_drawing_choice_uses_it() {
    let directory = TestDirectory::new("untack-chart-dependent-drawing");
    let path = directory.path.join("drawing-choice.xlsx");
    let mut template = ZipArchive::new(Cursor::new(include_bytes!(
        "../../../fixtures/synthetic/cell-semantics.cell"
    )))
    .unwrap();
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..template.len() {
        let mut part = template.by_index(index).unwrap();
        let name = part.name().unwrap().into_owned();
        let mut xml = String::new();
        part.read_to_string(&mut xml).unwrap();
        if name == "xl/worksheets/sheet1.xml" {
            xml = xml.replace("</worksheet>", r#"<drawing r:id="draw"/></worksheet>"#);
        }
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(xml.as_bytes()).unwrap();
    }
    for (name, xml) in [
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            format!(
                r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="draw" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/drawings/drawing1.xml",
            format!(
                r#"<x:wsDr xmlns:x="{XDR}" xmlns:a="{A}" xmlns:c="{C}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:AlternateContent><mc:Choice Requires="c a"><x:oneCellAnchor><x:from><x:col>1</x:col><x:row>2</x:row></x:from><x:sp><x:txBody><a:p><a:r><a:t>Requires chart support</a:t></a:r></a:p></x:txBody></x:sp></x:oneCellAnchor></mc:Choice></mc:AlternateContent></x:wsDr>"#
            ),
        ),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(xml.as_bytes()).unwrap();
    }
    fs::write(&path, zip.finish().unwrap().into_inner()).unwrap();

    let charts = json_output(&cli("charts", &path).output().unwrap(), 2);
    assert_eq!(charts["total_items"], 0);
    assert_eq!(charts["coverage"]["details_operation"], "inspect --charts");
    let details = json_output(
        &cli("inspect", &path)
            .args(["--charts", "--preview-cells", "0", "--page-size", "1000"])
            .output()
            .unwrap(),
        2,
    );
    assert_eq!(details["coverage"], charts["coverage"]);
    let items = details["items"].as_array().unwrap();
    assert!(items.iter().any(|item| item["kind"] == "drawing_text"));
    assert!(
        !items
            .iter()
            .any(|item| item["data"]["feature"] == "chart_content")
    );
    let ordinary = json_output(
        &cli("inspect", &path)
            .args(["--preview-cells", "0", "--page-size", "1"])
            .output()
            .unwrap(),
        2,
    );
    assert_ne!(ordinary["total_items"], details["total_items"]);
    assert_error(
        cli("inspect", &path).args([
            "--charts",
            "--preview-cells",
            "0",
            "--page-size",
            "1",
            "--continuation",
            ordinary["continuation"].as_str().unwrap(),
        ]),
        "changed_request",
    );
}

#[test]
fn charts_directs_coverage_to_bounded_inspection_with_separate_cursors() {
    let directory = TestDirectory::new("untack-chart-coverage");
    let (path, _) = write_workbook(&directory);
    let charts = json_output(&cli("charts", &path).output().unwrap(), 2);
    let locator = charts["coverage"]["details_operation"].as_str().unwrap();
    assert_eq!(locator, "inspect --charts");
    let mut command = locator.split_ascii_whitespace();
    let details = json_output(
        &cli(command.next().unwrap(), &path)
            .args(command)
            .args(["--preview-cells", "0", "--page-size", "1000"])
            .output()
            .unwrap(),
        2,
    );
    assert_eq!(details["coverage"], charts["coverage"]);
    assert!(details["continuation"].is_null());
    assert!(
        details["items"].as_array().unwrap().iter().any(|item| {
            item["kind"] == "coverage" && item["data"]["feature"] == "chart_content"
        })
    );

    let ordinary = json_output(
        &cli("inspect", &path)
            .args(["--preview-cells", "0", "--page-size", "1"])
            .output()
            .unwrap(),
        2,
    );
    assert_eq!(ordinary["coverage"]["details_operation"], "inspect");
    let token = ordinary["continuation"].as_str().unwrap();
    assert_error(
        cli("inspect", &path)
            .args([
                "--preview-cells",
                "0",
                "--page-size",
                "1",
                "--continuation",
                token,
            ])
            .arg("--charts"),
        "changed_request",
    );
}

#[test]
fn charts_cites_saved_values_and_anchor_in_workbook_order() {
    let directory = TestDirectory::new("untack-charts");
    let (path, hash) = write_workbook(&directory);
    let output = cli("charts", &path).output().unwrap();
    let response = json_output(&output, 2);
    assert_eq!(response["schema_version"], "untack.query.v1");
    assert_eq!(response["operation"], "charts");
    assert_eq!(response["extraction_status"], "partial");
    assert_eq!(response["response_status"], "complete");
    assert_eq!(response["file_hash"], hash);
    assert_eq!(response["include_hidden"], true);
    assert_eq!(response["total_items"], 4);
    assert!(response["continuation"].is_null());
    assert!(!String::from_utf8_lossy(&output.stdout).contains(UNRELATED_CELL));

    let items = response["items"].as_array().unwrap();
    assert!(items.iter().all(|item| item["kind"] == "chart"));
    assert_eq!(
        items[0]["source"],
        json!({
            "file_hash": hash, "sheet_id": "sheet:8", "range": "B3:D5"
        })
    );
    assert_eq!(
        items[0]["data"],
        json!({
            "title": "한😀매출", "source_part": "xl/charts/chart1.xml",
            "source_offset": null, "anchor": "B3:D5",
            "series": [{
                "kind": "line", "name": "Revenue", "categories": [
                    {"index": 0, "value": "Jan"},
                    {"index": 2, "value": "Mar"}
                ],
                "values": [
                    {"index": 0, "value": "12.50"},
                    {"index": 2, "value": "-0.00"},
                    {"index": 3, "value": "7"},
                    {"index": 7, "value": "19.0"}
                ]
            }]
        })
    );
    assert_eq!(items[1]["source"]["range"], "A8");
    assert_eq!(
        items[2]["source"],
        json!({"file_hash": hash, "sheet_id": "sheet:8"})
    );
    assert_eq!(items[2]["data"].get("anchor"), Some(&Value::Null));
    assert_eq!(items[3]["source"]["sheet_id"], "sheet:2");

    for args in [["--sheet", "Archive"], ["--sheet-id", "sheet:2"]] {
        let scoped = json_output(&cli("charts", &path).args(args).output().unwrap(), 2);
        assert_eq!(scoped["items"], json!([items[3]]));
    }
    let visible = json_output(
        &cli("charts", &path)
            .arg("--exclude-hidden")
            .output()
            .unwrap(),
        2,
    );
    assert_eq!(visible["include_hidden"], false);
    assert_eq!(visible["items"], json!([items[0], items[2]]));
    assert_error(
        cli("charts", &path).args(["--sheet", "Archive", "--exclude-hidden"]),
        "hidden_sheet_excluded",
    );
    assert_error(
        cli("charts", &path).args(["--sheet-id", "Report"]),
        "unknown_sheet",
    );
    let extract_error = assert_error(
        cli("extract", &path).args(["--charts", "--max-output-bytes", "32"]),
        "output_limit",
    );
    assert!(
        extract_error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Use charts to recover")
    );
    let empty = json_output(
        &cli("charts", &support::fixture("settlement"))
            .output()
            .unwrap(),
        0,
    );
    assert_eq!(empty["items"], json!([]));
    assert_eq!(empty["response_status"], "complete");
}

#[test]
fn charts_pages_and_recovers_windows_against_the_same_bytes() {
    let directory = TestDirectory::new("untack-chart-pages");
    let (path, hash) = write_workbook(&directory);
    let args = [
        "--sheet-id",
        "sheet:8",
        "--page-size",
        "1",
        "--text-limit",
        "2",
        "--array-limit",
        "2",
    ];
    let output = cli("charts", &path).args(args).output().unwrap();
    let first = json_output(&output, 2);
    assert_eq!(first["response_status"], "truncated");
    assert_eq!(first["total_items"], 3);
    let budget = output.stdout.len().to_string();
    let bounded = cli("charts", &path)
        .args(args)
        .args(["--max-output-bytes", &budget])
        .output()
        .unwrap();
    assert_eq!(bounded.stdout.len(), output.stdout.len());
    assert_eq!(json_output(&bounded, 2)["items"], first["items"]);
    assert_error(
        cli("charts", &path)
            .args(args)
            .args(["--max-output-bytes", &(output.stdout.len() - 1).to_string()]),
        "output_limit",
    );

    let item = &first["items"][0];
    assert_eq!(item["source"]["range"], "B3:D5");
    assert_eq!(item["data"]["anchor"], "B3:D5");
    assert_eq!(item["data"]["source_part"], "xl/charts/chart1.xml");
    assert_eq!(item["data"]["title"], "한😀");
    assert_eq!(item["data"].pointer("/series/0/values/1/index").unwrap(), 2);
    let title_window = item["text_windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|window| window["original_path"] == "/title")
        .unwrap();
    assert_eq!(title_window["next_offset"], 2);
    assert_eq!(
        item["array_windows"][0]["original_path"],
        "/series/0/values"
    );
    assert_eq!(item["array_windows"][0]["next_offset"], 2);

    let token = first["continuation"].as_str().unwrap();
    let next = json_output(
        &cli("charts", &path)
            .args(args)
            .args(["--continuation", token])
            .output()
            .unwrap(),
        2,
    );
    assert_eq!(next["start_index"], 1);
    assert_eq!(next["items"][0]["data"]["anchor"], "A8");
    assert_error(
        cli("charts", &path)
            .args(["--sheet", "sheet:8"])
            .args(&args[2..])
            .args(["--continuation", token]),
        "changed_request",
    );
    assert_error(
        cli("charts", &path)
            .args(["--sheet-id", "sheet:2"])
            .args(&args[2..])
            .args(["--continuation", token]),
        "changed_request",
    );
    assert_error(
        cli("charts", &path)
            .args(args)
            .args(["--continuation", token, "--text-offset", "2"]),
        "changed_request",
    );
    assert_error(
        cli("charts", &path).args(args).args([
            "--continuation",
            token,
            "--window-offset",
            "/title=0",
        ]),
        "changed_request",
    );
    assert_error(
        cli("find", &path)
            .args(args)
            .args(["--query", UNRELATED_CELL, "--continuation", token]),
        "changed_request",
    );

    let recovery = [
        "--text-offset",
        "2",
        "--window-offset",
        "/series/0/values=2",
        "--window-offset",
        "/series/0/values/3/value=1",
        "--window-offset",
        "/series/0/values/1/value=0",
        "--window-offset",
        "/series/0/values/2/value=1",
        "--window-offset",
        "/anchor=2",
    ];
    assert_error(
        cli("charts", &path).args(args).args(recovery),
        "missing_expected_hash",
    );
    let recovered = json_output(
        &cli("charts", &path)
            .args(args)
            .args(recovery)
            .args(["--expected-file-hash", &hash])
            .output()
            .unwrap(),
        2,
    );
    let item = &recovered["items"][0];
    assert_eq!(item["data"]["title"], "매출");
    assert_eq!(item["data"]["anchor"], "B3:D5");
    assert_eq!(
        item["data"].pointer("/series/0/values").unwrap(),
        &json!([{"index": 3, "value": "7"}, {"index": 7, "value": "9."}])
    );
    assert!(
        item["text_windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|window| {
                window["path"] == "/series/0/values/1/value"
                    && window["original_path"] == "/series/0/values/3/value"
                    && window["offset"] == 1
            })
    );
    assert!(item["array_windows"][0]["next_offset"].is_null());

    fs::write(&path, workbook("File bytes were changed")).unwrap();
    assert_error(
        cli("charts", &path)
            .args(args)
            .args(["--continuation", token]),
        "changed_input",
    );
    assert_error(
        cli("charts", &path)
            .args(args)
            .args(recovery)
            .args(["--expected-file-hash", &hash]),
        "changed_input",
    );
}

#[test]
fn password_protected_charts_cite_the_original_encrypted_file() {
    let directory = TestDirectory::new("untack-encrypted-charts");
    let password_file = directory.path.join("password.txt");
    let path = directory.path.join("encrypted.xlsx");
    let password = "test workbook secret";
    let encrypted = msoffice_crypto::encrypt_ooxml(&workbook(UNRELATED_CELL), password).unwrap();
    let hash = untack_core::images::sha256_hex(&encrypted);
    fs::write(password_file.as_path(), password).unwrap();
    fs::write(&path, encrypted).unwrap();

    let response = json_output(
        &cli("charts", &path)
            .args(["--sheet-id", "sheet:2", "--password-file"])
            .arg(&password_file)
            .output()
            .unwrap(),
        2,
    );
    assert_eq!(response["file_hash"], hash);
    assert_eq!(
        response["items"][0]["source"],
        json!({
            "file_hash": hash, "sheet_id": "sheet:2", "range": "H1"
        })
    );
    assert_eq!(response["items"][0]["data"]["title"], "Archive");
}
