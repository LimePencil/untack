use std::{
    io::{Cursor, Read, Write},
    path::PathBuf,
};
use untack_core::{
    extract::{extract_bytes, extract_path},
    limits::Limits,
    model::*,
};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn fixture(name: &str) -> PathBuf {
    root()
        .join("fixtures/synthetic")
        .join(format!("{name}.cell"))
}
fn extract(name: &str) -> Workbook {
    extract_path(fixture(name), &Limits::default()).unwrap()
}
fn cell<'a>(workbook: &'a Workbook, sheet: usize, address: &str) -> &'a Cell {
    workbook.sheets[sheet]
        .cell(address.parse().unwrap())
        .unwrap()
}
fn coverage(workbook: &Workbook, feature: &str) -> CoverageStatus {
    workbook
        .coverage
        .iter()
        .find(|entry| entry.feature == feature)
        .unwrap()
        .status
}

#[test]
fn independent_xml_expectations_preserve_cells_caches_and_formula_metadata() {
    let workbook = extract("cell-semantics");
    assert_eq!(workbook.date_system, DateSystem::Excel1900);
    assert!(workbook.sheets[0].cell("A1".parse().unwrap()).is_none());
    assert_eq!(
        cell(&workbook, 0, "A2").stored.value,
        Some(CellValue::Blank)
    );
    assert_eq!(cell(&workbook, 0, "A3").stored.raw_value, RawValue::Missing);
    assert_eq!(
        cell(&workbook, 0, "A3").stored.value,
        Some(CellValue::String(String::new()))
    );
    assert_eq!(
        cell(&workbook, 0, "A4").stored.value,
        Some(CellValue::Number(0.0))
    );
    assert_eq!(
        cell(&workbook, 0, "A7").stored.value,
        Some(CellValue::String("공유 문자열".into()))
    );
    assert_eq!(
        cell(&workbook, 0, "A8").stored.value,
        Some(CellValue::String("한글".into()))
    );
    let missing = &cell(&workbook, 0, "B1").formula.as_ref().unwrap().cache;
    assert_eq!(missing.raw, RawValue::Missing);
    assert_eq!(missing.value, None);
    let empty = &cell(&workbook, 0, "B2").formula.as_ref().unwrap().cache;
    assert_eq!(empty.raw, RawValue::Empty);
    assert_eq!(empty.value, Some(CellValue::String(String::new())));
    let numeric_empty = &cell(&workbook, 0, "B8").formula.as_ref().unwrap().cache;
    assert_eq!(numeric_empty.raw, RawValue::Empty);
    assert_eq!(numeric_empty.value, None);
    assert_eq!(
        cell(&workbook, 0, "B3")
            .formula
            .as_ref()
            .unwrap()
            .cache
            .value,
        Some(CellValue::Number(0.0))
    );
    assert_eq!(
        cell(&workbook, 0, "B4")
            .formula
            .as_ref()
            .unwrap()
            .cache
            .value,
        Some(CellValue::Error("#DIV/0!".into()))
    );
    assert_eq!(
        cell(&workbook, 0, "B5").stored.value,
        Some(CellValue::String("#DIV/0!".into()))
    );
    assert_eq!(
        cell(&workbook, 0, "B6").stored.value,
        Some(CellValue::Error("#FUTURE!".into()))
    );
    let shared = cell(&workbook, 0, "C1").formula.as_ref().unwrap();
    assert_eq!(shared.kind, FormulaKind::Shared);
    assert_eq!(shared.reference.as_deref(), Some("C1:C2"));
    assert_eq!(shared.shared_index, Some(0));
    let follower = cell(&workbook, 0, "C2").formula.as_ref().unwrap();
    assert_eq!(follower.text, "");
    assert_eq!(follower.shared_index, Some(0));
    assert_eq!(follower.derived_expression_text(), Some("A5+1"));
    assert_eq!(
        cell(&workbook, 0, "C3")
            .formula
            .as_ref()
            .unwrap()
            .shared_index,
        None
    );
    let array = cell(&workbook, 0, "D1").formula.as_ref().unwrap();
    assert_eq!(array.kind, FormulaKind::Array);
    assert_eq!(array.reference.as_deref(), Some("D1:D2"));
    assert!(cell(&workbook, 0, "D2").formula.is_none());
    for (index, error) in [
        "#NULL!", "#DIV/0!", "#VALUE!", "#REF!", "#NAME?", "#NUM!", "#N/A",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(
            cell(&workbook, 0, &format!("E{}", index + 1)).stored.value,
            Some(CellValue::Error((*error).into()))
        );
    }
    assert!(
        workbook.sheets[0]
            .cells
            .iter()
            .filter_map(|cell| cell.formula.as_ref())
            .all(|formula| formula.cache.freshness == CacheFreshness::Unknown)
    );
    assert_eq!(workbook.extraction_status, ExtractionStatus::Partial);
}

#[test]
fn hancom_compatibility_selects_one_record_and_number_formats_keep_context() {
    let workbook = extract("hancell-styles");
    assert_eq!(workbook.styles.cell_formats.len(), 4);
    assert_eq!(
        workbook
            .styles
            .cell_formats
            .iter()
            .map(|format| format.number_format_id.unwrap())
            .collect::<Vec<_>>(),
        vec![0, 14, 165, 164]
    );
    assert_eq!(workbook.styles.number_formats.len(), 2);
    assert!(
        !workbook
            .styles
            .number_formats
            .iter()
            .any(|format| format.id == 0)
    );
    assert_eq!(
        cell(&workbook, 0, "A1")
            .style
            .as_ref()
            .unwrap()
            .number_format_id,
        Some(14)
    );
    assert_eq!(
        cell(&workbook, 0, "B1")
            .style
            .as_ref()
            .unwrap()
            .number_format_code
            .as_deref(),
        Some("000000")
    );
    assert_eq!(
        cell(&workbook, 0, "C1")
            .style
            .as_ref()
            .unwrap()
            .number_format_code
            .as_deref(),
        Some("[h]:mm:ss")
    );
    assert_eq!(
        coverage(&workbook, "extensions"),
        CoverageStatus::PresentButUnsupported
    );
    assert!(
        workbook
            .diagnostics
            .iter()
            .any(|entry| entry.code == "declared_count_mismatch")
    );
}

#[test]
fn dates_keep_serials_and_date_system_without_invented_timestamps() {
    for (name, expected) in [
        ("date1904", DateSystem::Excel1904),
        ("cell-semantics", DateSystem::Excel1900),
    ] {
        let workbook = extract(name);
        assert_eq!(workbook.date_system, expected);
        let serial_60 = cell(&workbook, 0, if name == "date1904" { "A4" } else { "F3" });
        assert_eq!(serial_60.stored.raw_value, RawValue::Text("60".into()));
        assert_eq!(serial_60.stored.value, Some(CellValue::Number(60.0)));
        assert!(serial_60.derived.is_empty());
    }
}

#[test]
fn workbook_metadata_and_sparse_merges_preserve_authored_evidence() {
    let workbook = extract("agent-report");
    assert_eq!(workbook.sheets.len(), 3);
    assert_eq!(workbook.sheets[0].name, "사업비");
    assert_eq!(workbook.sheets[1].visibility, SheetVisibility::Hidden);
    assert_eq!(workbook.sheets[2].visibility, SheetVisibility::VeryHidden);
    let sheet = &workbook.sheets[0];
    assert!(sheet.is_row_hidden(6));
    assert!(sheet.is_column_hidden(4));
    assert_eq!(sheet.merges[0].range.to_string(), "A1:D1");
    assert_eq!(sheet.merges[0].anchor.to_string(), "A1");
    assert!(sheet.cell("B1".parse().unwrap()).is_none());
    assert_eq!(cell(&workbook, 0, "B4").comments[0].text, "실험비");
    assert_eq!(
        cell(&workbook, 0, "B4").comments[0].author.as_deref(),
        Some("작성자")
    );
    assert_eq!(
        sheet.hyperlinks[0].target.as_deref(),
        Some("https://example.invalid/report")
    );
    assert_eq!(sheet.hyperlinks[1].location.as_deref(), Some("'보관'!B2"));
    assert_eq!(workbook.defined_names.len(), 3);
    assert_eq!(
        workbook.defined_names[1].scope,
        NameScope::Sheet {
            sheet_id: "sheet:1".into()
        }
    );
    assert!(workbook.defined_names[2].hidden);
    assert_eq!(
        workbook.extraction_status,
        ExtractionStatus::CompleteForSupportedScope
    );
}

#[test]
fn dimensions_never_allocate_or_fabricate_distant_cells() {
    let workbook = extract("sparse-bounds");
    assert_eq!(workbook.sheets[0].cells.len(), 2);
    assert_eq!(
        workbook.sheets[0].declared_bounds.unwrap().to_string(),
        "A1"
    );
    assert_eq!(
        workbook.sheets[0].observed_bounds.unwrap().to_string(),
        "A1:XFD1048576"
    );
    assert_eq!(workbook.sheets[1].cells.len(), 1);
    assert_eq!(
        workbook.sheets[1].observed_bounds.unwrap().to_string(),
        "B2"
    );
}

#[test]
fn inventory_reports_unsupported_features_independently_of_saved_cells() {
    let workbook = extract("unsupported-features");
    for feature in ["macros", "drawings", "charts", "external_references"] {
        assert_eq!(
            coverage(&workbook, feature),
            CoverageStatus::PresentButUnsupported,
            "{feature}"
        );
    }
    assert_eq!(
        cell(&workbook, 0, "A1").stored.value,
        Some(CellValue::String("저장된 값".into()))
    );
    assert!(
        workbook
            .package_parts
            .iter()
            .any(|part| part.path == "xl/vbsProject.bin"
                && part.coverage == CoverageStatus::PresentButUnsupported)
    );
    assert_eq!(workbook.extraction_status, ExtractionStatus::Partial);
}

#[test]
fn damaged_missing_and_resource_exhausted_inputs_fail_explicitly() {
    for name in [
        "missing-worksheet",
        "malformed-xml",
        "duplicate-part",
        "unsafe-relationship",
        "non-ooxml",
    ] {
        assert!(
            extract_path(fixture(name), &Limits::default()).is_err(),
            "{name}"
        );
    }
    let limits = Limits {
        max_string_bytes: 1024,
        ..Limits::default()
    };
    assert!(
        extract_path(fixture("limit-text"), &limits)
            .unwrap_err()
            .to_string()
            .contains("limit")
    );
    let limits = Limits {
        max_cells: 1,
        ..Limits::default()
    };
    assert!(
        extract_path(fixture("sparse-bounds"), &limits)
            .unwrap_err()
            .to_string()
            .contains("cells")
    );
    let limits = Limits {
        max_shared_strings: 0,
        ..Limits::default()
    };
    assert!(
        extract_path(fixture("cell-semantics"), &limits)
            .unwrap_err()
            .to_string()
            .contains("shared strings")
    );
}

fn rewrite_part(name: &str, target: &str, change: impl Fn(&str) -> String) -> Vec<u8> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(std::fs::read(fixture(name)).unwrap())).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let part_name = part.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        part.read_to_end(&mut bytes).unwrap();
        if part_name == target {
            bytes = change(std::str::from_utf8(&bytes).unwrap()).into_bytes();
        }
        output
            .start_file(
                part_name,
                zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Stored),
            )
            .unwrap();
        output.write_all(&bytes).unwrap();
    }
    output.finish().unwrap().into_inner()
}

#[test]
fn repeated_shared_text_is_charged_for_each_retained_copy() {
    let cells: String = (1..=800)
        .map(|column| {
            format!(
                "<c r=\"{}\" t=\"s\"><v>0</v></c>",
                untack_core::address::CellAddress::new(100, column).unwrap()
            )
        })
        .collect();
    let bytes = rewrite_part("cell-semantics", "xl/worksheets/sheet1.xml", |xml| {
        xml.replace(
            "<sheetData>",
            &format!("<sheetData><row r=\"100\">{cells}</row>"),
        )
    });
    let limits = Limits {
        max_decoded_text_bytes: 20_000,
        ..Limits::default()
    };
    // The original shared-string table and all its normal metadata fit. Only
    // retained repetitions cross the limit; cell and XML node counts still fit.
    assert!(extract_path(fixture("cell-semantics"), &limits).is_ok());
    assert!(
        extract_bytes(bytes, &limits)
            .unwrap_err()
            .to_string()
            .contains("decoded model text")
    );
}

#[test]
fn comments_without_cells_do_not_create_stored_evidence() {
    let bytes = rewrite_part("agent-report", "xl/comments1.xml", |xml| {
        xml.replace("ref=\"B4\"", "ref=\"Z99\"")
    });
    let workbook = extract_bytes(bytes, &Limits::default()).unwrap();
    assert!(workbook.sheets[0].cell("Z99".parse().unwrap()).is_none());
    assert_eq!(
        workbook.sheets[0].unattached_comments[0]
            .address
            .to_string(),
        "Z99"
    );
    assert_eq!(
        workbook.sheets[0].unattached_comments[0].comment.text,
        "실험비"
    );
}

#[test]
fn base_style_references_and_application_flags_remain_separate_from_effective_formats() {
    let bytes = rewrite_part("agent-report", "xl/styles.xml", |xml| {
        xml.replace(
            "<cellStyleXfs count=\"1\"><xf numFmtId=\"0\"",
            "<cellStyleXfs count=\"1\"><xf numFmtId=\"14\"",
        )
        .replace(
            "<xf numFmtId=\"165\"",
            "<xf numFmtId=\"165\" applyNumberFormat=\"false\"",
        )
    });
    let workbook = extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(
        workbook.styles.cell_style_formats[0].number_format_id,
        Some(14)
    );
    let identifier = cell(&workbook, 0, "B10").style.as_ref().unwrap();
    assert_eq!(identifier.number_format_id, Some(165));
    assert_eq!(identifier.apply_number_format, Some(false));
    assert_eq!(identifier.xf_id, Some(0));
    assert_eq!(identifier.number_format_code.as_deref(), Some("000000"));
    assert_eq!(
        coverage(&workbook, "style_inheritance"),
        CoverageStatus::PresentButUnsupported
    );
    assert!(
        workbook.sheets[0]
            .diagnostics
            .iter()
            .any(|entry| entry.code == "base_style_inheritance")
    );
}

#[test]
fn source_hash_and_cell_citations_are_deterministic_and_bind_input_bytes() {
    let first = extract("agent-report");
    let repeated = extract("agent-report");
    assert_eq!(first, repeated);
    let citation = first
        .source_ref("sheet:1", "B8".parse().unwrap())
        .citation();
    assert!(citation.contains(first.source.sha256.as_str()));
    assert!(citation.ends_with("!sheet:1!B8"));
    let changed_bytes = rewrite_part("agent-report", "xl/worksheets/sheet1.xml", |xml| {
        xml.replace("<v>3000</v>", "<v>3001</v>")
    });
    let changed = extract_bytes(changed_bytes, &Limits::default()).unwrap();
    assert_ne!(first.source.sha256, changed.source.sha256);
    assert_ne!(
        citation,
        changed
            .source_ref("sheet:1", "B8".parse().unwrap())
            .citation()
    );
}
