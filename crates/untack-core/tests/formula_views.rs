use std::path::PathBuf;
use untack_core::{
    address::CellRange,
    extract::extract_path,
    limits::Limits,
    model::{
        CacheFreshness, CachedResult, Cell, CellValue, CoverageStatus, DetectedFormat,
        ExtractorInfo, FeatureCoverage, FileHash, Formula, MergedRange, RawValue, Sheet,
        SourceFile, StoredCell, Workbook,
    },
    tables::{
        FormulaView, HtmlTable, MarkdownLimits, MarkdownTable, TableError, read_table,
        read_table_html, read_table_html_with_formula_view, read_table_with_formula_view,
    },
};

fn range(text: &str) -> CellRange {
    text.parse().unwrap()
}

fn workbook(caches: Vec<CachedResult>) -> Workbook {
    let mut workbook = Workbook::new(
        SourceFile {
            sha256: FileHash::parse(&"ab".repeat(32)).unwrap(),
            size_bytes: 10,
            file_name: None,
        },
        DetectedFormat::OoxmlSpreadsheet,
        ExtractorInfo {
            name: "saved-values-test".into(),
            version: "test".into(),
            backend: "author-known".into(),
            backend_version: "test".into(),
        },
    );
    let mut sheet = Sheet::new("sheet:1", "Saved values", 0, "xl/worksheets/sheet1.xml");
    for (index, cache) in caches.into_iter().enumerate() {
        let mut cell = Cell::new(
            format!("A{}", index + 1).parse().unwrap(),
            StoredCell::default(),
        );
        cell.formula = Some(Box::new(Formula {
            text: "1+1".into(),
            cache,
            ..Formula::default()
        }));
        sheet.cells.push(cell);
    }
    workbook.sheets.push(sheet);
    workbook
        .coverage
        .push(FeatureCoverage::new("cells", CoverageStatus::Extracted));
    workbook
}

fn cache(raw: &str, value: CellValue) -> CachedResult {
    CachedResult {
        raw: RawValue::from_present_text(raw),
        value: Some(value),
        ..CachedResult::default()
    }
}

fn render(workbook: &Workbook, requested: &str) -> (MarkdownTable, HtmlTable) {
    let limits = MarkdownLimits::default();
    (
        read_table_with_formula_view(
            workbook,
            "sheet:1",
            range(requested),
            &limits,
            FormulaView::SavedValues,
        )
        .unwrap(),
        read_table_html_with_formula_view(
            workbook,
            "sheet:1",
            range(requested),
            &limits,
            FormulaView::SavedValues,
        )
        .unwrap(),
    )
}

fn html_cell<'a>(document: &'a str, address: &str) -> &'a str {
    document
        .split_once(&format!("data-address=\"{address}\""))
        .unwrap()
        .1
        .split_once("</td>")
        .unwrap()
        .0
}

fn value_text(document: &str, address: &str, html: bool) -> String {
    let encoded = if html {
        html_cell(document, address)
            .split_once("<span class=\"value\">")
            .unwrap()
            .1
            .split_once("</span>")
            .unwrap()
            .0
    } else {
        let row = range(address).start().row();
        document
            .lines()
            .find_map(|line| line.strip_prefix(&format!("| {row} | ")))
            .unwrap()
            .strip_suffix(&format!(" [{address}] |"))
            .unwrap()
    };
    quick_xml::escape::unescape(encoded).unwrap().into_owned()
}

fn original_formula(document: &str, address: &str, html: bool) -> Formula {
    let encoded = if html {
        let cell = html_cell(document, address);
        assert!(cell.contains("<details class=\"formula-evidence\">"));
        assert!(!cell.contains("<details open"));
        cell.split_once("<details class=\"formula-evidence\">")
            .unwrap()
            .1
            .split_once("<pre>")
            .unwrap()
            .1
            .split_once("</pre>")
            .unwrap()
            .0
    } else {
        let note = document
            .split_once(&format!("Formula [{address}] — Source: "))
            .unwrap()
            .1;
        assert!(note.starts_with("sha256:"));
        assert!(note.lines().next().unwrap().ends_with(address));
        note.split_once("\n\n").unwrap().1.lines().next().unwrap()
    };
    serde_json::from_str(&quick_xml::escape::unescape(encoded).unwrap()).unwrap()
}

#[test]
fn saved_results_preserve_numeric_lexical_values_and_distinguish_cache_states() {
    let workbook = workbook(vec![
        cache("0", CellValue::Number(0.0)),
        cache(
            "9007199254740993.00",
            CellValue::Number(9_007_199_254_740_992.0),
        ),
        cache("01.2300e+02", CellValue::Number(123.0)),
        CachedResult::missing(),
        CachedResult::present_empty(None),
        CachedResult::present_empty(Some(CellValue::String(String::new()))),
        cache("1", CellValue::Boolean(true)),
        cache("0", CellValue::Boolean(false)),
        cache("hello", CellValue::String("hello".into())),
        cache("#DIV/0!", CellValue::Error("#DIV/0!".into())),
        cache("123", CellValue::Error("123".into())),
        cache(
            "[missing saved result]",
            CellValue::String("[missing saved result]".into()),
        ),
        cache(
            "opaque",
            CellValue::Unsupported {
                storage_type: Some("other".into()),
                raw: Some("opaque".into()),
            },
        ),
        CachedResult {
            raw: RawValue::Text("uninterpreted".into()),
            ..CachedResult::default()
        },
    ]);
    let before = workbook.clone();
    let (markdown, html) = render(&workbook, "A1:A14");
    for (is_html, document) in [(false, &markdown.markdown), (true, &html.html)] {
        assert!(document.contains("Formula view: saved values"));
        assert!(document.contains("freshness is unknown unless independently verified"));
        assert!(document.contains("No formulas are evaluated"));
        for (index, expected) in [
            "0",
            "9007199254740993.00",
            "01.2300e+02",
            "[missing saved result]",
            "[present-empty saved result] [present-empty scalar]",
            "[present-empty saved result] [empty string]",
            "true",
            "false",
            "hello",
            "[saved error] #DIV/0!",
            "[saved error] 123",
            "text: \"[missing saved result]\"",
            "[unsupported scalar] opaque",
            "[uninterpreted scalar] uninterpreted",
        ]
        .into_iter()
        .enumerate()
        {
            let address = format!("A{}", index + 1);
            assert_eq!(value_text(document, &address, is_html), expected);
            assert_eq!(
                original_formula(document, &address, is_html),
                **workbook.sheets[0].cells[index].formula.as_ref().unwrap(),
            );
        }
    }
    assert_eq!(workbook, before);
    assert_eq!(markdown.formula_view, FormulaView::SavedValues);
    assert_eq!(html.formula_view, FormulaView::SavedValues);
    assert_eq!(
        serde_json::to_value(&html).unwrap()["formula_view"],
        "saved_values"
    );
}

#[test]
fn default_evidence_view_preserves_envelope_shape_and_legacy_deserialization() {
    let workbook = workbook(vec![cache("0", CellValue::Number(0.0))]);
    let limits = MarkdownLimits::default();
    let markdown = read_table(&workbook, "sheet:1", range("A1"), &limits).unwrap();
    let html = read_table_html(&workbook, "sheet:1", range("A1"), &limits).unwrap();
    assert_eq!(
        markdown,
        read_table_with_formula_view(
            &workbook,
            "sheet:1",
            range("A1"),
            &limits,
            FormulaView::Evidence
        )
        .unwrap()
    );
    assert_eq!(
        html,
        read_table_html_with_formula_view(
            &workbook,
            "sheet:1",
            range("A1"),
            &limits,
            FormulaView::Evidence
        )
        .unwrap()
    );
    assert!(!markdown.markdown.contains("Formula view:"));
    assert!(!html.html.contains("formula-evidence"));
    let encoded_markdown = serde_json::to_value(&markdown).unwrap();
    let encoded_html = serde_json::to_value(&html).unwrap();
    assert!(encoded_markdown.get("formula_view").is_none());
    assert!(encoded_html.get("formula_view").is_none());
    assert_eq!(
        serde_json::from_value::<MarkdownTable>(encoded_markdown).unwrap(),
        markdown
    );
    assert_eq!(
        serde_json::from_value::<HtmlTable>(encoded_html).unwrap(),
        html
    );
}

#[test]
fn default_evidence_view_distinguishes_saved_errors_from_saved_text() {
    let workbook = workbook(vec![
        cache("#N/A", CellValue::Error("#N/A".into())),
        cache("#N/A", CellValue::String("#N/A".into())),
        CachedResult::missing(),
        CachedResult::present_empty(Some(CellValue::Error(String::new()))),
        CachedResult::present_empty(Some(CellValue::String(String::new()))),
        cache(
            "[saved error] #N/A",
            CellValue::String("[saved error] #N/A".into()),
        ),
        CachedResult {
            raw: RawValue::Text("uninterpreted".into()),
            ..CachedResult::default()
        },
    ]);
    let limits = MarkdownLimits::default();
    let markdown = read_table(&workbook, "sheet:1", range("A1:A7"), &limits).unwrap();
    let html = read_table_html(&workbook, "sheet:1", range("A1:A7"), &limits).unwrap();

    let rendered = [(false, &markdown.markdown), (true, &html.html)].map(|(is_html, document)| {
        std::array::from_fn(|index| value_text(document, &format!("A{}", index + 1), is_html))
    });
    let expected = [
        "[saved error] #N/A",
        "#N/A",
        "[missing saved result]",
        "[present-empty saved result] [saved error] ",
        "[present-empty saved result] [empty string]",
        r#"text: "[saved error] #N/A""#,
        "[uninterpreted scalar] uninterpreted",
    ]
    .map(|result| format!("formula: 1+1; saved: {result}; freshness: unknown"));
    assert_eq!(rendered, [expected.clone(), expected]);
}

#[test]
fn shared_and_array_formula_records_remain_exact_without_inventing_expressions() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/synthetic/cell-semantics.cell");
    let workbook = extract_path(fixture, &Limits::default()).unwrap();
    let before = workbook.clone();
    let (markdown, html) = render(&workbook, "B1:D3");
    for address in ["B1", "B2", "B3", "C1", "C2", "C3", "D1"] {
        let formula = workbook.sheets[0]
            .cell(address.parse().unwrap())
            .unwrap()
            .formula
            .as_ref()
            .unwrap();
        assert_eq!(
            original_formula(&markdown.markdown, address, false),
            **formula
        );
        assert_eq!(original_formula(&html.html, address, true), **formula);
    }
    assert_eq!(value_text(&html.html, "B1", true), "[missing saved result]");
    assert_eq!(value_text(&html.html, "C2", true), "1");
    assert_eq!(original_formula(&html.html, "C2", true).text, "");
    assert_eq!(workbook, before);
}

#[test]
fn escaped_original_records_and_recorded_freshness_survive_both_views() {
    let mut workbook = workbook(vec![cache(
        "[</pre><script>\"&|]",
        CellValue::String("[</pre><script>\"&|]".into()),
    )]);
    let formula = workbook.sheets[0].cells[0].formula.as_mut().unwrap();
    formula.text = "</pre><img src=x>\n`|&\"".into();
    formula.type_attribute = Some("<custom>\"&".into());
    formula
        .attributes
        .insert("unusual".into(), "</pre><script>\n".into());
    formula.cache.freshness = CacheFreshness::IndependentlyVerified;
    let before = workbook.clone();
    let (markdown, html) = render(&workbook, "A1");
    for (is_html, document) in [(false, &markdown.markdown), (true, &html.html)] {
        assert!(!document.contains("<script>"));
        assert!(!document.contains("<img src=x>"));
        let preserved = original_formula(document, "A1", is_html);
        assert_eq!(
            preserved,
            **workbook.sheets[0].cells[0].formula.as_ref().unwrap()
        );
        assert_eq!(
            preserved.cache.freshness,
            CacheFreshness::IndependentlyVerified
        );
    }
    assert_eq!(workbook, before);
}

#[test]
fn merged_covered_formula_records_and_non_formula_cells_are_unchanged() {
    let mut workbook = workbook(vec![
        cache("7", CellValue::Number(7.0)),
        CachedResult::missing(),
    ]);
    workbook.sheets[0].cells[1].address = "B1".parse().unwrap();
    workbook.sheets[0].cells.push(Cell::new(
        "C1".parse().unwrap(),
        StoredCell {
            value: Some(CellValue::String("ordinary".into())),
            ..StoredCell::default()
        },
    ));
    workbook.sheets[0]
        .merges
        .push(MergedRange::new(range("A1:B1")));
    let (_, html) = render(&workbook, "A1:C1");
    assert!(html_cell(&html.html, "A1").contains("colspan=\"2\""));
    assert_eq!(value_text(&html.html, "A1", true), "7");
    assert_eq!(value_text(&html.html, "C1", true), "ordinary");
    assert_eq!(html.html.matches("class=\"formula-evidence\"").count(), 1);
    assert_eq!(html.covered_cells.len(), 1);
    assert_eq!(html.covered_cells[0].cell, workbook.sheets[0].cells[1]);
    assert_eq!(html.cell_sources.len(), 3);
}

#[test]
fn saved_values_bound_all_formula_metadata_and_exact_response_bytes() {
    let mut workbook = workbook(vec![cache("0", CellValue::Number(0.0))]);
    workbook.sheets[0].cells[0]
        .formula
        .as_mut()
        .unwrap()
        .attributes
        .insert("proof".into(), "<&\"".into());
    for html in [false, true] {
        let render = |limits: &MarkdownLimits| -> Result<Vec<u8>, TableError> {
            if html {
                Ok(serde_json::to_vec(&read_table_html_with_formula_view(
                    &workbook,
                    "sheet:1",
                    range("A1"),
                    limits,
                    FormulaView::SavedValues,
                )?)
                .unwrap())
            } else {
                Ok(serde_json::to_vec(&read_table_with_formula_view(
                    &workbook,
                    "sheet:1",
                    range("A1"),
                    limits,
                    FormulaView::SavedValues,
                )?)
                .unwrap())
            }
        };
        let baseline = render(&MarkdownLimits::default()).unwrap();
        let cell_bytes = serde_json::to_vec(workbook.sheets[0].cells[0].formula.as_ref().unwrap())
            .unwrap()
            .len()
            + 1;
        assert_eq!(
            render(&MarkdownLimits {
                max_cell_bytes: cell_bytes,
                max_output_bytes: baseline.len() + 1,
                ..MarkdownLimits::default()
            })
            .unwrap(),
            baseline
        );
        for limits in [
            MarkdownLimits {
                max_cell_bytes: cell_bytes - 1,
                ..MarkdownLimits::default()
            },
            MarkdownLimits {
                max_output_bytes: baseline.len(),
                ..MarkdownLimits::default()
            },
        ] {
            match render(&limits).unwrap_err() {
                TableError::HtmlBudget { evidence, .. } if html => {
                    assert_eq!(evidence.range, range("A1"))
                }
                TableError::MarkdownBudget { evidence, .. } if !html => {
                    assert_eq!(evidence.range, range("A1"))
                }
                other => panic!("unexpected {other}"),
            }
        }
    }
    workbook.sheets[0].cells[0]
        .formula
        .as_mut()
        .unwrap()
        .attributes
        .insert("large".into(), "x".repeat(20_000));
    for error in [
        read_table_with_formula_view(
            &workbook,
            "sheet:1",
            range("A1"),
            &MarkdownLimits::default(),
            FormulaView::SavedValues,
        )
        .unwrap_err(),
        read_table_html_with_formula_view(
            &workbook,
            "sheet:1",
            range("A1"),
            &MarkdownLimits::default(),
            FormulaView::SavedValues,
        )
        .unwrap_err(),
    ] {
        match error {
            TableError::MarkdownBudget {
                resource, evidence, ..
            }
            | TableError::HtmlBudget {
                resource, evidence, ..
            } => {
                assert_eq!(resource, "formula bytes");
                assert_eq!(evidence.range, range("A1"));
            }
            other => panic!("unexpected {other}"),
        }
    }
}

#[test]
fn date_display_preserves_formula_states_and_original_model() {
    use untack_core::model::{CellStyle, DateSystem, NumberFormatOrigin};
    let mut book = workbook(vec![
        cache("17760", CellValue::Number(17760.0)),
        cache("0", CellValue::Number(0.0)),
        CachedResult::missing(),
        cache("42663", CellValue::Error("42663".into())),
        CachedResult::present_empty(Some(CellValue::Number(17760.0))),
    ]);
    book.date_system = DateSystem::Excel1900;
    for cell in &mut book.sheets[0].cells {
        cell.style = Some(CellStyle {
            number_format_id: Some(14),
            number_format_origin: NumberFormatOrigin::BuiltIn,
            ..Default::default()
        });
    }
    let original = serde_json::to_string(&book).unwrap();
    for view in [FormulaView::Evidence, FormulaView::SavedValues] {
        let md = read_table_with_formula_view(
            &book,
            "sheet:1",
            range("A1:A5"),
            &MarkdownLimits::default(),
            view,
        )
        .unwrap();
        let html = read_table_html_with_formula_view(
            &book,
            "sheet:1",
            range("A1:A5"),
            &MarkdownLimits::default(),
            view,
        )
        .unwrap();
        assert_eq!(md.presentation.normalized_date_cells, 1);
        assert_eq!(html.presentation.normalized_date_cells, 1);
        assert_eq!(md.presentation.original_formula_records, 5);
        assert_eq!(html.presentation.original_formula_records, 5);
        assert!(!html.presentation.formulas_evaluated);
        assert!(md.markdown.contains("1948-08-15"));
        assert!(md.markdown.contains("serial: 17760; Excel 1900"));
        assert!(html.html.contains("<summary>Date details</summary>"));
        assert!(!html.html.contains("2016-10-20"));
        assert_eq!(html.html.matches("class=\"date-evidence\"").count(), 1);
        assert!(html.html.contains("[missing saved result]"));
        assert!(html.html.contains("[present-empty saved result]"));
        if view == FormulaView::SavedValues {
            assert_eq!(value_text(&html.html, "A1", true), "1948-08-15");
            assert_eq!(value_text(&html.html, "A2", true), "0");
            assert!(html.html.contains("class=\"formula-evidence\""));
        }
    }
    assert_eq!(serde_json::to_string(&book).unwrap(), original);
}

#[test]
fn date_display_budgets_include_serial_evidence() {
    use untack_core::model::{CellStyle, DateSystem, NumberFormatOrigin};
    let mut book = workbook(vec![cache("42663.5", CellValue::Number(42663.5))]);
    book.date_system = DateSystem::Excel1900;
    book.sheets[0].cells[0].style = Some(CellStyle {
        number_format_id: Some(22),
        number_format_origin: NumberFormatOrigin::BuiltIn,
        ..Default::default()
    });
    for view in [FormulaView::Evidence, FormulaView::SavedValues] {
        for html in [false, true] {
            let render = |limits: &MarkdownLimits| -> Result<Vec<u8>, TableError> {
                if html {
                    Ok(serde_json::to_vec(&read_table_html_with_formula_view(
                        &book,
                        "sheet:1",
                        range("A1"),
                        limits,
                        view,
                    )?)
                    .unwrap())
                } else {
                    Ok(serde_json::to_vec(&read_table_with_formula_view(
                        &book,
                        "sheet:1",
                        range("A1"),
                        limits,
                        view,
                    )?)
                    .unwrap())
                }
            };
            let baseline = render(&MarkdownLimits::default()).unwrap();
            let exact = MarkdownLimits {
                max_output_bytes: baseline.len() + 1,
                ..Default::default()
            };
            assert_eq!(render(&exact).unwrap(), baseline);
            assert!(
                render(&MarkdownLimits {
                    max_output_bytes: baseline.len(),
                    ..Default::default()
                })
                .is_err()
            );
            // Find the exact per-cell boundary and ensure neither format truncates.
            let min = (1..4096)
                .find(|&max_cell_bytes| {
                    render(&MarkdownLimits {
                        max_cell_bytes,
                        ..Default::default()
                    })
                    .is_ok()
                })
                .unwrap();
            assert!(min > "2016-10-20T12:00:00".len());
            assert_eq!(
                render(&MarkdownLimits {
                    max_cell_bytes: min,
                    ..Default::default()
                })
                .unwrap(),
                baseline
            );
            assert!(
                render(&MarkdownLimits {
                    max_cell_bytes: min - 1,
                    ..Default::default()
                })
                .is_err()
            );
        }
    }
}

#[test]
fn stored_dates_respect_style_epoch_and_inheritance() {
    use untack_core::model::{CellFormat, CellStyle, DateSystem, NumberFormatOrigin};
    let mut book = workbook(vec![cache("42663", CellValue::Number(42663.0))]);
    book.date_system = DateSystem::Excel1900;
    let cell = &mut book.sheets[0].cells[0];
    cell.formula = None;
    cell.stored.value = Some(CellValue::Number(42663.0));
    cell.stored.raw_value = RawValue::Text("42663".into());
    cell.style = Some(CellStyle {
        number_format_id: Some(14),
        number_format_origin: NumberFormatOrigin::BuiltIn,
        ..Default::default()
    });
    assert_eq!(
        value_text(&render(&book, "A1").1.html, "A1", true),
        "2016-10-20"
    );
    book.sheets[0].cells[0]
        .style
        .as_mut()
        .unwrap()
        .apply_number_format = Some(false);
    assert_eq!(value_text(&render(&book, "A1").1.html, "A1", true), "42663");
    book.sheets[0].cells[0]
        .style
        .as_mut()
        .unwrap()
        .apply_number_format = None;
    book.sheets[0].cells[0].style.as_mut().unwrap().xf_id = Some(0);
    assert_eq!(value_text(&render(&book, "A1").1.html, "A1", true), "42663");
    book.styles.cell_style_formats.push(CellFormat {
        number_format_id: Some(165),
        ..Default::default()
    });
    assert_eq!(value_text(&render(&book, "A1").1.html, "A1", true), "42663");
    book.sheets[0].cells[0]
        .style
        .as_mut()
        .unwrap()
        .apply_number_format = Some(true);
    assert_eq!(
        value_text(&render(&book, "A1").1.html, "A1", true),
        "2016-10-20"
    );
    for id in [0, 9, 10, 18, 19, 20, 21, 41, 46, 49, 164] {
        book.sheets[0].cells[0]
            .style
            .as_mut()
            .unwrap()
            .number_format_id = Some(id);
        assert_eq!(value_text(&render(&book, "A1").1.html, "A1", true), "42663");
    }
    book.sheets[0].cells[0]
        .style
        .as_mut()
        .unwrap()
        .number_format_id = Some(14);
    book.date_system = DateSystem::Unknown;
    assert_eq!(value_text(&render(&book, "A1").1.html, "A1", true), "42663");
    book.date_system = DateSystem::Excel1904;
    book.sheets[0].cells[0].stored.value = Some(CellValue::Number(0.5));
    book.sheets[0].cells[0].stored.raw_value = RawValue::Text("0.5".into());
    assert_eq!(
        value_text(&render(&book, "A1").1.html, "A1", true),
        "1904-01-01"
    );
}
