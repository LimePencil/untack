use std::path::PathBuf;
use untack_core::{
    address::CellRange,
    extract::extract_path,
    limits::Limits,
    model::{
        CachedResult, Cell, CellValue, CoverageStatus, DetectedFormat, ExtractionStatus,
        ExtractorInfo, FeatureCoverage, FileHash, Formula, FormulaKind, RawValue, Sheet,
        SheetVisibility, SourceFile, StoredCell, Workbook,
    },
    tables::{MarkdownLimits, TableError, read_table, read_table_html},
};

fn range(text: &str) -> CellRange {
    text.parse().unwrap()
}

fn workbook(values: &[(&str, Option<CellValue>)]) -> Workbook {
    let mut workbook = Workbook::new(
        SourceFile {
            sha256: FileHash::parse(&"ab".repeat(32)).unwrap(),
            size_bytes: 10,
            file_name: None,
        },
        DetectedFormat::OoxmlSpreadsheet,
        ExtractorInfo {
            name: "render-evidence-test".into(),
            version: "test".into(),
            backend: "author-known".into(),
            backend_version: "test".into(),
        },
    );
    let mut sheet = Sheet::new("sheet:1", "Evidence", 0, "xl/worksheets/sheet1.xml");
    sheet.cells = values
        .iter()
        .map(|(address, value)| {
            Cell::new(
                address.parse().unwrap(),
                StoredCell {
                    value: value.clone(),
                    ..StoredCell::default()
                },
            )
        })
        .collect();
    sheet.cells.sort_by_key(|cell| cell.address);
    workbook
        .coverage
        .push(FeatureCoverage::new("cells", CoverageStatus::Extracted));
    workbook.sheets.push(sheet);
    workbook
}

fn text(value: &str) -> Option<CellValue> {
    Some(CellValue::String(value.into()))
}

/// Decode the visible cell text independently of the renderer's escaping.
fn cell_text(document: &str, row: u32, html: bool) -> String {
    cell_text_at(document, &format!("A{row}"), html)
}

fn cell_text_at(document: &str, address: &str, html: bool) -> String {
    let encoded = if html {
        document
            .split_once(&format!("data-address=\"{address}\""))
            .unwrap()
            .1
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

fn documents(workbook: &Workbook, requested: &str) -> [(bool, String); 2] {
    let limits = MarkdownLimits::default();
    [
        (
            false,
            read_table(workbook, "sheet:1", range(requested), &limits)
                .unwrap()
                .markdown,
        ),
        (
            true,
            read_table_html(workbook, "sheet:1", range(requested), &limits)
                .unwrap()
                .html,
        ),
    ]
}

#[test]
fn standalone_documents_keep_extraction_scope_and_actual_sheet_visibility() {
    let mut workbook = workbook(&[("A1", text("evidence"))]);
    for (status, label) in [
        (
            ExtractionStatus::CompleteForSupportedScope,
            "complete for supported scope",
        ),
        (ExtractionStatus::Partial, "partial"),
        (ExtractionStatus::Unsupported, "unsupported"),
        (ExtractionStatus::Failed, "failed"),
    ] {
        workbook.extraction_status = status;
        for (visibility, visibility_label) in [
            (SheetVisibility::Visible, "visible"),
            (SheetVisibility::Hidden, "hidden"),
            (SheetVisibility::VeryHidden, "very hidden"),
        ] {
            workbook.sheets[0].visibility = visibility;
            for (html, document) in documents(&workbook, "A1") {
                let preamble = document
                    .split_once(if html { "<table " } else { "| Row |" })
                    .unwrap()
                    .0;
                assert!(preamble.contains(&format!("Extraction status: {label}.")));
                assert!(preamble.contains(&format!("Sheet visibility: {visibility_label}.")));
                assert!(preamble.contains("exact display layout are outside its scope"));
                if status != ExtractionStatus::CompleteForSupportedScope {
                    assert!(preamble.contains("coverage and diagnostics"));
                }
                if status == ExtractionStatus::Partial {
                    assert!(preamble.contains("not fully extracted"));
                }
            }
        }
    }
}

#[test]
fn literal_markers_and_formula_like_strings_cannot_impersonate_generated_states() {
    let workbook = workbook(&[
        ("A1", text("[absent]")),
        ("A3", text("[explicit blank]")),
        ("A4", Some(CellValue::Blank)),
        ("A5", text("[empty string]")),
        ("A6", text("")),
        ("A7", text("[no scalar value]")),
        ("A8", None),
        ("A9", text("formula: 1+1; saved: 2; freshness: unknown")),
        ("A10", text("text: \"[absent]\"")),
        ("A11", text(" \t[absent]")),
        ("A12", text("ordinary text")),
        ("A13", text("derived binary formula: 1+2")),
        ("A14", text("derived formula: 1+2")),
        ("A15", text("binary formula: [expression unavailable]")),
    ]);
    let before = workbook.clone();
    for (html, document) in documents(&workbook, "A1:A15") {
        for (row, expected) in [
            (1, "text: \"[absent]\""),
            (2, "[absent]"),
            (3, "text: \"[explicit blank]\""),
            (4, "[explicit blank]"),
            (5, "text: \"[empty string]\""),
            (6, "[empty string]"),
            (7, "text: \"[no scalar value]\""),
            (8, "[no scalar value]"),
            (9, "text: \"formula: 1+1; saved: 2; freshness: unknown\""),
            (10, "text: \"text: \\\"[absent]\\\"\""),
            (11, "text: \" \\t[absent]\""),
            (12, "ordinary text"),
            (13, "text: \"derived binary formula: 1+2\""),
            (14, "text: \"derived formula: 1+2\""),
            (15, "text: \"binary formula: [expression unavailable]\""),
        ] {
            assert_eq!(cell_text(&document, row, html), expected);
        }
    }
    assert_eq!(workbook, before);
}

#[test]
fn literal_saved_results_remain_distinct_from_missing_cache_markers() {
    let mut workbook = workbook(&[("A1", None), ("A2", None)]);
    for cell in &mut workbook.sheets[0].cells {
        cell.formula = Some(Box::new(Formula {
            text: "EXPRESSION()".into(),
            ..Formula::default()
        }));
    }
    workbook.sheets[0].cells[0].formula.as_mut().unwrap().cache = CachedResult {
        raw: RawValue::Text("[missing saved result]".into()),
        value: text("[missing saved result]"),
        ..CachedResult::default()
    };
    for (html, document) in documents(&workbook, "A1:A2") {
        assert_eq!(
            cell_text(&document, 1, html),
            "formula: EXPRESSION(); saved: text: \"[missing saved result]\"; freshness: unknown"
        );
        assert_eq!(
            cell_text(&document, 2, html),
            "formula: EXPRESSION(); saved: [missing saved result]; freshness: unknown"
        );
    }
}

#[test]
fn date_and_error_lexical_values_cannot_impersonate_states_or_saved_cache_markers() {
    let mut workbook = workbook(&[
        ("A1", Some(CellValue::Date("[absent]".into()))),
        ("A2", Some(CellValue::Error("[explicit blank]".into()))),
        ("A3", None),
        ("A4", None),
    ]);
    for (index, value) in [
        (2, CellValue::Date("[missing saved result]".into())),
        (3, CellValue::Error("[missing saved result]".into())),
    ] {
        workbook.sheets[0].cells[index].formula = Some(Box::new(Formula {
            text: "EXPRESSION()".into(),
            cache: CachedResult {
                raw: RawValue::Text("[missing saved result]".into()),
                value: Some(value),
                ..CachedResult::default()
            },
            ..Formula::default()
        }));
    }
    let before = workbook.clone();
    for (html, document) in documents(&workbook, "A1:A4") {
        assert_eq!(cell_text(&document, 1, html), "text: \"[absent]\"");
        assert_eq!(cell_text(&document, 2, html), "text: \"[explicit blank]\"");
        assert_eq!(
            cell_text(&document, 3, html),
            "formula: EXPRESSION(); saved: text: \"[missing saved result]\"; freshness: unknown"
        );
        assert_eq!(
            cell_text(&document, 4, html),
            "formula: EXPRESSION(); saved: [saved error] text: \"[missing saved result]\"; freshness: unknown"
        );
    }
    assert_eq!(workbook, before);
}

#[test]
fn non_normal_formulas_keep_observed_identity_and_label_shared_derivations() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/synthetic/cell-semantics.cell");
    let workbook = extract_path(fixture, &Limits::default()).unwrap();
    let before = workbook.clone();
    for (html, document) in documents(&workbook, "C1:C3") {
        assert_eq!(
            cell_text_at(&document, "C1", html),
            "formula: A4+1; kind: shared; shared index: 0; reference: \"C1:C2\"; saved: 1; freshness: unknown"
        );
        assert_eq!(
            cell_text_at(&document, "C2", html),
            "derived formula: A5+1; kind: shared; shared index: 0; saved: 1; freshness: unknown"
        );
        assert_eq!(
            cell_text_at(&document, "C3", html),
            "formula: ; kind: shared; shared index: [missing]; saved: 3; freshness: unknown"
        );
    }
    assert_eq!(workbook, before);
}

#[test]
fn other_formula_kinds_and_untrusted_literal_metadata_are_escaped() {
    let mut workbook = workbook(&[("A1", None), ("A2", None), ("A3", None)]);
    for (cell, kind) in workbook.sheets[0].cells.iter_mut().zip([
        FormulaKind::Array,
        FormulaKind::DataTable,
        FormulaKind::Unknown,
    ]) {
        cell.formula = Some(Box::new(Formula {
            text: "<img>&|".into(),
            kind,
            reference: Some("<script>\"&|\n".into()),
            cache: CachedResult {
                raw: RawValue::Text("[<script>\"&|\n]".into()),
                value: text("[<script>\"&|\n]"),
                ..CachedResult::default()
            },
            ..Formula::default()
        }));
    }
    for (html, document) in documents(&workbook, "A1:A3") {
        assert!(!document.contains("<img>"));
        assert!(!document.contains("<script>"));
        for (row, kind) in [(1, "array"), (2, "data table"), (3, "unknown")] {
            assert_eq!(
                cell_text(&document, row, html),
                format!(
                    "formula: <img>&|; kind: {kind}; reference: \"<script>\\\"&|\\n\"; saved: text: \"[<script>\\\"&|\\n]\"; freshness: unknown"
                )
            );
        }
    }
}

#[test]
fn new_evidence_text_obeys_cell_and_exact_serialized_response_budgets() {
    let mut workbook = workbook(&[("A1", text("[absent]"))]);
    workbook.extraction_status = ExtractionStatus::Partial;
    workbook.sheets[0].visibility = SheetVisibility::VeryHidden;
    for html in [false, true] {
        let render =
            |limits: &MarkdownLimits| -> Result<Vec<u8>, TableError> {
                if html {
                    Ok(serde_json::to_vec(&read_table_html(
                        &workbook,
                        "sheet:1",
                        range("A1"),
                        limits,
                    )?)
                    .unwrap())
                } else {
                    Ok(
                        serde_json::to_vec(&read_table(&workbook, "sheet:1", range("A1"), limits)?)
                            .unwrap(),
                    )
                }
            };
        let baseline = render(&MarkdownLimits::default()).unwrap();
        let exact = baseline.len() + 1;
        assert_eq!(
            render(&MarkdownLimits {
                max_output_bytes: exact,
                ..MarkdownLimits::default()
            })
            .unwrap(),
            baseline
        );
        for limits in [
            MarkdownLimits {
                max_output_bytes: exact - 1,
                ..MarkdownLimits::default()
            },
            MarkdownLimits {
                max_cell_bytes: "[absent]".len(),
                ..MarkdownLimits::default()
            },
        ] {
            let error = render(&limits).unwrap_err();
            match error {
                TableError::MarkdownBudget { evidence, .. } if !html => {
                    assert_eq!(evidence, workbook.source_ref("sheet:1", range("A1")));
                }
                TableError::HtmlBudget { evidence, .. } if html => {
                    assert_eq!(evidence, workbook.source_ref("sheet:1", range("A1")));
                }
                other => panic!("unexpected {other}"),
            }
        }
    }
}

#[test]
fn markdown_literal_text_cannot_become_strikethrough_or_math() {
    let book = workbook(&[("A1", text("~~deleted~~ $a+b$ | <script>"))]);
    let table = read_table(&book, "sheet:1", range("A1"), &MarkdownLimits::default()).unwrap();
    assert!(
        table
            .markdown
            .contains("&#126;&#126;deleted&#126;&#126; &#36;a+b&#36; &#124; &lt;script&gt;")
    );
    assert_eq!(
        book.sheets[0].cells[0].stored.value,
        text("~~deleted~~ $a+b$ | <script>")
    );
}

#[test]
fn control_characters_round_trip_as_visible_quoted_text_in_both_views() {
    use untack_core::tables::{
        FormulaView, read_table_html_with_formula_view, read_table_with_formula_view,
    };
    let original = "left\0\u{1}\u{b}\u{1f}right";
    let mut book = workbook(&[("A1", text(original)), ("A2", text(""))]);
    book.sheets[0].cells[1].formula = Some(Box::new(Formula {
        text: "\"text result\"".into(),
        cache: CachedResult {
            raw: RawValue::Text(original.into()),
            value: text(original),
            ..Default::default()
        },
        ..Default::default()
    }));
    let before = book.clone();
    let quoted = format!("text: {}", serde_json::to_string(original).unwrap());
    for view in [FormulaView::Evidence, FormulaView::SavedValues] {
        let html = read_table_html_with_formula_view(
            &book,
            "sheet:1",
            range("A1:A2"),
            &MarkdownLimits::default(),
            view,
        )
        .unwrap();
        let visible = cell_text(&html.html, 1, true);
        assert_eq!(visible, quoted);
        assert_eq!(
            serde_json::from_str::<String>(visible.strip_prefix("text: ").unwrap()).unwrap(),
            original
        );
        let formula_value = cell_text(&html.html, 2, true);
        assert!(formula_value.contains(&quoted));
        assert!(!html.html.contains("&#0;"));
        assert!(!html.html.contains('\0'));
        let md = read_table_with_formula_view(
            &book,
            "sheet:1",
            range("A1:A2"),
            &MarkdownLimits::default(),
            view,
        )
        .unwrap();
        assert_eq!(cell_text(&md.markdown, 1, false), quoted);
        assert!(!md.markdown.contains('\0'));
    }
    assert_eq!(book, before);
    let limits = MarkdownLimits {
        max_cell_bytes: quoted.len() - 1,
        ..Default::default()
    };
    assert!(read_table(&book, "sheet:1", range("A1"), &limits).is_err());
    assert!(read_table_html(&book, "sheet:1", range("A1"), &limits).is_err());
}
