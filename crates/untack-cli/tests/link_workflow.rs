mod support;

use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Write},
    path::Path,
    process::{Command, Output},
};
use support::{TestDirectory, fixture};
use zip::{ZipWriter, write::SimpleFileOptions};

fn links(input: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("links")
        .arg(input)
        .args(args)
        .output()
        .unwrap()
}

fn response(output: &Output) -> Value {
    assert!(
        matches!(output.status.code(), Some(0 | 2)) && output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn assert_error(output: Output, code: &str) {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["error"]["code"], code, "{error}");
}

#[test]
fn lists_and_searches_authored_cell8_and_ooxml_hyperlink_records() {
    let hancell = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    for (name, sheet_id, hash, display, tooltip, relationship) in [
        (
            "ledger-native.cell",
            "sheet2",
            "14a19d17da924abe2e47be16cdff3305e51b61045cd0367f1ed62e5f6b893951",
            Some("Example link"),
            None,
            None,
        ),
        (
            "ledger-ooxml.cell",
            "sheet:2",
            "9ce219274647702c97adbdf0d2de85736f6e3671d0e56da8cdbb2ba530894615",
            None,
            Some("Example"),
            Some("rId1"),
        ),
    ] {
        let input = hancell.join(name);
        let saved = response(&links(&input, &[]));
        assert_eq!(saved["schema_version"], "untack.query.v1");
        assert_eq!(saved["operation"], "links");
        assert_eq!(saved["total_items"], 1);
        let expected = json!({
            "kind": "hyperlink",
            "source": {"file_hash": hash, "sheet_id": sheet_id, "range": "B14"},
            "data": {
                "range": "B14", "target": "https://example.invalid/untack", "location": null,
                "display": display, "tooltip": tooltip, "relationship_id": relationship,
            },
        });
        assert_eq!(saved["items"], json!([expected]));
        for query in ["example.invalid/untack", display.or(tooltip).unwrap()] {
            let matched = response(&links(&input, &["--query", query, "--sheet-id", sheet_id]));
            assert_eq!(matched["items"], saved["items"]);
        }
        let absent = response(&links(&input, &["--query", "EXAMPLE.INVALID/UNTACK"]));
        assert_eq!(absent["response_status"], "complete");
        assert_eq!(absent["total_items"], 0);
        assert_eq!(absent["items"], json!([]));
    }

    let draft = response(&links(
        &hancell.join("visibility-links-native.cell"),
        &["--query", "Draft link"],
    ));
    assert_eq!(draft["items"][0]["source"]["range"], "B9");
    assert_eq!(draft["items"][0]["data"]["target"], "");

    let internal = response(&links(
        &fixture("agent-report"),
        &[
            "--query",
            "'보관'!B2",
            "--sheet",
            "사업비",
            "--exclude-hidden",
        ],
    ));
    assert_eq!(internal["total_items"], 1);
    let item = &internal["items"][0];
    assert_eq!(
        item["source"],
        json!({
            "file_hash": "ef94c2c0399b8108d3387a9e75724a12ce4f28344b4627e7870490a363914918",
            "sheet_id": "sheet:1", "range": "A13",
        })
    );
    assert_eq!(item["data"]["target"], Value::Null);
    assert_eq!(item["data"]["location"], "'보관'!B2");
}

#[test]
fn hyperlink_pages_bind_query_and_source_and_respect_exact_byte_budgets() {
    let input = fixture("agent-report");
    let all = response(&links(&input, &[]));
    let hash = all["file_hash"].as_str().unwrap();
    let first = response(&links(
        &input,
        &["--page-size", "1", "--expected-file-hash", hash],
    ));
    let token = first["continuation"].as_str().unwrap();
    assert_eq!(first["response_status"], "truncated");
    assert_eq!(first["start_index"], 0);
    assert_eq!(first["items"], json!([all["items"][0]]));
    let resume = [
        "--page-size",
        "1",
        "--expected-file-hash",
        hash,
        "--continuation",
        token,
    ];
    let last = response(&links(&input, &resume));
    assert_eq!(last["start_index"], 1);
    assert_eq!(last["total_items"], 2);
    assert_eq!(last["items"], json!([all["items"][1]]));
    assert_eq!(last["response_status"], "complete");
    assert_eq!(last["continuation"], Value::Null);
    assert_error(
        links(&input, &[&resume[..], &["--query", "보관"]].concat()),
        "changed_request",
    );
    assert_error(
        links(&input, &["--expected-file-hash", &"0".repeat(64)]),
        "changed_input",
    );

    let args = ["--query", "'보관'!B2"];
    let plain = links(&input, &args);
    assert_eq!(response(&plain)["total_items"], 1);
    let exact = plain.stdout.len();
    let fitted = links(
        &input,
        &[&args[..], &["--max-output-bytes", &exact.to_string()]].concat(),
    );
    assert_eq!(fitted.status, plain.status);
    assert!(fitted.stderr.is_empty());
    assert_eq!(fitted.stdout, plain.stdout);
    assert_error(
        links(
            &input,
            &[&args[..], &["--max-output-bytes", &(exact - 1).to_string()]].concat(),
        ),
        "output_limit",
    );
}

fn visibility_workbook() -> Vec<u8> {
    const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, contents) in [
        ("[Content_Types].xml", r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
            <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
            <Default Extension="xml" ContentType="application/xml"/>
            <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
        </Types>"#.into()),
        ("_rels/.rels", format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="book" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#)),
        ("xl/workbook.xml", format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets>
            <sheet name="Report" sheetId="7" r:id="report"/>
            <sheet name="Archive" sheetId="2" state="veryHidden" r:id="archive"/>
        </sheets></workbook>"#)),
        ("xl/_rels/workbook.xml.rels", format!(r#"<Relationships xmlns="{PKG}">
            <Relationship Id="report" Type="{REL}/worksheet" Target="worksheets/report.xml"/>
            <Relationship Id="archive" Type="{REL}/worksheet" Target="worksheets/archive.xml"/>
        </Relationships>"#)),
        ("xl/worksheets/report.xml", format!(r#"<worksheet xmlns="{MAIN}">
            <sheetFormatPr defaultRowHeight="15" zeroHeight="1"/>
            <cols><col min="2" max="2" hidden="1"/></cols>
            <sheetData>
                <row r="1" hidden="0"><c r="C1" t="str"><f>HYPERLINK("https://example.invalid/formula-only","formula-only")</f><v>formula-only</v></c></row>
                <row r="3" hidden="0"/><row r="4" hidden="0"/>
            </sheetData>
            <hyperlinks>
                <hyperlink ref="D4" location="Archive!D4" tooltip="😀한 abc 끝-marker"/>
                <hyperlink ref="A1" location="Archive!A1"/>
                <hyperlink ref="A2" location="Archive!A2"/>
                <hyperlink ref="B1" location="Archive!B1"/>
                <hyperlink ref="B3:C3" location="Archive!C3"/>
            </hyperlinks>
        </worksheet>"#)),
        ("xl/worksheets/archive.xml", format!(r#"<worksheet xmlns="{MAIN}"><sheetData/>
            <hyperlinks><hyperlink ref="A1" location="Report!A1"/></hyperlinks>
        </worksheet>"#)),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(contents.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn hyperlinks_preserve_saved_order_and_filter_only_fully_hidden_ranges() {
    let directory = TestDirectory::new("untack-links");
    let input = directory.path.join("visibility.xlsx");
    fs::write(&input, visibility_workbook()).unwrap();
    let sources = |args: &[&str]| {
        response(&links(&input, args))["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["source"]["sheet_id"].clone(),
                    item["source"]["range"].clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        sources(&[]),
        [
            (json!("sheet:7"), json!("D4")),
            (json!("sheet:7"), json!("A1")),
            (json!("sheet:7"), json!("A2")),
            (json!("sheet:7"), json!("B1")),
            (json!("sheet:7"), json!("B3:C3")),
            (json!("sheet:2"), json!("A1")),
        ]
    );
    assert_eq!(
        sources(&["--exclude-hidden"]),
        [
            (json!("sheet:7"), json!("D4")),
            (json!("sheet:7"), json!("A1")),
            (json!("sheet:7"), json!("B3:C3")),
        ]
    );
    assert_error(
        links(&input, &["--sheet", "Archive", "--exclude-hidden"]),
        "hidden_sheet_excluded",
    );
    assert!(sources(&["--query", "formula-only"]).is_empty());
}

#[test]
fn hyperlinks_filter_before_unicode_windows_and_bound_query_bytes() {
    let directory = TestDirectory::new("untack-link-windows");
    let input = directory.path.join("windows.xlsx");
    fs::write(&input, visibility_workbook()).unwrap();
    let args = ["--query", "끝-marker", "--text-limit", "2"];
    let first = response(&links(&input, &args));
    assert_eq!(first["response_status"], "truncated");
    assert_eq!(first["total_items"], 1);
    let item = &first["items"][0];
    assert_eq!(item["source"]["range"], "D4");
    assert_eq!(item["data"]["range"], "D4");
    assert_eq!(item["data"]["tooltip"], "😀한");
    assert!(
        item["text_windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|window| {
                window["path"] == "/tooltip"
                    && window["returned_chars"] == 2
                    && window["next_offset"] == 2
            })
    );
    let recover = [&args[..], &["--text-offset", "2"]].concat();
    assert_error(links(&input, &recover), "missing_expected_hash");
    let hash = first["file_hash"].as_str().unwrap();
    let next = response(&links(
        &input,
        &[&recover[..], &["--expected-file-hash", hash]].concat(),
    ));
    assert_eq!(next["items"][0]["source"], item["source"]);
    assert_eq!(next["items"][0]["data"]["tooltip"], " a");

    assert_error(links(&input, &["--query", ""]), "empty_query");
    let limits = directory.path.join("limits.json");
    fs::write(&limits, r#"{"max_string_bytes":1024}"#).unwrap();
    assert_error(
        links(
            &input,
            &[
                "--query",
                &"한".repeat(400),
                "--limits",
                limits.to_str().unwrap(),
            ],
        ),
        "invalid_limit",
    );
}
