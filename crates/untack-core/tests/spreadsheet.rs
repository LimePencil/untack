use serde_json::{Value, json};
use std::{
    fmt::Write as _,
    io::{Cursor, Read, Write},
};
use untack_core::{
    extract,
    limits::Limits,
    query,
    spreadsheet::{self, ProjectionError, ProjectionMode, Selection, Spreadsheet},
};

fn projection(book: &Spreadsheet, selection: Selection) -> Value {
    serde_json::from_slice(&book.bounded_json(selection, &Limits::default()).unwrap()).unwrap()
}

fn replace_parts(input: &[u8], replacements: &[(&str, &str)]) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(input)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let name = part.name().unwrap().into_owned();
        output
            .start_file(&name, zip::write::SimpleFileOptions::default())
            .unwrap();
        if let Some((_, text)) = replacements.iter().find(|(path, _)| *path == name) {
            output.write_all(text.as_bytes()).unwrap();
        } else {
            let mut bytes = Vec::new();
            part.read_to_end(&mut bytes).unwrap();
            output.write_all(&bytes).unwrap();
        }
    }
    output.finish().unwrap().into_inner()
}

#[test]
fn sparse_rows_caches_and_styles_keep_their_saved_values() {
    let original = include_bytes!("../../../fixtures/synthetic/cell-semantics.cell");
    let snapshot =
        spreadsheet::extract_bytes(original.to_vec(), &Limits::default(), false).unwrap();
    let book = projection(&snapshot, Selection::default());
    assert_eq!(book["schema_version"], 1);
    assert_eq!(book["date_system"], "excel1900");
    assert_eq!(book["sheet_count"], 1);
    let sheet = &book["sheets"][0];
    assert_eq!(sheet["part"], "xl/worksheets/sheet1.xml");
    assert_eq!(sheet["observed_bounds"], "A1:F8");
    let cells = sheet["cells"].as_array().unwrap();
    for expected in [
        json!([1,2,null,{"kind":"blank","formula":"1+1"}]),
        json!([1,3,"1",{"kind":"number"}]),
        json!([1,5,"#NULL!",{"kind":"error"}]),
        json!([2,2,"",{"formula":"\"\""}]),
        json!([2,6,"1900-02-28",{"kind":"number","raw":"59","number_format_id":14}]),
        json!([3, 1, ""]),
        json!([5,1,"true",{"kind":"boolean","raw":"1"}]),
        json!([8, 1, "한글"]),
        json!([8,2,null,{"kind":"blank","raw":"","formula":"NA()"}]),
    ] {
        assert!(
            cells.contains(&expected),
            "missing {expected} from {cells:?}"
        );
    }
    assert!(!cells.iter().any(|cell| cell[0] == 2 && cell[1] == 1));
    assert!(
        sheet["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|diagnostic| { diagnostic.get("source").is_none() })
    );
}

#[test]
fn metadata_and_cell_windows_keep_distinct_blank_and_unstored_coordinates() {
    let input = include_bytes!("../../../fixtures/synthetic/agent-report.cell");
    let comments = r#"<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><authors><author>작성자</author></authors><commentList><comment ref="B4" authorId="0"><text><t>실험비</t></text></comment><comment ref="XFD1048576" authorId="0"><text><t>마지막</t></text></comment></commentList></comments>"#;
    let bytes = replace_parts(input, &[("xl/comments1.xml", comments)]);
    let snapshot = spreadsheet::extract_bytes(bytes, &Limits::default(), false).unwrap();
    let selection = Selection {
        sheet_index: Some(0),
        mode: ProjectionMode::Metadata,
        ..Default::default()
    };
    let metadata = projection(&snapshot, selection);
    let sheet = &metadata["sheets"][0];
    assert_eq!(sheet["cells"], json!([]));
    assert_eq!(sheet["merges"], json!(["A1:D1"]));
    assert_eq!(sheet["hyperlinks"][0]["range"], "A12");
    assert_eq!(sheet["hyperlinks"][1]["location"], "'보관'!B2");
    assert_eq!(
        sheet["comments"],
        json!([
            {"address":"B4","author":"작성자","text":"실험비"},
            {"address":"XFD1048576","author":"작성자","text":"마지막"}
        ])
    );
    let window = projection(
        &snapshot,
        Selection {
            start_row: Some(1_048_576),
            ..selection
        },
    );
    let last = &window["sheets"][0];
    assert_eq!(
        last["comments"],
        json!([{"address":"XFD1048576","author":"작성자","text":"마지막"}])
    );
    assert_eq!(last["merges"], json!([]));
    assert_eq!(last["hyperlinks"], json!([]));
    let cells = projection(
        &snapshot,
        Selection {
            start_row: Some(4),
            end_row: Some(4),
            mode: ProjectionMode::Cells,
            ..selection
        },
    );
    assert_eq!(cells["sheets"][0]["comments"], json!([]));
    assert_eq!(cells["number_formats"], json!([]));
    assert!(
        cells["sheets"][0]["cells"]
            .as_array()
            .unwrap()
            .iter()
            .all(|cell| cell[0] == 4)
    );
    assert_eq!(cells["sheet_count"], metadata["sheet_count"]);
}

#[test]
fn large_workbook_fits_default_projection_and_can_recover_from_a_smaller_cap() {
    let mut sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#.to_owned();
    for row in 1..=40_000 {
        write!(sheet, r#"<row r="{row}"><c r="A{row}"><v>{row}.00</v></c><c r="B{row}" t="inlineStr"><is><t>saved row</t></is></c></row>"#).unwrap();
    }
    sheet.push_str("</sheetData></worksheet>");
    let original = include_bytes!("../../../fixtures/synthetic/cell-semantics.cell");
    let input = replace_parts(original, &[("xl/worksheets/sheet1.xml", &sheet)]);
    let limits = Limits::default();
    let canonical = extract::extract_bytes(input.clone(), &limits).unwrap();
    assert_eq!(
        query::bounded_json(&canonical, limits.max_output_bytes)
            .unwrap_err()
            .code,
        "output_limit"
    );
    drop(canonical);

    let snapshot = spreadsheet::extract_bytes(input, &limits, false).unwrap();
    let all = snapshot
        .bounded_json(Selection::default(), &limits)
        .unwrap();
    let book: Value = serde_json::from_slice(&all).unwrap();
    assert_eq!(book["sheets"][0]["cells"].as_array().unwrap().len(), 80_000);
    assert_eq!(book["sheets"][0]["observed_bounds"], "A1:B40000");
    let mut tiny = Limits {
        max_output_bytes: 1_024,
        ..limits
    };
    assert!(matches!(
        snapshot.bounded_json(Selection::default(), &tiny),
        Err(ProjectionError::OutputLimit)
    ));
    let selection = Selection {
        sheet_index: Some(0),
        start_row: Some(39_999),
        mode: ProjectionMode::Cells,
        ..Default::default()
    };
    let tail = snapshot.bounded_json(selection, &tiny).unwrap();
    let book: Value = serde_json::from_slice(&tail).unwrap();
    assert_eq!(
        book["sheets"][0]["cells"],
        json!([
            [39_999,1,"39999.00",{"kind":"number"}], [39_999,2,"saved row"],
            [40_000,1,"40000.00",{"kind":"number"}], [40_000,2,"saved row"]
        ])
    );
    tiny.max_output_bytes = tail.len() as u64;
    assert_eq!(snapshot.bounded_json(selection, &tiny).unwrap(), tail);
    tiny.max_output_bytes -= 1;
    assert!(matches!(
        snapshot.bounded_json(selection, &tiny),
        Err(ProjectionError::OutputLimit)
    ));
}

#[test]
fn legacy_drawings_keep_saved_text_and_partial_status() {
    let bytes = include_bytes!("../../../fixtures/hancell/drawings-biff8.xls");
    let snapshot = spreadsheet::extract_bytes(bytes.to_vec(), &Limits::default(), true).unwrap();
    let book = projection(&snapshot, Selection::default());
    assert_eq!(book["format"], "biff8_spreadsheet");
    assert_eq!(book["extraction_status"], "partial");
    assert!(!book["coverage"].as_array().unwrap().is_empty());
    assert_eq!(
        book["sheets"][0]["drawing_text"][0]["paragraphs"],
        json!(["Review note", "한글 🚀"])
    );
}
