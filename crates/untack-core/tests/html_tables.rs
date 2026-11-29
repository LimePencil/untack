use untack_core::{
    address::CellRange,
    model::{
        CachedResult, Cell, CellStyle, CellValue, ColumnMetadata, Comment, CoverageStatus,
        DetectedFormat, ExtractionStatus, ExtractorInfo, FeatureCoverage, FileHash, Formula,
        MergedRange, RawValue, RowMetadata, Sheet, SheetVisibility, SourceFile, StoredCell,
        Workbook,
    },
    tables::{HtmlTable, MarkdownLimits, TableError, read_table, read_table_html},
};

fn range(value: &str) -> CellRange {
    value.parse().unwrap()
}

fn workbook(cells: &[(&str, &str)], merges: &[&str]) -> Workbook {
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
        .map(|(address, text)| {
            Cell::new(
                address.parse().unwrap(),
                StoredCell {
                    raw_value: RawValue::from_present_text(*text),
                    value: Some(CellValue::String((*text).into())),
                    ..StoredCell::default()
                },
            )
        })
        .collect();
    sheet.cells.sort_by_key(|cell| cell.address);
    sheet.merges = merges
        .iter()
        .map(|value| MergedRange::new(range(value)))
        .collect();
    let mut coverage = FeatureCoverage::new("cells", CoverageStatus::Extracted);
    coverage.parts.push(sheet.part.clone());
    coverage.sheet_ids.push(sheet.id.clone());
    workbook.coverage.push(coverage);
    workbook.sheets.push(sheet);
    workbook
}

fn render(workbook: &Workbook, requested: &str) -> HtmlTable {
    read_table_html(
        workbook,
        &workbook.sheets[0].id,
        range(requested),
        &MarkdownLimits::default(),
    )
    .unwrap()
}

fn table_body(html: &str) -> &str {
    html.split_once("<tbody>")
        .unwrap()
        .1
        .split_once("</tbody>")
        .unwrap()
        .0
}

fn td_at(html: &str, address: &str) -> Option<String> {
    table_body(html)
        .split("<td ")
        .skip(1)
        .map(|fragment| fragment.split_once("</td>").unwrap().0.to_string())
        .find(|fragment| fragment.contains(&format!("data-address=\"{address}\"")))
}

#[test]
fn horizontal_vertical_and_rectangular_merges_keep_original_anchors_and_grid() {
    let workbook = workbook(
        &[
            ("A1", "horizontal"),
            ("A2", "vertical"),
            ("B2", "rectangle"),
            ("D4", "end"),
        ],
        &["A1:C1", "A2:A4", "B2:C3"],
    );
    let before = serde_json::to_value(&workbook).unwrap();
    let markdown_before = read_table(
        &workbook,
        "sheet:1",
        range("A1:D4"),
        &MarkdownLimits::default(),
    )
    .unwrap();
    let result = render(&workbook, "A1:D4");
    assert!(result.html.starts_with("<!doctype html>\n<html"));
    assert!(result.html.contains("<meta charset=\"utf-8\">"));
    assert!(result.html.ends_with("</body></html>\n"));
    assert_eq!(result.html.matches("<td ").count(), 9);
    assert!(
        td_at(&result.html, "A1")
            .unwrap()
            .contains("colspan=\"3\" rowspan=\"1\"")
    );
    assert!(
        td_at(&result.html, "A2")
            .unwrap()
            .contains("colspan=\"1\" rowspan=\"3\"")
    );
    assert!(
        td_at(&result.html, "B2")
            .unwrap()
            .contains("colspan=\"2\" rowspan=\"2\"")
    );
    for address in ["B1", "C1", "A3", "A4", "C2", "B3", "C3"] {
        assert!(td_at(&result.html, address).is_none(), "covered {address}");
    }
    for (row, expected) in [(1, 2), (2, 3), (3, 1), (4, 3)] {
        let row_html = table_body(&result.html)
            .split(&format!("<tr data-row=\"{row}\" "))
            .nth(1)
            .unwrap()
            .split("</tr>")
            .next()
            .unwrap();
        assert_eq!(row_html.matches("<td ").count(), expected);
        assert!(row_html.contains(&format!("<th scope=\"row\">{row}</th>")));
    }
    assert_eq!(result.cell_sources.len(), 16);
    assert_eq!(result.merges.len(), 3);
    assert_eq!(result.merges[1].anchor.range, range("A2"));
    assert_eq!(result.merges[1].range.range, range("A2:A4"));
    assert_eq!((result.merges[1].rowspan, result.merges[1].colspan), (3, 1));
    assert!(
        result
            .cell_sources
            .iter()
            .any(|source| source.range == range("A4"))
    );
    for source in &result.cell_sources {
        assert_eq!(source.file_hash, workbook.source.sha256);
        assert_eq!(source.sheet_id, "sheet:1");
    }
    assert_eq!(serde_json::to_value(&workbook).unwrap(), before);
    assert_eq!(
        read_table(
            &workbook,
            "sheet:1",
            range("A1:D4"),
            &MarkdownLimits::default()
        )
        .unwrap(),
        markdown_before
    );
    assert_eq!(render(&workbook, "A1:D4"), result);
}

#[test]
fn clipped_merges_reject_including_when_anchor_is_outside_the_requested_range() {
    let workbook = workbook(&[("A1", "original")], &["A1:C3"]);
    for requested in ["A1:B3", "B1:C3", "A2:C3", "B2"] {
        match read_table_html(
            &workbook,
            "sheet:1",
            range(requested),
            &MarkdownLimits::default(),
        )
        .unwrap_err()
        {
            TableError::PartialMerge {
                requested: source,
                merge,
            } => {
                assert_eq!(source.range, range(requested));
                assert_eq!(merge.range, range("A1:C3"));
                assert_eq!(merge.file_hash, workbook.source.sha256);
            }
            other => panic!("unexpected {other}"),
        }
    }
}

#[test]
fn duplicate_overlapping_and_non_original_anchor_merges_fail_explicitly() {
    for merges in [["A1:B2", "A1:B2"], ["A1:B2", "B2:C3"]] {
        let workbook = workbook(&[], &merges);
        assert!(matches!(
            read_table_html(
                &workbook,
                "sheet:1",
                range("A1:C3"),
                &MarkdownLimits::default()
            ),
            Err(TableError::OverlappingMerges { .. })
        ));
    }
    let mut workbook = workbook(&[], &["A1:C3"]);
    workbook.sheets[0].merges[0].anchor = "B2".parse().unwrap();
    assert!(matches!(
        read_table_html(
            &workbook,
            "sheet:1",
            range("A1:C3"),
            &MarkdownLimits::default()
        ),
        Err(TableError::InvalidMergeAnchor { .. })
    ));
}

#[test]
fn covered_original_records_are_retained_and_meaningful_records_are_visible() {
    let mut workbook = workbook(&[("B1", "covered-value"), ("C1", "")], &["A1:C1"]);
    let covered = &mut workbook.sheets[0].cells[0];
    covered.stored.source_text = Some("original text".into());
    covered.comments.push(Comment {
        author: Some("author".into()),
        text: "covered comment".into(),
        rich_text: None,
        source_part: "xl/comments1.xml".into(),
    });
    covered.style = Some(CellStyle {
        style_index: Some(2),
        ..CellStyle::default()
    });
    covered.formula = Some(Box::new(Formula {
        text: "1+2".into(),
        cache: CachedResult {
            raw: RawValue::Text("9".into()),
            value: Some(CellValue::Number(9.0)),
            ..CachedResult::default()
        },
        ..Formula::default()
    }));
    let result = render(&workbook, "A1:C1");
    assert_eq!(result.covered_cells.len(), 2);
    assert_eq!(result.presentation.rendered_merges, 1);
    assert_eq!(result.presentation.covered_stored_cells, 2);
    assert_eq!(result.presentation.original_formula_records, 1);
    assert_eq!(result.presentation.normalized_date_cells, 0);
    assert!(!result.presentation.formulas_evaluated);
    assert_eq!(result.covered_cells[0].cell, workbook.sheets[0].cells[0]);
    assert_eq!(result.covered_cells[0].source.range, range("B1"));
    assert_eq!(result.covered_cells[0].anchor.range, range("A1"));
    assert!(result.html.contains("Stored covered cell B1 (anchor A1)"));
    assert!(result.html.contains("covered comment"));
    assert!(result.html.contains("original text"));
    assert!(result.html.contains("&quot;raw_value&quot;"));
    let anchor = td_at(&result.html, "A1").unwrap();
    assert!(anchor.contains("[absent]"));
    assert!(!anchor.contains("covered-value"));
    assert!(td_at(&result.html, "B1").is_none());
    assert_eq!(result.cell_sources.len(), 3);
    let document = untack_core::tables::export_table_html_document(
        &workbook,
        "sheet:1",
        range("A1:C1"),
        &MarkdownLimits::default(),
        untack_core::tables::FormulaView::Evidence,
    )
    .unwrap();
    assert_eq!(document.presentation, result.presentation);
}

#[test]
fn blank_covered_records_remain_structured_and_unrelated_merges_are_not_expanded() {
    let mut workbook = workbook(&[("A1", "anchor")], &["A1:B1", "Z1:XFD1048576"]);
    workbook.sheets[0].cells.push(Cell::new(
        "B1".parse().unwrap(),
        StoredCell {
            value: Some(CellValue::Blank),
            ..StoredCell::default()
        },
    ));
    let result = render(&workbook, "A1:B1");
    assert_eq!(result.covered_cells.len(), 1);
    assert_eq!(result.merges.len(), 1);
    assert!(!result.html.contains("Stored evidence in covered cells"));
    // A huge intersecting merge fails before any walk outside the request.
    workbook.sheets[0].merges = vec![MergedRange::new(range("A1:XFD1048576"))];
    assert!(matches!(
        read_table_html(
            &workbook,
            "sheet:1",
            range("A1"),
            &MarkdownLimits::default()
        ),
        Err(TableError::PartialMerge { .. })
    ));
}

#[test]
fn untrusted_values_formula_text_sheet_names_and_attributes_are_escaped() {
    let payload = "<script>alert(\"x\")</script>&'\r\n<img src=x onerror=evil()>";
    let mut workbook = workbook(&[("A1", payload), ("B2", payload)], &["A2:B2"]);
    workbook.sheets[0].id = "sheet:\" onmouseover=\"evil<&'".into();
    workbook.sheets[0].name = "</title><script>name()</script>\"&'".into();
    workbook.sheets[0].cells[0].formula = Some(Box::new(Formula {
        text: payload.into(),
        ..Formula::default()
    }));
    let result = render(&workbook, "A1:B2");
    assert!(!result.html.contains("<script"));
    assert!(!result.html.contains("<img"));
    assert!(!result.html.contains("<iframe"));
    assert!(result.html.contains("&lt;script&gt;"));
    assert!(result.html.contains("&quot;x&quot;"));
    assert!(result.html.contains("&amp;&#39;&#13;\n"));
    assert!(
        result
            .html
            .contains("data-sheet-id=\"sheet:&quot; onmouseover=&quot;evil&lt;&amp;&#39;\"")
    );
    assert!(
        result
            .html
            .contains("&lt;/title&gt;&lt;script&gt;name()&lt;/script&gt;&quot;&amp;&#39;")
    );
    assert!(!result.html.contains("<style"));
    assert!(!result.html.contains("style="));
    assert!(result.html.contains("<pre><span class=\"value\">"));
    assert!(!result.html.contains("<link"));
    assert!(!result.html.contains("<script"));
    assert_eq!(
        result.covered_cells[0].cell.stored.value,
        Some(CellValue::String(payload.into()))
    );
}

#[test]
fn hidden_sheets_rows_and_columns_are_included_and_labeled() {
    let mut workbook = workbook(
        &[
            ("A1", "hidden-anchor"),
            ("B1", "hidden-covered"),
            ("B2", "visible-value"),
        ],
        &["A1:B1"],
    );
    workbook.sheets[0].visibility = SheetVisibility::VeryHidden;
    workbook.sheets[0].rows.push(RowMetadata {
        row: 1,
        hidden: true,
        ..RowMetadata::default()
    });
    workbook.sheets[0].columns.push(ColumnMetadata {
        first: 2,
        last: 2,
        hidden: true,
        ..ColumnMetadata::default()
    });
    let result = render(&workbook, "A1:B2");
    assert_eq!(result.sheet_visibility, SheetVisibility::VeryHidden);
    assert!(result.includes_hidden_sheets_rows_columns);
    assert!(result.html.contains("Sheet visibility: very hidden"));
    assert!(result.html.contains("B (hidden column)"));
    assert!(result.html.contains("1 (hidden row)"));
    assert!(result.html.contains("hidden-covered"));
    assert!(
        td_at(&result.html, "B2")
            .unwrap()
            .contains("data-column-hidden=\"true\"")
    );
    assert!(result.covered_cells[0].row_hidden);
    assert!(result.covered_cells[0].column_hidden);
}

#[test]
fn formula_cache_presence_and_original_numeric_lexical_values_never_recalculate() {
    let mut workbook = workbook(&[("A1", ""), ("A2", ""), ("A3", "")], &[]);
    for cell in &mut workbook.sheets[0].cells {
        cell.formula = Some(Box::new(Formula {
            text: "1+2".into(),
            ..Formula::default()
        }));
    }
    workbook.sheets[0].cells[1].formula.as_mut().unwrap().cache =
        CachedResult::present_empty(Some(CellValue::String(String::new())));
    workbook.sheets[0].cells[2].formula.as_mut().unwrap().cache = CachedResult {
        raw: RawValue::Text("0009.00".into()),
        value: Some(CellValue::Number(9.0)),
        ..CachedResult::default()
    };
    let result = render(&workbook, "A1:A3");
    assert!(
        td_at(&result.html, "A1")
            .unwrap()
            .contains("formula: 1+2; saved: [missing saved result]; freshness: unknown")
    );
    assert!(
        td_at(&result.html, "A2")
            .unwrap()
            .contains("[present-empty saved result] [empty string]")
    );
    assert!(
        td_at(&result.html, "A3")
            .unwrap()
            .contains("saved: 0009.00; freshness: unknown")
    );
}

#[test]
fn encoded_json_newline_budget_is_exact_and_every_budget_error_keeps_its_source() {
    let workbook = workbook(&[("A1", "\"<&한글\n"), ("B1", "covered")], &["A1:B1"]);
    let baseline = render(&workbook, "A1:B1");
    let exact = serde_json::to_vec(&baseline).unwrap().len() + 1;
    let limits = MarkdownLimits {
        max_output_bytes: exact,
        ..MarkdownLimits::default()
    };
    assert_eq!(
        read_table_html(&workbook, "sheet:1", range("A1:B1"), &limits).unwrap(),
        baseline
    );
    let too_small = MarkdownLimits {
        max_output_bytes: exact - 1,
        ..limits
    };
    match read_table_html(&workbook, "sheet:1", range("A1:B1"), &too_small).unwrap_err() {
        TableError::HtmlBudget {
            resource,
            actual,
            limit,
            evidence,
        } => {
            assert_eq!(resource, "serialized response bytes");
            assert_eq!((actual, limit), (exact, exact - 1));
            assert_eq!(evidence.range, range("A1:B1"));
        }
        other => panic!("unexpected {other}"),
    }
    for (limits, expected_range) in [
        (
            MarkdownLimits {
                max_rows: 0,
                ..MarkdownLimits::default()
            },
            "A1:B1",
        ),
        (
            MarkdownLimits {
                max_columns: 1,
                ..MarkdownLimits::default()
            },
            "A1:B1",
        ),
        (
            MarkdownLimits {
                max_cell_bytes: 1,
                ..MarkdownLimits::default()
            },
            "A1",
        ),
        (
            MarkdownLimits {
                max_output_bytes: 1,
                ..MarkdownLimits::default()
            },
            "A1:B1",
        ),
    ] {
        match read_table_html(&workbook, "sheet:1", range("A1:B1"), &limits).unwrap_err() {
            TableError::HtmlBudget { evidence, .. } => {
                assert_eq!(evidence.range, range(expected_range));
                assert_eq!(evidence.file_hash, workbook.source.sha256);
            }
            other => panic!("unexpected {other}"),
        }
    }
}

#[test]
fn oversized_original_covered_metadata_fails_before_supplemental_projection() {
    let mut workbook = workbook(&[("B1", "covered")], &["A1:B1"]);
    workbook.sheets[0].cells[0].comments.push(Comment {
        author: None,
        text: "x".repeat(100_000),
        rich_text: None,
        source_part: "comments.xml".into(),
    });
    match read_table_html(
        &workbook,
        "sheet:1",
        range("A1:B1"),
        &MarkdownLimits::default(),
    )
    .unwrap_err()
    {
        TableError::HtmlBudget {
            resource, evidence, ..
        } => {
            assert_eq!(resource, "covered cell bytes");
            assert_eq!(evidence.range, range("B1"));
        }
        other => panic!("unexpected {other}"),
    }
}

#[test]
fn encoded_source_lower_bound_rejects_huge_merges_before_occupancy_allocation() {
    let workbook = workbook(&[], &["A1:SF1000"]);
    let limits = MarkdownLimits {
        max_rows: 1000,
        max_columns: 500,
        max_output_bytes: 8 * 1024 * 1024,
        ..MarkdownLimits::default()
    };
    match read_table_html(&workbook, "sheet:1", range("A1:SF1000"), &limits).unwrap_err() {
        TableError::HtmlBudget {
            resource,
            actual,
            limit,
            evidence,
        } => {
            assert_eq!(resource, "cell source bytes");
            assert!(actual > limit);
            assert_eq!(evidence.range, range("A1:SF1000"));
        }
        other => panic!("unexpected {other}"),
    }
}

#[test]
fn unverified_cells_are_not_invented_and_partial_workbook_status_is_retained() {
    let mut workbook = workbook(&[], &[]);
    workbook.extraction_status = ExtractionStatus::Partial;
    assert_eq!(
        render(&workbook, "A1").extraction_status,
        ExtractionStatus::Partial
    );
    workbook.coverage.clear();
    assert!(matches!(
        read_table_html(
            &workbook,
            "sheet:1",
            range("A1"),
            &MarkdownLimits::default()
        ),
        Err(TableError::UnverifiedCells { .. })
    ));
    assert!(matches!(
        read_table_html(
            &workbook,
            "missing",
            range("A1"),
            &MarkdownLimits::default()
        ),
        Err(TableError::UnknownSheet(_))
    ));
}

#[test]
fn direct_document_limits_count_utf8_without_unused_envelope_metadata() {
    use untack_core::tables::{FormulaView, export_table_document, export_table_html_document};
    let book = workbook(&[("A1", "한글 & <표>"), ("B2", "따옴표 \" 값")], &["A1:B1"]);
    for html in [false, true] {
        let export = if html {
            export_table_html_document
        } else {
            export_table_document
        };
        let baseline = export(
            &book,
            "sheet:1",
            range("A1:B2"),
            &MarkdownLimits::default(),
            FormulaView::Evidence,
        )
        .unwrap();
        let limits = MarkdownLimits {
            max_output_bytes: baseline.document.len(),
            ..MarkdownLimits::default()
        };
        let exact = export(
            &book,
            "sheet:1",
            range("A1:B2"),
            &limits,
            FormulaView::Evidence,
        )
        .unwrap();
        assert_eq!(exact.document, baseline.document);
        let strict = if html {
            read_table_html(&book, "sheet:1", range("A1:B2"), &limits).map(|_| ())
        } else {
            read_table(&book, "sheet:1", range("A1:B2"), &limits).map(|_| ())
        };
        assert!(strict.is_err());
        let short = MarkdownLimits {
            max_output_bytes: limits.max_output_bytes - 1,
            ..limits
        };
        assert!(
            export(
                &book,
                "sheet:1",
                range("A1:B2"),
                &short,
                FormulaView::Evidence
            )
            .is_err()
        );
    }
}

#[test]
fn document_merge_sweep_preserves_covered_evidence_and_rejects_overlaps() {
    use untack_core::tables::{FormulaView, export_table_html_document};
    // Adjacent row intervals exercise removing an old interval before inserting
    // a new one with the same start column. Stored covered records stay ordered.
    let book = workbook(
        &[
            ("A1", "anchor"),
            ("B1", "covered"),
            ("C1", ""),
            ("B3", "한글"),
        ],
        &["A1:C2", "A3:C4", "D1:E4"],
    );
    let limits = MarkdownLimits::default();
    let envelope = read_table_html(&book, "sheet:1", range("A1:E4"), &limits).unwrap();
    let document = export_table_html_document(
        &book,
        "sheet:1",
        range("A1:E4"),
        &limits,
        FormulaView::Evidence,
    )
    .unwrap();
    assert_eq!(document.document, envelope.html);
    assert_eq!(document.presentation, envelope.presentation);
    assert_eq!(document.presentation.covered_stored_cells, 3);
    let overlapping = workbook(&[], &["A1:C3", "B2:D4"]);
    assert!(matches!(
        export_table_html_document(
            &overlapping,
            "sheet:1",
            range("A1:D4"),
            &limits,
            FormulaView::Evidence
        ),
        Err(TableError::OverlappingMerges { .. })
    ));
}

#[test]
fn document_large_empty_merge_is_sparse_and_still_budgeted() {
    use untack_core::tables::{FormulaView, export_table_html_document};
    let book = workbook(
        &[("A1", "anchor"), ("ALL65534", "covered tail")],
        &["A1:ALL65534"],
    );
    let limits = MarkdownLimits {
        max_rows: 65534,
        max_columns: 1000,
        max_output_bytes: 128 * 1024,
        ..MarkdownLimits::default()
    };
    assert!(matches!(
        export_table_html_document(
            &book,
            "sheet:1",
            range("A1:ALL65534"),
            &limits,
            FormulaView::Evidence
        ),
        Err(TableError::HtmlBudget {
            resource: "output bytes",
            ..
        })
    ));
}
