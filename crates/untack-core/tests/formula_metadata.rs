use std::{
    io::{Cursor, Read, Write},
    path::PathBuf,
};
use untack_core::{
    extract::extract_bytes,
    limits::Limits,
    model::{CoverageStatus, ExtractionStatus, FormulaKind, Workbook},
    query::{FindRequest, QueryOptions, find},
    tables::{MarkdownLimits, read_table, read_table_html},
};

fn package(rows: &str) -> Vec<u8> {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/synthetic/cell-semantics.cell");
    let mut archive = zip::ZipArchive::new(Cursor::new(std::fs::read(fixture).unwrap())).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let name = part.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        part.read_to_end(&mut bytes).unwrap();
        if name == "xl/worksheets/sheet1.xml" {
            bytes = format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{rows}</sheetData></worksheet>"#).into_bytes();
        }
        output
            .start_file(
                name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        output.write_all(&bytes).unwrap();
    }
    output.finish().unwrap().into_inner()
}

#[test]
fn shared_translation_uses_physical_offsets_and_keeps_overridden_follower_text() {
    let bytes = package(
        r#"<row r="2"><c r="B2"><f t="shared" si="0"/><v>1.00</v></c></row><row r="3"><c r="C3"><f t="shared" si="0" ref="B2:D4">SUM(B2,$B2,B$2,$B$2,"B2",B2:C3)</f><v>2</v></c></row><row r="4"><c r="C4"><f>B99</f><v>3</v></c><c r="D4"><f t="shared" si="0">IGNORED()</f><v>4</v></c></row>"#,
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let sheet = &book.sheets[0];
    for (address, expected) in [
        ("B2", "SUM(A1,$B1,A$2,$B$2,\"B2\",A1:B2)"),
        ("D4", "SUM(C3,$B3,C$2,$B$2,\"B2\",C3:D4)"),
    ] {
        let formula = sheet
            .cell(address.parse().unwrap())
            .unwrap()
            .formula
            .as_ref()
            .unwrap();
        assert_eq!(formula.derived_expression_text(), Some(expected));
        assert_eq!(formula.text, if address == "D4" { "IGNORED()" } else { "" });
        assert_eq!(formula.attributes["si"], "0");
        assert!(formula.reference.is_none());
        let derived = formula.derived_expression.as_ref().unwrap();
        assert_eq!(derived.kind, "shared_formula_expression");
        assert_eq!(
            derived.provenance.method,
            "ooxml_shared_formula_a1_translation"
        );
        assert_eq!(derived.provenance.sources.len(), 2);
        for (citation, expected) in derived.provenance.sources.iter().zip(["C3", address]) {
            assert_eq!(citation.file_hash, book.source.sha256);
            assert_eq!(citation.sheet_id, sheet.id);
            assert_eq!(citation.range.to_string(), expected);
        }
    }
    assert_eq!(
        sheet
            .cell("B2".parse().unwrap())
            .unwrap()
            .formula
            .as_ref()
            .unwrap()
            .cache
            .raw
            .as_text(),
        Some("1.00")
    );
    for address in ["C3", "C4"] {
        assert!(
            sheet
                .cell(address.parse().unwrap())
                .unwrap()
                .formula
                .as_ref()
                .unwrap()
                .derived_expression
                .is_none()
        );
    }
}

#[test]
fn ambiguous_groups_and_unsupported_syntax_never_supply_partial_expressions() {
    for (rows, diagnostic) in [
        (
            r#"<row r="1"><c r="A1"><f t="shared" si="0" ref="A1:A3">B1</f></c><c r="B1"><f t="shared" si="0" ref="A1:B3">C1</f></c></row><row r="2"><c r="A2"><f t="shared" si="0"/></c></row>"#,
            "shared_formula_duplicate_anchor",
        ),
        (
            r#"<row r="1"><c r="A1"><f t="shared" si="0" ref="A1:A2">B1+Table1[Column]</f></c></row><row r="2"><c r="A2"><f t="shared" si="0"/></c></row>"#,
            "shared_formula_expression_unsupported",
        ),
        (
            r#"<row r="1"><c r="A1"><f t="shared" si="0" ref="A1:A2">B1+A1048576</f></c></row><row r="2"><c r="A2"><f t="shared" si="0"/></c></row>"#,
            "shared_formula_expression_unsupported",
        ),
        (
            r#"<row r="1"><c r="A1"><f t="shared" si="0" ref="A1:A2"/></c></row><row r="2"><c r="A2"><f t="shared" si="0"/></c></row>"#,
            "shared_formula_missing_expression",
        ),
    ] {
        let book = extract_bytes(package(rows), &Limits::default()).unwrap();
        assert_eq!(
            metadata_status(&book),
            CoverageStatus::PresentButUnsupported
        );
        assert!(
            book.sheets[0]
                .diagnostics
                .iter()
                .any(|d| d.code == diagnostic)
        );
        assert!(
            book.sheets[0]
                .cell("A2".parse().unwrap())
                .unwrap()
                .formula
                .as_ref()
                .unwrap()
                .derived_expression
                .is_none()
        );
    }
}

#[test]
fn derived_shared_expressions_are_searchable_and_cited_in_evidence_tables() {
    let book = extract_bytes(package(r#"<row r="1"><c r="A1"><f t="shared" si="0" ref="A1:A2">B1+7</f><v>10</v></c></row><row r="2"><c r="A2"><f t="shared" si="0">IGNORED()</f><v>11</v></c></row>"#), &Limits::default()).unwrap();
    let mut request = FindRequest {
        options: QueryOptions::default(),
        query: "B2+7".into(),
        sheet: Some(book.sheets[0].id.clone()),
        case_sensitive: true,
        include_formulas: false,
        context_radius: 0,
    };
    assert_eq!(
        find(&book, &request, &Limits::default())
            .unwrap()
            .total_items,
        0
    );
    request.include_formulas = true;
    let response = find(&book, &request, &Limits::default()).unwrap();
    assert_eq!(response.total_items, 1);
    assert!(
        serde_json::to_string(&response.items[0].data)
            .unwrap()
            .contains("formula.derived_expression.value")
    );
    let sheet = &book.sheets[0];
    let md = read_table(
        &book,
        &sheet.id,
        "A2".parse().unwrap(),
        &MarkdownLimits::default(),
    )
    .unwrap();
    let html = read_table_html(
        &book,
        &sheet.id,
        "A2".parse().unwrap(),
        &MarkdownLimits::default(),
    )
    .unwrap();
    for output in [&md.markdown, &html.html] {
        assert!(output.contains("derived formula: B2+7"));
        assert!(output.contains("IGNORED()"));
        assert!(
            output
                .replace("&#95;", "_")
                .contains("ooxml_shared_formula_a1_translation")
        );
        assert!(output.contains(book.source.sha256.as_str()));
    }
    let limits = MarkdownLimits {
        max_cell_bytes: 100,
        ..MarkdownLimits::default()
    };
    assert!(read_table(&book, &sheet.id, "A2".parse().unwrap(), &limits).is_err());
    assert!(read_table_html(&book, &sheet.id, "A2".parse().unwrap(), &limits).is_err());
    let mut before = book.clone();
    before.sheets[0].cells[1]
        .formula
        .as_mut()
        .unwrap()
        .derived_expression = None;
    assert_eq!(
        untack_core::export::markdown(&book, None, &Limits::default()).unwrap(),
        untack_core::export::markdown(&before, None, &Limits::default()).unwrap()
    );
}

#[test]
fn repeated_shared_derivations_are_charged_to_the_decoded_text_budget() {
    let make = |shared: bool| {
        let mut rows = String::from(
            r#"<row r="1"><c r="A1"><f t="shared" si="0" ref="A1:A300">B1+7</f></c></row>"#,
        );
        for row in 2..=300 {
            let formula = if shared {
                r#"<f t="shared" si="0"/>"#
            } else {
                "<f>1</f>"
            };
            rows.push_str(&format!(
                r#"<row r="{row}"><c r="A{row}">{formula}<v>1</v></c></row>"#
            ));
        }
        package(&rows)
    };
    let limits = Limits {
        max_decoded_text_bytes: 50_000,
        ..Limits::default()
    };
    extract_bytes(make(false), &limits).unwrap();
    let error = extract_bytes(make(true), &limits).unwrap_err().to_string();
    assert!(error.contains("decoded model text bytes"), "{error}");
}

fn metadata_status(workbook: &Workbook) -> CoverageStatus {
    workbook
        .coverage
        .iter()
        .find(|feature| feature.feature == "formula_metadata")
        .unwrap()
        .status
}

#[test]
fn orphan_and_array_anchor_mismatch_are_cited_and_preserve_metadata() {
    let bytes = package(
        r#"<row r="1"><c r="A1"><f t="shared" si="42"/><v>9</v></c><c r="B1"><f t="array" ref="$C$1:$C$2">SUM(A1:A2)</f><v>12</v></c></row>"#,
    );
    let workbook = extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(workbook.extraction_status, ExtractionStatus::Partial);
    assert_eq!(
        metadata_status(&workbook),
        CoverageStatus::PresentButUnsupported
    );
    let sheet = &workbook.sheets[0];
    for (address, code) in [
        ("A1", "shared_formula_missing_anchor"),
        ("B1", "array_formula_anchor_mismatch"),
    ] {
        let diagnostic = sheet
            .diagnostics
            .iter()
            .find(|item| item.code == code)
            .unwrap();
        assert_eq!(diagnostic.part.as_deref(), Some(sheet.part.as_str()));
        let source = diagnostic.source.as_ref().unwrap();
        assert_eq!(source.file_hash, workbook.source.sha256);
        assert_eq!(source.sheet_id, sheet.id);
        assert_eq!(source.range.to_string(), address);
    }
    let follower = sheet
        .cell("A1".parse().unwrap())
        .unwrap()
        .formula
        .as_ref()
        .unwrap();
    assert_eq!(follower.shared_index, Some(42));
    assert_eq!(
        follower.attributes.get("si").map(String::as_str),
        Some("42")
    );
    assert!(follower.text.is_empty());
    assert!(follower.derived_expression.is_none());
    let array = sheet
        .cell("B1".parse().unwrap())
        .unwrap()
        .formula
        .as_ref()
        .unwrap();
    assert_eq!(array.kind, FormulaKind::Array);
    assert_eq!(array.reference.as_deref(), Some("$C$1:$C$2"));
    assert_eq!(array.text, "SUM(A1:A2)");
    assert_eq!(array.cache.raw.as_text(), Some("12"));
}

#[test]
fn valid_shared_followers_gain_derived_expressions_without_rewriting_records() {
    let bytes = package(
        r#"<row r="2"><c r="A2"><f t="shared" si="42"/><v>2</v></c></row><row r="1"><c r="A1"><f t="shared" si="42" ref="A1:A2">ROW()</f><v>1</v></c><c r="B1"><f t="array" ref="B1:B2">A1:A2</f><v>1</v></c></row>"#,
    );
    let workbook = extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(metadata_status(&workbook), CoverageStatus::Extracted);
    let sheet = &workbook.sheets[0];
    assert!(
        !sheet
            .diagnostics
            .iter()
            .any(|item| item.code.starts_with("shared_formula_")
                || item.code.starts_with("array_formula_"))
    );
    let follower = sheet
        .cell("A2".parse().unwrap())
        .unwrap()
        .formula
        .as_ref()
        .unwrap();
    assert!(follower.text.is_empty());
    assert_eq!(follower.derived_expression_text(), Some("ROW()"));
}

#[test]
fn formula_metadata_diagnostics_respect_decoded_text_budget() {
    let cells: String = (1..=200)
        .map(|row| {
            format!(r#"<row r="{row}"><c r="A{row}"><f t="shared" si="{row}"/><v>1</v></c></row>"#)
        })
        .collect();
    let bytes = package(&cells);
    let limits = Limits {
        max_decoded_text_bytes: 16_000,
        ..Limits::default()
    };
    // Equivalent short records fit; the extra retained diagnostic text must
    // remain within the same extraction budget.
    let valid_cells: String = (1..=200)
        .map(|row| format!(r#"<row r="{row}"><c r="A{row}"><f>1</f><v>1</v></c></row>"#))
        .collect();
    extract_bytes(package(&valid_cells), &limits).unwrap();
    let error = extract_bytes(bytes, &limits).unwrap_err().to_string();
    assert!(error.contains("decoded model text bytes"), "{error}");
}

#[test]
fn shared_follower_expression_is_preserved_without_becoming_an_anchor() {
    for (address, expected_status) in [
        ("A2", CoverageStatus::Extracted),
        ("A3", CoverageStatus::PresentButUnsupported),
    ] {
        let bytes = package(&format!(
            r#"<row r="1"><c r="A1"><f t="shared" si="7" ref="A1:A2">ROW()</f><v>1</v></c></row><row r="{}"><c r="{address}"><f t="shared" si="7">ROW()</f><v>2</v></c></row>"#,
            &address[1..]
        ));
        let workbook = extract_bytes(bytes, &Limits::default()).unwrap();
        assert_eq!(metadata_status(&workbook), expected_status);
        let sheet = &workbook.sheets[0];
        assert!(
            !sheet
                .diagnostics
                .iter()
                .any(|item| item.code == "shared_formula_duplicate_anchor"
                    || item.code == "shared_formula_missing_range")
        );
        assert_eq!(
            sheet
                .diagnostics
                .iter()
                .any(|item| item.code == "shared_formula_follower_outside_range"),
            address == "A3"
        );
        let follower = sheet
            .cell(address.parse().unwrap())
            .unwrap()
            .formula
            .as_ref()
            .unwrap();
        assert_eq!(follower.text, "ROW()");
        assert_eq!(follower.shared_index, Some(7));
        assert!(follower.reference.is_none());
        assert_eq!(
            follower.derived_expression_text(),
            (address == "A2").then_some("ROW()")
        );
    }
}
