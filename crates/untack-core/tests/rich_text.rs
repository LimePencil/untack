use std::{
    io::{Cursor, Write},
    path::PathBuf,
};
use untack_core::{
    address::CellAddress,
    content,
    extract::{extract_bytes, extract_path},
    limits::Limits,
    model::*,
};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn workbook(sheet_data: &str, shared: Option<&str>, comments: Option<&str>) -> Vec<u8> {
    let mut parts = vec![
        ("[Content_Types].xml", format!(r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>{}{}</Types>"#,
            shared.map(|_| r#"<Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>"#).unwrap_or(""),
            comments.map(|_| r#"<Override PartName="/xl/comments1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml"/>"#).unwrap_or(""))),
        ("_rels/.rels", format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="book" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#)),
        ("xl/workbook.xml", format!(r#"<workbook xmlns="{NS}" xmlns:r="{REL}"><sheets><sheet name="rich" sheetId="1" r:id="sheet"/></sheets></workbook>"#)),
        ("xl/_rels/workbook.xml.rels", format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="sheet" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/>{}</Relationships>"#,
            shared.map(|_| format!(r#"<Relationship Id="strings" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/>"#)).unwrap_or_default())),
        ("xl/worksheets/sheet1.xml", format!(r#"<worksheet xmlns="{NS}"><sheetData>{sheet_data}</sheetData></worksheet>"#)),
    ];
    if let Some(shared) = shared {
        parts.push((
            "xl/sharedStrings.xml",
            format!(r#"<sst xmlns="{NS}">{shared}</sst>"#),
        ));
    }
    if let Some(comments) = comments {
        parts.push(("xl/comments1.xml", format!(r#"<comments xmlns="{NS}"><authors><author>作者</author></authors><commentList>{comments}</commentList></comments>"#)));
        parts.push(("xl/worksheets/_rels/sheet1.xml.rels", format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="comments" Type="{REL}/comments" Target="../comments1.xml"/></Relationships>"#)));
    }
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, xml) in parts {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(xml.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn cell<'a>(book: &'a Workbook, address: &str) -> &'a Cell {
    book.sheets[0].cell(address.parse().unwrap()).unwrap()
}

#[test]
fn shared_runs_omit_decorative_properties_and_preserve_unicode_scalar_positions() {
    let shared = r#"<si><r><rPr><rFont val="한글 Font"/><sz val="11.50"/><b val="0"/><i/><color theme="4" tint="-0.125"/><u val="double"/><strike val="false"/><vertAlign val="superscript"/><family val="2"/><charset val="129"/><scheme val="minor"/></rPr><t xml:space="preserve">한_xD83D__xDE00_ </t></r><r><rPr><b/><color rgb="FFA1B2C3"/></rPr><t>_x0041_&amp;é</t></r></si>"#;
    let bytes = workbook(
        r#"<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>0</v></c></row>"#,
        Some(shared),
        None,
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let first = cell(&book, "A1");
    assert_eq!(
        first.stored.value,
        Some(CellValue::String("한😀 A&é".into()))
    );
    assert_eq!(
        first.stored.source_text.as_deref(),
        Some("한_xD83D__xDE00_ _x0041_&é")
    );
    let rich = first.stored.rich_text.as_ref().unwrap();
    assert_eq!(rich.source_part, "xl/sharedStrings.xml");
    assert_eq!(rich.runs.len(), 2);
    assert_eq!(
        (rich.runs[0].start_character, rich.runs[0].end_character),
        (0, 3)
    );
    assert_eq!(
        (rich.runs[1].start_character, rich.runs[1].end_character),
        (3, 6)
    );
    assert_eq!(rich.runs[0].source_text, "한_xD83D__xDE00_ ");
    assert_eq!(rich.runs[0].text, "한😀 ");
    assert_eq!(
        rich.runs[0].text_spans[0].attributes["{http://www.w3.org/XML/1998/namespace}space"],
        "preserve"
    );
    assert_eq!(first.stored.rich_text, cell(&book, "B1").stored.rich_text);
    let json = serde_json::to_value(first).unwrap();
    assert!(
        json["stored"]["rich_text"]["runs"][0]
            .get("properties")
            .is_none()
    );
    assert_eq!(serde_json::from_value::<Cell>(json).unwrap(), *first);
}

#[test]
fn inline_runs_keep_text_boundaries_empty_runs_and_phonetics_separate() {
    let inline = r#"<row r="1"><c r="A1" t="inlineStr"><is><t>앞</t><r><rPr><b val="false"/></rPr><t>_x00</t><t xml:space="preserve">41_😀</t></r><r><t/></r><rPh sb="0" eb="1"><t>ソース_x0041_</t></rPh><phoneticPr fontId="7" type="fullwidthKatakana" alignment="center"/></is></c><c r="B1" t="inlineStr"><is><t>ordinary</t></is></c></row>"#;
    let book = extract_bytes(workbook(inline, None, None), &Limits::default()).unwrap();
    let evidence = cell(&book, "A1").stored.rich_text.as_ref().unwrap();
    assert_eq!(
        cell(&book, "A1").stored.value,
        Some(CellValue::String("앞_x0041_😀".into()))
    );
    assert_eq!(evidence.runs.len(), 3);
    assert_eq!(evidence.runs[0].kind, "t");
    assert_eq!(evidence.runs[1].kind, "r");
    assert_eq!(evidence.runs[1].text_spans.len(), 2);
    assert_eq!(
        (
            evidence.runs[1].start_character,
            evidence.runs[1].end_character
        ),
        (1, 9)
    );
    assert_eq!(evidence.runs[1].text_spans[1].start_character, 4);
    assert_eq!(
        evidence.runs[2].start_character,
        evidence.runs[2].end_character
    );
    assert_eq!(evidence.phonetic_runs[0].source_text, "ソース_x0041_");
    assert_eq!(evidence.phonetic_runs[0].text, "ソースA");
    assert_eq!(evidence.phonetic_runs[0].attributes["eb"], "1");
    let properties = &evidence.phonetic_properties.as_ref().unwrap().attributes;
    assert!(!properties.contains_key("fontId"));
    assert!(!properties.contains_key("alignment"));
    assert_eq!(properties["type"], "fullwidthKatakana");
    assert!(cell(&book, "B1").stored.rich_text.is_none());
}

#[test]
fn comments_preserve_runs_without_creating_cells_for_missing_anchors() {
    let comment = r#"<comment ref="A1" authorId="0"><text><r><rPr><b/><rFont val="Tahoma"/></rPr><t>作者:</t></r><r><t>本文</t></r></text></comment><comment ref="Z99"><text><r><rPr><i/></rPr><t>unattached</t></r></text></comment>"#;
    let book = extract_bytes(
        workbook(
            r#"<row r="1"><c r="A1"><v>1</v></c></row>"#,
            None,
            Some(comment),
        ),
        &Limits::default(),
    )
    .unwrap();
    let attached = &cell(&book, "A1").comments[0];
    assert_eq!(attached.text, "作者:本文");
    assert_eq!(attached.rich_text.as_ref().unwrap().runs.len(), 2);
    assert_eq!(
        attached.rich_text.as_ref().unwrap().source_part,
        "xl/comments1.xml"
    );
    assert!(book.sheets[0].cell("Z99".parse().unwrap()).is_none());
    assert_eq!(
        book.sheets[0].unattached_comments[0]
            .comment
            .rich_text
            .as_ref()
            .unwrap()
            .runs[0]
            .text,
        "unattached"
    );
}

#[test]
fn repeated_shared_runs_charge_every_retained_copy_and_empty_metadata() {
    let cells = (1..=200)
        .map(|column| {
            format!(
                r#"<c r="{}" t="s"><v>0</v></c>"#,
                CellAddress::new(1, column).unwrap()
            )
        })
        .collect::<String>();
    let long = "한".repeat(100);
    let shared = format!("<si><r><rPr><rFont val=\"{long}\"/></rPr><t>{long}</t></r></si>");
    let bytes = workbook(&format!("<row r=\"1\">{cells}</row>"), Some(&shared), None);
    let limits = Limits {
        max_decoded_text_bytes: 60_000,
        ..Limits::default()
    };
    assert!(
        extract_bytes(bytes.clone(), &limits)
            .unwrap_err()
            .to_string()
            .contains("decoded model text bytes")
    );
    let limits = Limits {
        max_metadata_items: 100,
        ..Limits::default()
    };
    let empty = workbook(
        &format!("<row r=\"1\">{cells}</row>"),
        Some("<si><r><t/></r></si>"),
        None,
    );
    assert!(
        extract_bytes(empty, &limits)
            .unwrap_err()
            .to_string()
            .contains("metadata items")
    );
}

#[test]
fn coverage_exposes_unused_shared_runs_and_unselected_rich_alternatives() {
    let shared = r#"<si><r><t>used</t></r></si><si><r><rPr><b/></rPr><t>unused</t></r></si>"#;
    let book = extract_bytes(
        workbook(
            r#"<row r="1"><c r="A1" t="s"><v>0</v></c></row>"#,
            Some(shared),
            None,
        ),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(
        book.coverage
            .iter()
            .find(|entry| entry.feature == "rich_text_formatting")
            .unwrap()
            .status,
        CoverageStatus::PresentButUnsupported
    );
    assert_eq!(
        cell(&book, "A1").stored.rich_text.as_ref().unwrap().runs[0].text,
        "used"
    );

    let alternatives = r#"<row r="1" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:future="urn:future"><mc:AlternateContent><mc:Choice Requires="future"><c r="A1" t="inlineStr"><is><r><rPr><b/></rPr><t>hidden</t></r></is></c></mc:Choice><mc:Fallback><c r="A1" t="inlineStr"><is><r><rPr><i/></rPr><t>visible</t></r></is></c></mc:Fallback></mc:AlternateContent></row>"#;
    let book = extract_bytes(workbook(alternatives, None, None), &Limits::default()).unwrap();
    assert_eq!(
        book.coverage
            .iter()
            .find(|entry| entry.feature == "rich_text_formatting")
            .unwrap()
            .status,
        CoverageStatus::PresentButUnsupported
    );
    assert_eq!(
        cell(&book, "A1").stored.rich_text.as_ref().unwrap().runs[0].text,
        "visible"
    );
}

#[test]
fn compact_content_retains_identical_shared_and_inline_run_evidence() {
    let blanks = (1..=5000)
        .map(|column| format!(r#"<c r="{}"/>"#, CellAddress::new(1, column).unwrap()))
        .collect::<String>();
    let rows = format!(
        r#"<row r="1">{blanks}</row><row r="2"><c r="A2" t="s"><v>0</v></c><c r="B2" t="inlineStr"><is><r><rPr><b/></rPr><t>inline</t></r></is></c></row>"#
    );
    let bytes = workbook(
        &rows,
        Some(r#"<si><r><rPr><i/></rPr><t>shared</t></r></si>"#),
        None,
    );
    let canonical = extract_bytes(bytes.clone(), &Limits::default()).unwrap();
    let compact = content::extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(compact.report().omitted_blank_cells, 5000);
    for address in ["A2", "B2"] {
        assert_eq!(
            cell(&canonical, address).stored,
            cell(compact.workbook(), address).stored
        );
    }
}

#[test]
#[ignore = "requires the separately acquired original XLSX corpus"]
fn original_rich_text_files_keep_stored_runs() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/all-spreadsheets-20261019/xlsx/poi");
    for file in ["sample.xlsx", "styles.xlsx", "bug66675.xlsx", "50795.xlsx"] {
        let book = extract_path(root.join(file), &Limits::default()).unwrap();
        let rich_cells = book
            .sheets
            .iter()
            .flat_map(|s| &s.cells)
            .filter(|c| c.stored.rich_text.is_some())
            .count();
        let rich_comments = book
            .sheets
            .iter()
            .map(|s| {
                s.cells
                    .iter()
                    .flat_map(|c| &c.comments)
                    .filter(|c| c.rich_text.is_some())
                    .count()
                    + s.unattached_comments
                        .iter()
                        .filter(|c| c.comment.rich_text.is_some())
                        .count()
            })
            .sum::<usize>();
        assert!(rich_cells + rich_comments > 0, "{file}");
    }
}
