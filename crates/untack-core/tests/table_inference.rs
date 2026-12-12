use untack_core::{
    address::CellRange,
    model::{
        CachedResult, Cell, CellStorageType, CellValue, ColumnMetadata, CoverageStatus,
        DetectedFormat, ExtractionStatus, ExtractorInfo, FeatureCoverage, FileHash, Formula,
        MergedRange, RawValue, RowMetadata, Sheet, SheetVisibility, SourceFile, StoredCell,
        Workbook,
    },
    tables::{MarkdownLimits, TableError, TableOptions, read_table, suggest_tables},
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
fn adjacent_regions_preserve_hidden_content_subtotals_and_grand_totals() {
    let mut workbook = workbook(&[
        ("A1", text("항목")),
        ("B1", text("금액")),
        ("A2", text("A")),
        ("B2", number(10.0)),
        ("A3", text("소계")),
        ("B3", number(10.0)),
        ("A4", text("총계")),
        ("B4", number(10.0)),
        ("D1", text("Item")),
        ("E1", text("Value")),
        ("D2", text("B")),
        ("E2", number(20.0)),
        ("D3", text("subtotal")),
        ("E3", number(20.0)),
        ("D4", text("grand total")),
        ("E4", number(20.0)),
    ]);
    workbook.sheets[0].visibility = SheetVisibility::Hidden;
    workbook.sheets[0].rows.push(RowMetadata {
        row: 2,
        hidden: true,
        ..RowMetadata::default()
    });
    workbook.sheets[0].columns.push(ColumnMetadata {
        first: 2,
        last: 2,
        hidden: true,
        ..ColumnMetadata::default()
    });
    let before = serde_json::to_value(&workbook).unwrap();
    let result = suggest_tables(&workbook, &TableOptions::default()).unwrap();
    assert!(result.includes_hidden_sheets_rows_columns);
    assert_eq!(result.candidates.len(), 2);
    assert_eq!(result.candidates[0].source.range, range("A1:B4"));
    assert_eq!(result.candidates[1].source.range, range("D1:E4"));
    for candidate in &result.candidates {
        assert_eq!(candidate.totals.len(), 2);
        assert_eq!(candidate.stored_cell_count, 8);
        assert!(!candidate.uncertainty.is_empty());
        for item in candidate.headers.iter().chain(&candidate.totals) {
            assert!(!item.uncertainty.is_empty());
            for source in &item.sources {
                assert_eq!(source.file_hash, workbook.source.sha256);
                assert!(workbook.sheets[0].cell(source.range.start()).is_some());
            }
        }
    }
    assert!(result.candidates[0].contains_hidden_rows);
    assert!(result.candidates[0].contains_hidden_columns);
    assert_eq!(serde_json::to_value(&workbook).unwrap(), before);
    let markdown = read_table(
        &workbook,
        "sheet:1",
        range("A1:B4"),
        &MarkdownLimits::default(),
    )
    .unwrap();
    assert!(markdown.markdown.contains("2 (hidden)"));
    assert!(markdown.markdown.contains("hidden column"));
    assert!(markdown.markdown.contains("소계"));
    assert!(markdown.markdown.contains("총계"));
    assert_eq!(markdown.cell_sources.len(), 8);
}

#[test]
fn repeated_headers_are_suggestions_and_original_rows_remain_readable() {
    let workbook = workbook(&[
        ("A1", text("항목")),
        ("B1", text("금액")),
        ("A2", text("A")),
        ("B2", number(10.0)),
        ("A3", text("소계")),
        ("B3", number(10.0)),
        ("A4", text("항목")),
        ("B4", text("금액")),
        ("A5", text("B")),
        ("B5", number(20.0)),
        ("A6", text("총계")),
        ("B6", number(30.0)),
    ]);
    let result = suggest_tables(&workbook, &TableOptions::default()).unwrap();
    let candidate = &result.candidates[0];
    assert_eq!(candidate.headers.len(), 2);
    assert_eq!(candidate.repeated_headers.len(), 2);
    assert_eq!(candidate.totals.len(), 2);
    assert_eq!(candidate.stored_cell_count, 12);
    assert_eq!(candidate.repeated_headers[0].sources[0].range, range("A4"));
    assert_eq!(candidate.repeated_headers[0].sources[1].range, range("A1"));
    let markdown = read_table(
        &workbook,
        "sheet:1",
        candidate.source.range,
        &MarkdownLimits::default(),
    )
    .unwrap();
    assert!(markdown.markdown.contains("항목 [A4]"));
    assert!(markdown.markdown.contains("30 [B6]"));
}

#[test]
fn titles_notes_conflicting_units_and_merges_have_original_sources() {
    let mut workbook = workbook(&[
        ("A1", text("사업 예산")),
        ("A2", text("단위: 원")),
        ("A3", text("항목")),
        ("B3", text("금액")),
        ("A4", text("A")),
        ("B4", number(10.0)),
        ("A5", text("합계")),
        ("B5", number(10.0)),
        ("A6", text("주: 잠정 예산")),
        ("B7", text("단위: 천원")),
    ]);
    workbook.sheets[0]
        .merges
        .push(MergedRange::new(range("A1:C1")));
    let result = suggest_tables(&workbook, &TableOptions::default()).unwrap();
    let candidate = &result.candidates[0];
    assert_eq!(candidate.titles.len(), 1);
    assert_eq!(candidate.titles[0].sources[0].range, range("A1"));
    assert_eq!(candidate.units.len(), 2);
    assert!(candidate.conflicting_units);
    assert_eq!(candidate.notes[0].sources[0].range, range("A6"));
    assert_eq!(candidate.merged_headers[0].range.range, range("A1:C1"));
    assert_eq!(candidate.merged_headers[0].anchor.range, range("A1"));
    assert!(workbook.sheets[0].cell("B1".parse().unwrap()).is_none());
    assert!(workbook.sheets[0].cell("C1".parse().unwrap()).is_none());
    let markdown = read_table(
        &workbook,
        "sheet:1",
        range("A1:C7"),
        &MarkdownLimits::default(),
    )
    .unwrap();
    assert!(markdown.markdown.contains("&#91;absent&#93; [B1]"));
    assert!(markdown.markdown.contains("&#91;absent&#93; [C1]"));
    assert_eq!(markdown.markdown.matches("사업 예산").count(), 1);
}

#[test]
fn ambiguous_blank_separator_splits_tentatively_and_blank_evidence_is_recoverable() {
    let workbook = workbook(&[
        ("A1", text("항목")),
        ("B1", text("금액")),
        ("A2", text("A")),
        ("B2", number(1.0)),
        ("A3", CellValue::Blank),
        ("A4", text("항목")),
        ("B4", text("금액")),
        ("A5", text("B")),
        ("B5", number(2.0)),
    ]);
    let result = suggest_tables(&workbook, &TableOptions::default()).unwrap();
    assert_eq!(result.candidates.len(), 2);
    assert_eq!(result.candidates[1].repeated_headers.len(), 2);
    assert_eq!(
        result.candidates[1].repeated_headers[0].sources[1].range,
        range("A1")
    );
    assert!(result.candidates.iter().all(|candidate| {
        candidate
            .uncertainty
            .iter()
            .any(|why| why.contains("spacers"))
    }));
    let markdown = read_table(
        &workbook,
        "sheet:1",
        range("A1:B5"),
        &MarkdownLimits::default(),
    )
    .unwrap();
    assert!(markdown.markdown.contains("&#91;explicit blank&#93; [A3]"));
    assert!(markdown.markdown.contains("&#91;absent&#93; [B3]"));
}

#[test]
fn markdown_distinguishes_empty_strings_lexical_numbers_and_formula_cache_states() {
    let mut workbook = workbook(&[
        ("A1", CellValue::Blank),
        ("A2", text("")),
        ("A3", number(123.0)),
    ]);
    workbook.sheets[0].cells[2].stored.raw_value = RawValue::Text("00123.00".into());
    for (address, cache) in [
        ("B1", CachedResult::missing()),
        ("B2", CachedResult::present_empty(Some(text("")))),
        (
            "B3",
            CachedResult {
                raw: RawValue::Text("0".into()),
                value: Some(number(0.0)),
                ..CachedResult::default()
            },
        ),
    ] {
        let mut cell = Cell::new(
            address.parse().unwrap(),
            StoredCell {
                storage_type: CellStorageType::Number,
                ..StoredCell::default()
            },
        );
        cell.formula = Some(Box::new(Formula {
            text: "SUM(Z1:Z2)".into(),
            cache,
            ..Formula::default()
        }));
        workbook.sheets[0].cells.push(cell);
    }
    workbook.sheets[0].cells.sort_by_key(|cell| cell.address);
    let markdown = read_table(
        &workbook,
        "sheet:1",
        range("A1:C3"),
        &MarkdownLimits::default(),
    )
    .unwrap();
    assert!(markdown.complete_for_requested_range);
    assert!(markdown.markdown.contains("&#91;explicit blank&#93; [A1]"));
    assert!(markdown.markdown.contains("&#91;empty string&#93; [A2]"));
    assert!(markdown.markdown.contains("00123.00 [A3]"));
    assert!(
        markdown
            .markdown
            .contains("saved: &#91;missing saved result&#93;")
    );
    assert!(
        markdown
            .markdown
            .contains("saved: &#91;present-empty saved result&#93; &#91;empty string&#93;")
    );
    assert!(
        markdown
            .markdown
            .contains("saved: 0; freshness: unknown [B3]")
    );
    assert_eq!(markdown.cell_sources.len(), 9);
}

#[test]
fn markdown_escapes_content_and_fails_with_original_source_for_each_budget() {
    let workbook = workbook(&[("A1", text("|<script>**\n"))]);
    let result = read_table(
        &workbook,
        "sheet:1",
        range("A1"),
        &MarkdownLimits::default(),
    )
    .unwrap();
    assert!(
        result
            .markdown
            .contains("&#124;&lt;script&gt;&#42;&#42;<br>")
    );
    for (requested, limits, expected_source) in [
        (
            range("A1:B1"),
            MarkdownLimits {
                max_columns: 1,
                ..MarkdownLimits::default()
            },
            range("A1:B1"),
        ),
        (
            range("A1:A2"),
            MarkdownLimits {
                max_rows: 1,
                ..MarkdownLimits::default()
            },
            range("A1:A2"),
        ),
        (
            range("A1"),
            MarkdownLimits {
                max_cell_bytes: 1,
                ..MarkdownLimits::default()
            },
            range("A1"),
        ),
        (
            range("A1"),
            MarkdownLimits {
                max_output_bytes: 1,
                ..MarkdownLimits::default()
            },
            range("A1"),
        ),
    ] {
        let error = read_table(&workbook, "sheet:1", requested, &limits).unwrap_err();
        assert!(error.to_string().contains("read"));
        match error {
            TableError::MarkdownBudget { evidence, .. } => {
                assert_eq!(evidence.range, expected_source);
                assert_eq!(evidence.file_hash, workbook.source.sha256);
            }
            other => panic!("unexpected error: {other}"),
        }
    }
}

#[test]
fn sparse_distant_cells_and_inference_budgets_never_produce_dense_data() {
    let workbook = workbook(&[
        ("A1", text("항목")),
        ("B1", text("금액")),
        ("A2", text("A")),
        ("B2", number(1.0)),
        ("XFD1048576", text("isolated")),
    ]);
    let result = suggest_tables(&workbook, &TableOptions::default()).unwrap();
    assert_eq!(result.candidates.len(), 1);
    assert_eq!(result.candidates[0].source.range, range("A1:B2"));
    for options in [
        TableOptions {
            max_scanned_cells: 4,
            ..TableOptions::default()
        },
        TableOptions {
            max_candidates: 0,
            ..TableOptions::default()
        },
        TableOptions {
            max_label_bytes: 1,
            ..TableOptions::default()
        },
        TableOptions {
            max_output_bytes: 1,
            ..TableOptions::default()
        },
    ] {
        assert!(matches!(
            suggest_tables(&workbook, &options),
            Err(TableError::InferenceBudget { .. })
        ));
    }
    let error = read_table(
        &workbook,
        "sheet:1",
        range("A1:XFD1048576"),
        &MarkdownLimits::default(),
    )
    .unwrap_err();
    assert!(matches!(error, TableError::MarkdownBudget { .. }));
}

#[test]
fn responses_remain_deterministic_and_extraction_status_is_independent() {
    let mut workbook = workbook(&[
        ("A1", text("항목")),
        ("B1", text("금액")),
        ("A2", text("A")),
        ("B2", number(1.0)),
    ]);
    workbook.extraction_status = ExtractionStatus::Partial;
    let first = suggest_tables(&workbook, &TableOptions::default()).unwrap();
    let second = suggest_tables(&workbook, &TableOptions::default()).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.extraction_status, ExtractionStatus::Partial);
    assert_eq!(
        read_table(
            &workbook,
            "sheet:1",
            range("A1:B2"),
            &MarkdownLimits::default()
        )
        .unwrap()
        .extraction_status,
        ExtractionStatus::Partial
    );
    assert!(matches!(
        suggest_tables(
            &workbook,
            &TableOptions {
                sheet_id: Some("missing".into()),
                ..TableOptions::default()
            }
        ),
        Err(TableError::UnknownSheet(_))
    ));
    assert!(matches!(
        read_table(
            &workbook,
            "missing",
            range("A1"),
            &MarkdownLimits::default()
        ),
        Err(TableError::UnknownSheet(_))
    ));
}

#[test]
fn literal_unit_suffixes_keep_headers_and_cross_separator_conflicts_inspectable() {
    let workbook = workbook(&[
        ("A1", text("예산")),
        ("A2", text("단위: 원")),
        ("A3", text("항목")),
        ("B3", text("금액(원)")),
        ("A4", text("A")),
        ("B4", number(1.0)),
        ("A6", text("항목")),
        ("B6", text("금액(원)")),
        ("A7", text("B")),
        ("B7", number(2.0)),
        ("B8", text("금액(천원)")),
    ]);
    let response = suggest_tables(&workbook, &TableOptions::default()).unwrap();
    assert_eq!(response.candidates.len(), 2);
    assert!(!response.candidates[0].conflicting_units);
    let later = &response.candidates[1];
    assert!(later.conflicting_units);
    assert_eq!(later.repeated_headers.len(), 2);
    assert!(later.units.iter().any(|unit| {
        unit.sources[0].range == range("A2")
            && unit
                .uncertainty
                .iter()
                .any(|why| why.contains("applicability"))
    }));
    assert!(
        later
            .units
            .iter()
            .any(|unit| unit.sources[0].range == range("B8"))
    );
    assert_eq!(
        workbook.sheets[0]
            .cell("B6".parse().unwrap())
            .unwrap()
            .stored
            .value,
        Some(text("금액(원)"))
    );
}

#[test]
fn unverified_and_unsupported_sheets_do_not_invent_absence() {
    let mut workbook = workbook(&[]);
    workbook.coverage.clear();
    assert!(matches!(
        read_table(
            &workbook,
            "sheet:1",
            range("A1:B2"),
            &MarkdownLimits::default()
        ),
        Err(TableError::UnverifiedCells { .. })
    ));
    workbook
        .coverage
        .push(FeatureCoverage::new("cells", CoverageStatus::Extracted));
    workbook.sheets[0]
        .diagnostics
        .push(untack_core::model::Diagnostic::new(
            "unsupported_sheet_type",
            untack_core::model::Severity::Warning,
            "chartsheet not extracted",
        ));
    assert!(matches!(
        read_table(
            &workbook,
            "sheet:1",
            range("A1:B2"),
            &MarkdownLimits::default()
        ),
        Err(TableError::UnverifiedCells { .. })
    ));
}

#[test]
fn fixed_synthetic_table_fixture_suggestions_resolve_to_original_evidence() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/synthetic/agent-tables.cell");
    let workbook =
        untack_core::extract::extract_path(path, &untack_core::limits::Limits::default()).unwrap();
    let response = suggest_tables(&workbook, &TableOptions::default()).unwrap();
    assert_eq!(response.candidates.len(), 4);
    let left_top = &response.candidates[0];
    assert_eq!(left_top.source.range, range("A1:C5"));
    assert_eq!(left_top.titles[0].sources[0].range, range("A1"));
    assert!(
        left_top
            .units
            .iter()
            .any(|unit| unit.sources[0].range == range("A2"))
    );
    let left_bottom = response
        .candidates
        .iter()
        .find(|candidate| candidate.source.range.start() == "A7".parse().unwrap())
        .unwrap();
    assert!(left_bottom.conflicting_units);
    assert!(left_bottom.contains_hidden_rows);
    assert!(
        left_bottom
            .notes
            .iter()
            .any(|note| note.sources[0].range == range("A10"))
    );
    assert!(
        left_bottom
            .units
            .iter()
            .any(|unit| unit.sources[0].range == range("A2"))
    );
    assert!(
        left_bottom
            .units
            .iter()
            .any(|unit| unit.sources[0].range == range("B11"))
    );
    assert_eq!(left_bottom.repeated_headers.len(), 3);
    for candidate in &response.candidates {
        let rows: std::collections::BTreeSet<_> = candidate
            .totals
            .iter()
            .map(|total| total.sources[0].range.start().row())
            .collect();
        let expected = if candidate.source.range.start().row() == 1 {
            5
        } else {
            9
        };
        assert_eq!(rows, std::collections::BTreeSet::from([expected]));
    }
    for candidate in &response.candidates {
        for item in candidate
            .headers
            .iter()
            .chain(&candidate.repeated_headers)
            .chain(&candidate.titles)
            .chain(&candidate.units)
            .chain(&candidate.notes)
            .chain(&candidate.totals)
        {
            for source in &item.sources {
                assert_eq!(source.file_hash, workbook.source.sha256);
                assert!(
                    workbook
                        .sheet_by_id(&source.sheet_id)
                        .unwrap()
                        .cell(source.range.start())
                        .is_some()
                );
            }
        }
    }
    let markdown = read_table(
        &workbook,
        &workbook.sheets[0].id,
        range("A1:G11"),
        &MarkdownLimits::default(),
    )
    .unwrap();
    assert!(markdown.markdown.contains("8 (hidden)"));
    assert!(markdown.markdown.contains("2000 [B8]"));
    assert!(markdown.markdown.contains("3 [F8]"));
    assert!(markdown.markdown.contains("&#91;absent&#93; [A6]"));
}

#[test]
fn merged_secondary_tier_requires_parent_coverage_and_preserves_evidence() {
    let mut book = workbook(&[
        ("A1", text("Period")),
        ("C1", text("Amount")),
        ("A2", text("Start")),
        ("B2", text("End")),
        ("A3", number(1.0)),
        ("B3", number(2.0)),
        ("C3", number(3.0)),
    ]);
    let without = suggest_tables(&book, &TableOptions::default()).unwrap();
    assert_eq!(without.candidates[0].headers.len(), 2);
    book.sheets[0].merges.push(MergedRange::new(range("A1:B1")));
    let original = serde_json::to_value(&book).unwrap();
    let result = suggest_tables(&book, &TableOptions::default()).unwrap();
    let labels: Vec<_> = result.candidates[0]
        .headers
        .iter()
        .map(|h| h.sources[0].range.to_string())
        .collect();
    assert_eq!(labels, ["A1", "C1", "A2", "B2"]);
    assert_eq!(
        result.candidates[0].headers[2].sources[1].range,
        range("A3")
    );
    assert_eq!(serde_json::to_value(&book).unwrap(), original);
    book.sheets[0].merges.clear();
    book.sheets[0].merges.push(MergedRange::new(range("C1:D1")));
    assert_eq!(
        suggest_tables(&book, &TableOptions::default())
            .unwrap()
            .candidates[0]
            .headers
            .len(),
        2
    );
}

#[test]
fn alternating_panels_require_adjacent_aligned_data_and_reject_context_rows() {
    let book = workbook(&[
        ("A1", text("Name")),
        ("B1", text("Count")),
        ("A2", text("Ada")),
        ("B2", number(2.0)),
        ("A3", text("Place")),
        ("B3", text("Distance")),
        ("A4", text("Seoul")),
        ("B4", number(3.0)),
        ("A5", text("Time")),
        ("B5", text("Rate")),
        ("A6", number(4.0)),
        ("B6", number(5.0)),
    ]);
    assert_eq!(
        suggest_tables(&book, &TableOptions::default())
            .unwrap()
            .candidates[0]
            .headers
            .len(),
        6
    );
    for replacement in [text("note: provisional"), text("total"), number(10.0)] {
        let mut changed = book.clone();
        changed.sheets[0]
            .cells
            .iter_mut()
            .find(|c| c.address == range("A3").start())
            .unwrap()
            .stored
            .value = Some(replacement);
        assert_eq!(
            suggest_tables(&changed, &TableOptions::default())
                .unwrap()
                .candidates[0]
                .headers
                .len(),
            2
        );
    }
    let mut all_text = book.clone();
    for cell in &mut all_text.sheets[0].cells {
        cell.stored.value = Some(text("text"));
    }
    assert!(
        suggest_tables(&all_text, &TableOptions::default())
            .unwrap()
            .candidates
            .is_empty()
    );
    let mut unaligned = book.clone();
    unaligned.sheets[0]
        .cells
        .iter_mut()
        .find(|c| c.address == range("B4").start())
        .unwrap()
        .address = range("C4").start();
    unaligned.sheets[0].cells.sort_by_key(|c| c.address);
    assert_eq!(
        suggest_tables(&unaligned, &TableOptions::default())
            .unwrap()
            .candidates[0]
            .headers
            .len(),
        2
    );
}

#[test]
fn preview_omits_empty_template_caches_without_changing_full_source() {
    let mut book = workbook(&[
        ("A1", text("Name")),
        ("B1", text("Value")),
        ("A2", text("Ada")),
        ("B2", number(0.0)),
        ("B3", text("")),
        ("B4", text("")),
    ]);
    for cell in book.sheets[0]
        .cells
        .iter_mut()
        .filter(|c| c.address.row() >= 3)
    {
        cell.formula = Some(Box::new(Formula {
            text: "IF(A3=\"\",\"\",1)".into(),
            cache: CachedResult {
                raw: RawValue::Empty,
                value: Some(text("")),
                ..CachedResult::default()
            },
            ..Formula::default()
        }));
    }
    let original = serde_json::to_value(&book).unwrap();
    let result = suggest_tables(&book, &TableOptions::default()).unwrap();
    let candidate = &result.candidates[0];
    assert_eq!(candidate.source.range, range("A1:B4"));
    assert_eq!(
        candidate.preview_range.as_ref().unwrap().range,
        range("A1:B2")
    );
    assert_eq!(candidate.preview_omitted_stored_cells, 2);
    assert_eq!(candidate.preview_omitted_formulas, 2);
    assert_eq!(candidate.stored_cell_count, 6);
    assert_eq!(serde_json::to_value(&book).unwrap(), original);
}

#[test]
fn table_candidates_keep_explicit_blank_counts_and_unsorted_note_order() {
    let mut book = workbook(&[
        ("A1", text("Name")),
        ("B1", text("Value")),
        ("A2", text("Ada")),
        ("B2", number(2.0)),
        ("C2", CellValue::Blank),
        ("A3", text("Note: inside first")),
        ("B3", CellValue::Blank),
        ("A4", text("Note: inside second")),
        ("B4", CellValue::Blank),
        ("A6", text("Note: nearby")),
    ]);
    for expected_notes in [["A3", "A4", "A6"], ["A6", "A4", "A3"]] {
        let result = suggest_tables(&book, &TableOptions::default()).unwrap();
        assert_eq!(result.candidates.len(), 1);
        let candidate = &result.candidates[0];
        assert_eq!(candidate.source.range, range("A1:B4"));
        assert_eq!(candidate.stored_cell_count, 8);
        assert_eq!(
            candidate.preview_range.as_ref().unwrap().range,
            range("A1:B4")
        );
        let notes: Vec<_> = candidate
            .notes
            .iter()
            .map(|note| note.sources[0].range.to_string())
            .collect();
        assert_eq!(notes, expected_notes);
        assert_eq!(result.sheet_contexts[0].unclassified_cell_count, 2);
        book.sheets[0].cells.reverse();
    }
}

#[test]
fn preview_closes_merge_chains_and_caps_work() {
    let mut book = workbook(&[
        ("A1", text("Name")),
        ("B1", text("Value")),
        ("A2", text("Ada")),
        ("B2", number(2.0)),
    ]);
    // The second merge expands the rectangle into the first on a later pass.
    book.sheets[0].merges = vec![
        MergedRange::new(range("C1:D1")),
        MergedRange::new(range("B2:C3")),
    ];
    let result = suggest_tables(&book, &TableOptions::default()).unwrap();
    assert_eq!(result.candidates[0].source.range, range("A1:B2"));
    assert_eq!(
        result.candidates[0].preview_range.as_ref().unwrap().range,
        range("A1:D3")
    );
    let options = TableOptions {
        max_scanned_cells: 4,
        ..TableOptions::default()
    };
    assert!(matches!(
        suggest_tables(&book, &options),
        Err(TableError::InferenceBudget { .. })
    ));
}

#[test]
fn successive_panels_can_change_width_when_each_has_aligned_data() {
    let book = workbook(&[
        ("A1", text("Name")),
        ("B1", text("Place")),
        ("C1", text("Value")),
        ("A2", text("Ada")),
        ("B2", text("Seoul")),
        ("C2", number(2.0)),
        ("A3", text("Date")),
        ("B3", text("Title")),
        ("A4", number(45355.0)),
        ("B4", text("Visit")),
    ]);
    assert_eq!(
        suggest_tables(&book, &TableOptions::default())
            .unwrap()
            .candidates[0]
            .headers
            .len(),
        5
    );
}

#[test]
fn structural_panels_require_repeated_pairs_or_merged_text_headers() {
    let book = workbook(&[
        ("A1", text("North")),
        ("B1", number(10.0)),
        ("A2", text("South")),
        ("B2", number(20.0)),
        ("A3", text("West")),
        ("B3", number(30.0)),
    ]);
    let result = suggest_tables(&book, &TableOptions::default()).unwrap();
    assert_eq!(result.candidates.len(), 1);
    assert_eq!(result.candidates[0].headers.len(), 3);
    for (index, header) in result.candidates[0].headers.iter().enumerate() {
        let row = index + 1;
        assert_eq!(header.sources[0].range, range(&format!("A{row}")));
        assert_eq!(header.sources[1].range, range(&format!("B{row}")));
    }
    // Two pairs and a context marker are not enough structural evidence.
    let short = workbook(&[
        ("A1", text("North")),
        ("B1", number(10.0)),
        ("A2", text("South")),
        ("B2", number(20.0)),
    ]);
    assert!(
        suggest_tables(&short, &TableOptions::default())
            .unwrap()
            .candidates
            .is_empty()
    );
    let notes = workbook(&[
        ("A1", text("Note: rate")),
        ("B1", number(10.0)),
        ("A2", text("South")),
        ("B2", number(20.0)),
        ("A3", text("West")),
        ("B3", number(30.0)),
    ]);
    assert!(
        suggest_tables(&notes, &TableOptions::default())
            .unwrap()
            .candidates
            .is_empty()
    );
    let mut glossary = workbook(&[
        ("A1", text("Term")),
        ("C1", text("Meaning")),
        ("A2", text("ABC")),
        ("B2", text("Expanded A")),
        ("C2", text("Description A")),
        ("A3", text("DEF")),
        ("B3", text("Expanded B")),
        ("C3", text("Description B")),
    ]);
    assert!(
        suggest_tables(&glossary, &TableOptions::default())
            .unwrap()
            .candidates
            .is_empty()
    );
    glossary.sheets[0]
        .merges
        .push(MergedRange::new(range("A1:B1")));
    let result = suggest_tables(&glossary, &TableOptions::default()).unwrap();
    assert_eq!(result.candidates.len(), 1);
    assert_eq!(result.candidates[0].headers.len(), 2);
    assert_eq!(result.candidates[0].merged_headers.len(), 1);
    assert!(
        result.candidates[0]
            .headers
            .iter()
            .all(|h| !h.uncertainty.is_empty())
    );
}
