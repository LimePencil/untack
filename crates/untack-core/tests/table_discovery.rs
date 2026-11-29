use untack_core::{
    address::CellRange,
    model::{
        Cell, CellValue, CoverageStatus, DetectedFormat, ExtractorInfo, FeatureCoverage, FileHash,
        MergedRange, RawValue, Sheet, SheetVisibility, SourceFile, StoredCell, Workbook,
    },
    tables::{TableError, TableOptions, suggest_tables},
};

fn workbook(cells: &[(&str, CellValue)]) -> Workbook {
    let mut workbook = Workbook::new(
        SourceFile {
            sha256: FileHash::parse(&"ab".repeat(32)).unwrap(),
            size_bytes: 10,
            file_name: None,
        },
        DetectedFormat::OoxmlSpreadsheet,
        ExtractorInfo {
            name: "test".into(),
            version: "test".into(),
            backend: "author-known".into(),
            backend_version: "test".into(),
        },
    );
    let mut sheet = Sheet::new("sheet:1", "보고서", 0, "xl/worksheets/sheet1.xml");
    sheet.cells = cells
        .iter()
        .map(|(address, value)| {
            let raw = match value {
                CellValue::Number(number) => RawValue::Text(number.to_string()),
                CellValue::String(text) => RawValue::from_present_text(text.clone()),
                _ => RawValue::Missing,
            };
            Cell::new(
                address.parse().unwrap(),
                StoredCell {
                    raw_value: raw,
                    value: Some(value.clone()),
                    ..StoredCell::default()
                },
            )
        })
        .collect();
    sheet.cells.sort_by_key(|cell| cell.address);
    let mut coverage = FeatureCoverage::new("cells", CoverageStatus::Extracted);
    coverage.parts.push(sheet.part.clone());
    coverage.sheet_ids.push(sheet.id.clone());
    workbook.coverage.push(coverage);
    workbook.sheets.push(sheet);
    workbook
}
fn text(value: &str) -> CellValue {
    CellValue::String(value.into())
}
fn number(value: f64) -> CellValue {
    CellValue::Number(value)
}
fn range(value: &str) -> CellRange {
    value.parse().unwrap()
}

#[test]
fn date_context_above_candidate_is_discoverable_without_becoming_a_table() {
    let mut workbook = workbook(&[
        ("C3", text("기준일")),
        ("F3", text("2026-10-16")),
        ("C11", text("항목")),
        ("D11", text("금액")),
        ("C12", text("문화유산")),
        ("D12", number(10.0)),
    ]);
    workbook.sheets[0]
        .merges
        .push(MergedRange::new(range("F3:I3")));
    let before = serde_json::to_value(&workbook).unwrap();
    let response = suggest_tables(&workbook, &TableOptions::default()).unwrap();
    assert_eq!(response.candidates.len(), 1);
    assert_eq!(response.candidates[0].source.range, range("C11:D12"));
    let context = &response.sheet_contexts[0];
    assert_eq!(
        context.inspection_range.as_ref().unwrap().range,
        range("C3:I12")
    );
    let source = context.unclassified_bounds.as_ref().unwrap();
    assert_eq!(source.range, range("C3:I3"));
    assert_eq!(source.file_hash, workbook.source.sha256);
    assert_eq!(source.sheet_id, "sheet:1");
    assert_eq!(context.unclassified_cell_count, 2);
    assert_eq!(context.unclassified_merge_count, 1);
    assert_eq!(serde_json::to_value(&workbook).unwrap(), before);
}

#[test]
fn no_candidates_still_exposes_sparse_blank_records_merges_and_hidden_sheets() {
    let mut workbook = workbook(&[
        ("C3", text("Date")),
        ("F3", text("2026-10-16")),
        ("A1000000", CellValue::Blank),
    ]);
    workbook.sheets[0].visibility = SheetVisibility::VeryHidden;
    workbook.sheets[0]
        .merges
        .push(MergedRange::new(range("XFD1:XFD1048576")));
    workbook
        .sheets
        .push(Sheet::new("empty", "Empty", 1, "xl/worksheets/sheet2.xml"));
    let response = suggest_tables(&workbook, &TableOptions::default()).unwrap();
    assert!(response.candidates.is_empty());
    assert_eq!(response.sheet_contexts.len(), 2);
    let context = &response.sheet_contexts[0];
    assert_eq!(context.sheet_visibility, SheetVisibility::VeryHidden);
    assert_eq!(
        context.inspection_range.as_ref().unwrap().range,
        range("A1:XFD1048576")
    );
    assert_eq!(context.unclassified_bounds, context.inspection_range);
    assert_eq!(context.stored_cell_count, 3);
    assert_eq!(context.unclassified_cell_count, 3);
    assert!(response.sheet_contexts[1].inspection_range.is_none());
    let selected = suggest_tables(
        &workbook,
        &TableOptions {
            sheet_id: Some("empty".into()),
            ..TableOptions::default()
        },
    )
    .unwrap();
    assert_eq!(selected.sheet_contexts.len(), 1);
    assert_eq!(selected.sheet_contexts[0].sheet_id, "empty");
}

#[test]
fn discovery_respects_merge_and_output_budgets() {
    let mut workbook = workbook(&[]);
    workbook.sheets[0]
        .merges
        .push(MergedRange::new(range("A1:XFD1048576")));
    assert!(matches!(
        suggest_tables(
            &workbook,
            &TableOptions {
                max_scanned_cells: 0,
                ..TableOptions::default()
            }
        ),
        Err(TableError::InferenceBudget {
            resource: "scanned merges",
            ..
        })
    ));
    assert!(matches!(
        suggest_tables(
            &workbook,
            &TableOptions {
                max_output_bytes: 1,
                ..TableOptions::default()
            }
        ),
        Err(TableError::InferenceBudget { .. })
    ));
}
