//! Independent agent workflow regressions, authored during implementation review.

use serde_json::Value;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::{Command, Output};
use untack_core::{
    limits::Limits,
    model::*,
    query::{self, FindRequest, InspectRequest, QueryOptions, ReadRequest, ResponseStatus},
    tables::{self, MarkdownLimits, TableOptions},
};

fn book() -> Workbook {
    let mut workbook = Workbook::new(
        SourceFile {
            sha256: FileHash::parse(&"12".repeat(32)).unwrap(),
            size_bytes: 100,
            file_name: Some("원본.cell".into()),
        },
        DetectedFormat::OoxmlSpreadsheet,
        ExtractorInfo {
            name: "review".into(),
            version: "1".into(),
            backend: "manual".into(),
            backend_version: "1".into(),
        },
    );
    workbook
        .coverage
        .push(FeatureCoverage::new("cells", CoverageStatus::Extracted));
    workbook
        .sheets
        .push(Sheet::new("sheet:1", "예산", 0, "xl/worksheets/sheet1.xml"));
    workbook
}

fn string_cell(address: &str, text: &str) -> Cell {
    Cell::new(
        address.parse().unwrap(),
        StoredCell {
            storage_type: CellStorageType::InlineString,
            type_attribute: Some("inlineStr".into()),
            raw_value: RawValue::Text(text.into()),
            value: Some(CellValue::String(text.into())),
            ..StoredCell::default()
        },
    )
}

fn number_cell(address: &str, text: &str) -> Cell {
    Cell::new(
        address.parse().unwrap(),
        StoredCell {
            raw_value: RawValue::Text(text.into()),
            value: Some(CellValue::Number(text.parse().unwrap())),
            ..StoredCell::default()
        },
    )
}

fn read_request(options: QueryOptions) -> ReadRequest {
    ReadRequest {
        cells_only: false,
        options,
        sheet: "sheet:1".into(),
        range: "A1:XFD1048576".parse().unwrap(),
    }
}

fn find_request(query: &str) -> FindRequest {
    FindRequest {
        options: QueryOptions::default(),
        query: query.into(),
        sheet: None,
        case_sensitive: true,
        include_formulas: false,
        context_radius: 1,
    }
}

#[test]
fn exact_json_budget_includes_newline_and_multibyte_escaping() {
    let value = serde_json::json!({ "literal": "한글\n\"\\😀" });
    let bytes = serde_json::to_vec(&value).unwrap().len() as u64 + 1;
    assert_eq!(
        query::bounded_json(&value, bytes).unwrap().len() as u64,
        bytes
    );
    assert_eq!(
        query::bounded_json(&value, bytes - 1).unwrap_err().code,
        "output_limit"
    );
    assert_eq!(
        query::bounded_json(&value, 0).unwrap_err().code,
        "output_limit"
    );
}

#[test]
fn bounded_pages_progress_without_losing_items_and_remain_deterministic() {
    let mut workbook = book();
    for row in 1..=25 {
        workbook.sheets[0]
            .cells
            .push(string_cell(&format!("A{row}"), "찾는값"));
    }
    let mut request = find_request("찾는값");
    request.options.page_size = 3;
    request.options.max_output_bytes = 4000;
    request.context_radius = 0;
    let mut addresses = Vec::new();
    loop {
        let response = query::find(&workbook, &request, &Limits::default()).unwrap();
        assert!(!response.items.is_empty());
        let bytes = query::bounded_json(&response, request.options.max_output_bytes).unwrap();
        assert!(bytes.len() <= request.options.max_output_bytes as usize);
        assert_eq!(
            bytes,
            query::bounded_json(
                &query::find(&workbook, &request, &Limits::default()).unwrap(),
                request.options.max_output_bytes
            )
            .unwrap()
        );
        assert_eq!(response.start_index as usize, addresses.len());
        for item in response.items {
            addresses.push(item.source.range.unwrap().start().to_string());
        }
        match response.continuation {
            Some(token) => request.options.continuation = Some(token),
            None => break,
        }
    }
    assert_eq!(
        addresses,
        (1..=25).map(|row| format!("A{row}")).collect::<Vec<_>>()
    );
}

#[test]
fn continuations_bind_bytes_operation_and_every_request_option() {
    let mut workbook = book();
    workbook.sheets[0].cells = vec![string_cell("A1", "abc"), string_cell("B1", "abc")];
    let mut request = find_request("abc");
    request.options.page_size = 1;
    request.options.expected_file_hash = Some(workbook.source.sha256.clone());
    request.options.continuation = query::find(&workbook, &request, &Limits::default())
        .unwrap()
        .continuation;
    assert!(request.options.continuation.is_some());
    let mut changed = workbook.clone();
    changed.source.sha256 = FileHash::parse(&"34".repeat(32)).unwrap();
    assert_eq!(
        query::find(&changed, &request, &Limits::default())
            .unwrap_err()
            .code,
        "changed_input"
    );
    let mut variants = Vec::new();
    let mut variant = request.clone();
    variant.query = "ab".into();
    variants.push(variant);
    let mut variant = request.clone();
    variant.include_formulas = true;
    variants.push(variant);
    let mut variant = request.clone();
    variant.case_sensitive = false;
    variants.push(variant);
    let mut variant = request.clone();
    variant.context_radius = 0;
    variants.push(variant);
    let mut variant = request.clone();
    variant.sheet = Some("sheet:1".into());
    variants.push(variant);
    let mut variant = request.clone();
    variant.options.page_size = 2;
    variants.push(variant);
    let mut variant = request.clone();
    variant.options.text_offset = 1;
    variants.push(variant);
    let mut variant = request.clone();
    variant.options.text_limit = 128;
    variants.push(variant);
    let mut variant = request.clone();
    variant.options.array_offset = 1;
    variants.push(variant);
    let mut variant = request.clone();
    variant.options.array_limit = 16;
    variants.push(variant);
    let mut variant = request.clone();
    variant.options.object_offset = 1;
    variants.push(variant);
    let mut variant = request.clone();
    variant.options.object_limit = 16;
    variants.push(variant);
    let mut variant = request.clone();
    variant.options.window_offsets.insert("/context".into(), 1);
    variants.push(variant);
    let mut variant = request.clone();
    variant.options.include_hidden = false;
    variants.push(variant);
    let mut variant = request.clone();
    variant.options.max_output_bytes -= 1;
    variants.push(variant);
    for variant in variants {
        assert_eq!(
            query::find(&workbook, &variant, &Limits::default())
                .unwrap_err()
                .code,
            "changed_request"
        );
    }
    let request = InspectRequest {
        options: request.options,
        preview_cells: 5,
    };
    assert_eq!(
        query::inspect(&workbook, &request, &Limits::default())
            .unwrap_err()
            .code,
        "changed_request"
    );
}

#[test]
fn long_multibyte_cell_and_document_strings_are_recoverable_with_exact_sources() {
    let mut workbook = book();
    let text = "한😀\n\"\\글".repeat(40);
    workbook.source.file_name = Some(text.clone());
    workbook.sheets[0].cells = vec![string_cell("A1", &text), string_cell("B1", "한")];
    let options = QueryOptions {
        text_limit: 7,
        max_output_bytes: 16_384,
        expected_file_hash: Some(workbook.source.sha256.clone()),
        ..QueryOptions::default()
    };
    let mut request = read_request(options);
    let mut recovered = String::new();
    loop {
        let response = query::read(&workbook, &request, &Limits::default()).unwrap();
        assert_eq!(response.response_status, ResponseStatus::Truncated);
        let item = response
            .items
            .iter()
            .find(|item| {
                item.kind == "cell" && item.source.range.unwrap().start().to_string() == "A1"
            })
            .unwrap();
        let window = item
            .text_windows
            .iter()
            .find(|window| window.path == "/stored/value/value")
            .unwrap();
        assert_eq!(window.offset, request.options.text_offset);
        assert_eq!(window.total_chars as usize, text.chars().count());
        assert_eq!(item.source.file_hash, workbook.source.sha256);
        assert_eq!(item.source.sheet_id.as_deref(), Some("sheet:1"));
        recovered.push_str(item.data["stored"]["value"]["value"].as_str().unwrap());
        let short = response
            .items
            .iter()
            .find(|item| {
                item.kind == "cell" && item.source.range.unwrap().start().to_string() == "B1"
            })
            .unwrap();
        assert_eq!(short.data["stored"]["value"]["value"], "한");
        match window.next_offset {
            Some(offset) => request.options.text_offset = offset,
            None => break,
        }
    }
    assert_eq!(recovered, text);
}

#[test]
fn sparse_full_sheet_range_preserves_far_cell_and_absence() {
    let mut workbook = book();
    workbook.sheets[0].cells = vec![string_cell("A1", "start"), string_cell("XFD1048576", "end")];
    let response = query::read(
        &workbook,
        &read_request(QueryOptions::default()),
        &Limits::default(),
    )
    .unwrap();
    let cells = response
        .items
        .iter()
        .filter(|item| item.kind == "cell")
        .collect::<Vec<_>>();
    assert_eq!(cells.len(), 2);
    assert_eq!(cells[1].source.range.unwrap().to_string(), "XFD1048576");
    assert!(response.items.len() < 10);
}

#[test]
fn hidden_cell_and_context_policies_are_applied_consistently() {
    let mut workbook = book();
    workbook.sheets[0].cells = vec![
        string_cell("A1", "needle"),
        string_cell("B1", "secret"),
        string_cell("A2", "needle"),
    ];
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
    let mut request = find_request("needle");
    request.options.include_hidden = false;
    let response = query::find(&workbook, &request, &Limits::default()).unwrap();
    assert_eq!(response.items.len(), 1);
    assert_eq!(response.items[0].data["context"], serde_json::json!([]));
    let response = query::read(
        &workbook,
        &read_request(request.options.clone()),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(
        response
            .items
            .iter()
            .filter(|item| item.kind == "cell")
            .count(),
        1
    );
    assert!(response.items.iter().any(|item| item.kind == "row"));
    workbook.sheets[0].visibility = SheetVisibility::VeryHidden;
    assert_eq!(
        query::read(
            &workbook,
            &read_request(request.options),
            &Limits::default()
        )
        .unwrap_err()
        .code,
        "hidden_sheet_excluded"
    );
}

#[test]
fn formula_search_is_optional_and_missing_cache_cannot_match_zero() {
    let mut workbook = book();
    let mut formula = number_cell("A1", "9");
    formula.formula = Some(Box::new(Formula {
        text: "SUM(B1:B9)".into(),
        cache: CachedResult::missing(),
        ..Formula::default()
    }));
    let mut cached = number_cell("B1", "0");
    cached.formula = Some(Box::new(Formula {
        text: "0+0".into(),
        cache: CachedResult {
            raw: RawValue::Text("0".into()),
            value: Some(CellValue::Number(0.0)),
            freshness: CacheFreshness::Unknown,
        },
        ..Formula::default()
    }));
    workbook.sheets[0].cells = vec![formula, cached, string_cell("C1", ".*")];
    let response = query::find(&workbook, &find_request("0"), &Limits::default()).unwrap();
    assert_eq!(response.items.len(), 1);
    assert_eq!(response.items[0].source.range.unwrap().to_string(), "B1");
    assert!(
        query::find(&workbook, &find_request("SUM"), &Limits::default())
            .unwrap()
            .items
            .is_empty()
    );
    let mut request = find_request("SUM");
    request.include_formulas = true;
    assert_eq!(
        query::find(&workbook, &request, &Limits::default())
            .unwrap()
            .items
            .len(),
        1
    );
    assert_eq!(
        query::find(&workbook, &find_request(".*"), &Limits::default())
            .unwrap()
            .items
            .len(),
        1
    );
}

#[test]
fn short_text_limits_never_clip_context_source_citations() {
    let mut workbook = book();
    workbook.sheets[0].id = "a%very!long-sheet-source-id".into();
    workbook.sheets[0].cells = vec![string_cell("A1", "needle"), string_cell("B1", "context")];
    let mut request = find_request("needle");
    request.options.text_limit = 1;
    let response = query::find(&workbook, &request, &Limits::default()).unwrap();
    let context = &response.items[0].data["context"][0]["source"];
    assert_eq!(context["file_hash"], workbook.source.sha256.as_str());
    assert_eq!(context["sheet_id"], workbook.sheets[0].id);
    assert_eq!(context["range"], "B1");
    assert_eq!(response.items[0].data["matched_fields"][0], "stored.value");
}

#[test]
fn table_roles_are_tentative_sourced_and_do_not_remove_totals_or_hidden_rows() {
    let mut workbook = book();
    workbook.sheets[0].cells = vec![
        string_cell("A1", "비용표"),
        string_cell("A2", "단위: 원"),
        string_cell("A3", "항목"),
        string_cell("B3", "금액"),
        string_cell("A4", "인건비"),
        number_cell("B4", "10"),
        string_cell("A5", "합계"),
        number_cell("B5", "10"),
        string_cell("A6", "비고: 검토중"),
        string_cell("A7", "단위: 천원"),
    ];
    workbook.sheets[0].rows.push(RowMetadata {
        row: 4,
        hidden: true,
        ..RowMetadata::default()
    });
    workbook.sheets[0]
        .merges
        .push(MergedRange::new("A1:B1".parse().unwrap()));
    let response = tables::suggest_tables(&workbook, &TableOptions::default()).unwrap();
    assert_eq!(response.candidates.len(), 1);
    let candidate = &response.candidates[0];
    assert!(candidate.contains_hidden_rows);
    assert!(candidate.conflicting_units);
    assert_eq!(candidate.headers.len(), 2);
    assert_eq!(candidate.totals[0].text, "합계");
    assert_eq!(candidate.notes[0].text, "비고: 검토중");
    let actual = workbook.sheets[0]
        .cells
        .iter()
        .map(|cell| cell.address)
        .collect::<BTreeSet<_>>();
    for suggestion in candidate
        .headers
        .iter()
        .chain(candidate.titles.iter())
        .chain(candidate.units.iter())
        .chain(candidate.totals.iter())
        .chain(candidate.notes.iter())
    {
        assert!(!suggestion.uncertainty.is_empty());
        assert!(!suggestion.sources.is_empty());
        for source in &suggestion.sources {
            assert_eq!(source.file_hash, workbook.source.sha256);
            assert!(actual.contains(&source.range.start()));
        }
    }
    let markdown = tables::read_table(
        &workbook,
        "sheet:1",
        "A1:B7".parse().unwrap(),
        &MarkdownLimits::default(),
    )
    .unwrap();
    assert!(markdown.markdown.contains("합계"));
    assert!(markdown.markdown.contains("4 (hidden)"));
    assert_eq!(markdown.cell_sources.len(), 14);
}

#[test]
fn markdown_escapes_evidence_and_budget_failure_has_recoverable_source() {
    let mut workbook = book();
    workbook.sheets[0].cells = vec![string_cell("A1", "<x>|[a]*_`\\\n")];
    let range = "A1:B2".parse().unwrap();
    let result =
        tables::read_table(&workbook, "sheet:1", range, &MarkdownLimits::default()).unwrap();
    assert!(
        result
            .markdown
            .contains("&lt;x&gt;&#124;&#91;a&#93;&#42;&#95;&#96;&#92;<br>")
    );
    assert!(result.markdown.contains("&#91;absent&#93;"));
    let limits = MarkdownLimits {
        max_rows: 1,
        ..MarkdownLimits::default()
    };
    match tables::read_table(&workbook, "sheet:1", range, &limits).unwrap_err() {
        tables::TableError::MarkdownBudget { evidence, .. } => assert_eq!(evidence.range, range),
        other => panic!("wrong error: {other}"),
    }
}

#[test]
fn hidden_unattached_comments_and_hyperlink_labels_are_excluded() {
    let mut workbook = book();
    workbook.sheets[0].rows.push(RowMetadata {
        row: 2,
        hidden: true,
        ..RowMetadata::default()
    });
    workbook.sheets[0]
        .unattached_comments
        .push(UnattachedComment {
            address: "A2".parse().unwrap(),
            comment: Comment {
                author: None,
                text: "hidden comment".into(),
                rich_text: None,
                source_part: "xl/comments1.xml".into(),
            },
        });
    workbook.sheets[0].hyperlinks.push(Hyperlink {
        range: "A2".parse().unwrap(),
        target: Some("https://example.test/hidden".into()),
        location: None,
        display: Some("hidden display".into()),
        tooltip: None,
        relationship_id: None,
    });
    let response = query::read(
        &workbook,
        &read_request(QueryOptions {
            include_hidden: false,
            ..QueryOptions::default()
        }),
        &Limits::default(),
    )
    .unwrap();
    let rendered = serde_json::to_string(&response).unwrap();
    assert!(!rendered.contains("hidden comment"));
    assert!(!rendered.contains("hidden display"));
}

#[test]
fn read_filters_hyperlinks_by_visibility_in_the_requested_range() {
    let mut workbook = book();
    workbook.sheets[0].rows.push(RowMetadata {
        row: 2,
        hidden: true,
        ..RowMetadata::default()
    });
    let hyperlink_range = "A2:A3".parse().unwrap();
    workbook.sheets[0].hyperlinks.push(Hyperlink {
        range: hyperlink_range,
        target: Some("https://example.test/report".into()),
        location: None,
        display: None,
        tooltip: None,
        relationship_id: None,
    });

    for (range, include_hidden, selects_link) in [
        ("A2", false, false),
        ("A2", true, true),
        ("A3", false, true),
        ("A2:A3", false, true),
    ] {
        let mut request = read_request(QueryOptions {
            include_hidden,
            ..QueryOptions::default()
        });
        request.range = range.parse().unwrap();
        let response = query::read(&workbook, &request, &Limits::default()).unwrap();
        let mut links = response
            .items
            .iter()
            .filter(|item| item.kind == "hyperlink");
        assert_eq!(
            links.next().map(|item| item.source.range.unwrap()),
            selects_link.then_some(hyperlink_range),
            "requested range {range}, include_hidden={include_hidden}"
        );
        assert!(links.next().is_none());
    }
}

#[test]
fn large_metadata_vectors_are_recoverable_as_bounded_pages() {
    let mut workbook = book();
    let source = workbook.source_ref("sheet:1", "A1".parse().unwrap());
    workbook.defined_names.push(DefinedName {
        name: "many_areas".into(),
        definition: "A1".into(),
        scope: NameScope::Workbook,
        hidden: false,
        attributes: Default::default(),
        resolved_ranges: vec![source; 2000],
    });
    let mut request = InspectRequest {
        options: QueryOptions {
            max_output_bytes: 8192,
            text_limit: 1,
            page_size: 5,
            expected_file_hash: Some(workbook.source.sha256.clone()),
            ..QueryOptions::default()
        },
        preview_cells: 0,
    };
    let mut recovered_sources = 0;
    loop {
        let mut next_array_offset = None;
        loop {
            let response = query::inspect(&workbook, &request, &Limits::default()).unwrap();
            for item in &response.items {
                if item.kind == "defined_name" {
                    recovered_sources += count_refs(&item.data);
                    next_array_offset = item
                        .array_windows
                        .iter()
                        .find(|window| window.path == "/resolved_ranges")
                        .and_then(|window| window.next_offset);
                }
            }
            match response.continuation {
                Some(token) => request.options.continuation = Some(token),
                None => break,
            }
        }
        match next_array_offset {
            Some(offset) => {
                request.options.array_offset = offset;
                request.options.continuation = None;
            }
            None => break,
        }
    }
    assert_eq!(recovered_sources, 2000);
}

fn count_refs(value: &Value) -> usize {
    match value {
        Value::Object(object) => {
            if object.contains_key("file_hash")
                && object.contains_key("sheet_id")
                && object.contains_key("range")
            {
                1
            } else {
                object.values().map(count_refs).sum()
            }
        }
        Value::Array(items) => items.iter().map(count_refs).sum(),
        _ => 0,
    }
}

#[test]
fn text_and_array_recovery_require_the_original_input_hash() {
    let mut workbook = book();
    workbook.sheets[0]
        .cells
        .push(string_cell("A1", &"long".repeat(30)));
    for options in [
        QueryOptions {
            text_offset: 1,
            ..QueryOptions::default()
        },
        QueryOptions {
            array_offset: 1,
            ..QueryOptions::default()
        },
        QueryOptions {
            object_offset: 1,
            ..QueryOptions::default()
        },
    ] {
        assert_eq!(
            query::read(&workbook, &read_request(options), &Limits::default())
                .unwrap_err()
                .code,
            "missing_expected_hash"
        );
    }
    let request = read_request(QueryOptions {
        text_offset: 1,
        expected_file_hash: Some(FileHash::parse(&"34".repeat(32)).unwrap()),
        ..QueryOptions::default()
    });
    assert_eq!(
        query::read(&workbook, &request, &Limits::default())
            .unwrap_err()
            .code,
        "changed_input"
    );
}

#[test]
fn table_json_budgets_include_sources_and_the_final_newline() {
    let mut workbook = book();
    workbook.sheets[0].cells = vec![
        string_cell("A1", "항목"),
        string_cell("B1", "금액"),
        string_cell("A2", "연구"),
        number_cell("B2", "10"),
    ];
    let range = "A1:B2".parse().unwrap();
    let response =
        tables::read_table(&workbook, "sheet:1", range, &MarkdownLimits::default()).unwrap();
    let length = serde_json::to_vec(&response).unwrap().len() + 1;
    let exact = MarkdownLimits {
        max_output_bytes: length,
        ..MarkdownLimits::default()
    };
    assert!(tables::read_table(&workbook, "sheet:1", range, &exact).is_ok());
    let short = MarkdownLimits {
        max_output_bytes: length - 1,
        ..MarkdownLimits::default()
    };
    assert!(tables::read_table(&workbook, "sheet:1", range, &short).is_err());
    let response = tables::suggest_tables(&workbook, &TableOptions::default()).unwrap();
    let length = serde_json::to_vec(&response).unwrap().len() + 1;
    assert!(
        tables::suggest_tables(
            &workbook,
            &TableOptions {
                max_output_bytes: length,
                ..TableOptions::default()
            }
        )
        .is_ok()
    );
    assert!(
        tables::suggest_tables(
            &workbook,
            &TableOptions {
                max_output_bytes: length - 1,
                ..TableOptions::default()
            }
        )
        .is_err()
    );
}

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/synthetic")
        .join(format!("{name}.cell"))
}

fn cli(args: &[&str], name: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_untack"));
    command.arg(args[0]).arg(fixture(name));
    command.args(&args[1..]);
    command.output().unwrap()
}

fn expected_exit(status: ExtractionStatus, truncated: bool) -> i32 {
    match status {
        ExtractionStatus::CompleteForSupportedScope => {
            if truncated {
                2
            } else {
                0
            }
        }
        ExtractionStatus::Partial => 2,
        ExtractionStatus::Unsupported | ExtractionStatus::Failed => 1,
    }
}

#[test]
fn cli_and_library_emit_identical_canonical_inspect_find_and_read_json() {
    let limits = Limits::default();
    let workbook = untack_core::extract::extract_path(fixture("agent-report"), &limits).unwrap();
    let output = cli(&["extract", "--format", "json"], "agent-report");
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        output.status.code(),
        Some(expected_exit(workbook.extraction_status, false))
    );
    assert_eq!(
        output.stdout,
        query::bounded_json(&workbook, limits.max_output_bytes).unwrap()
    );
    let cases = [
        (
            vec!["inspect"],
            query::inspect(&workbook, &InspectRequest::default(), &limits).unwrap(),
        ),
        (
            vec!["find", "--query", "총사업비"],
            query::find(&workbook, &find_request("총사업비"), &limits).unwrap(),
        ),
        (
            vec!["read", "--sheet", "사업비", "--range", "A3:B10"],
            query::read(
                &workbook,
                &ReadRequest {
                    cells_only: false,
                    options: QueryOptions::default(),
                    sheet: "사업비".into(),
                    range: "A3:B10".parse().unwrap(),
                },
                &limits,
            )
            .unwrap(),
        ),
    ];
    for (args, response) in cases {
        let output = cli(&args, "agent-report");
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            output.status.code(),
            Some(expected_exit(
                workbook.extraction_status,
                response.response_status == ResponseStatus::Truncated
            ))
        );
        assert_eq!(
            output.stdout,
            query::bounded_json(&response, limits.max_output_bytes).unwrap()
        );
    }
}

#[test]
fn cli_exposes_response_truncation_separately_from_partial_extraction_and_failures() {
    let output = cli(&["inspect", "--page-size", "1"], "agent-report");
    assert_eq!(output.status.code(), Some(2));
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["response_status"], "truncated");
    assert!(response["continuation"].is_string());
    assert!(output.stderr.is_empty());
    let partial = cli(&["extract"], "unsupported-features");
    assert_eq!(partial.status.code(), Some(2));
    let partial_json: Value = serde_json::from_slice(&partial.stdout).unwrap();
    assert_eq!(partial_json["extraction_status"], "partial");
    assert!(partial.stderr.is_empty());
    for (args, expected) in [
        (vec!["extract", "--max-output-bytes", "128"], "output_limit"),
        (
            vec!["read", "--sheet", "사업비", "--range", "A0"],
            "invalid_range",
        ),
        (vec!["find", "--query", ""], "empty_query"),
        (vec!["inspect", "--page-size", "0"], "invalid_limit"),
    ] {
        let output = cli(&args, "agent-report");
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        let stderr: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(stderr["error"]["code"], expected);
    }
    let output = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("missing-command")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(stderr["error"]["code"], "invalid_arguments");
}

#[test]
fn cli_continuation_rejects_changed_request_and_changed_source_bytes() {
    let output = cli(&["inspect", "--page-size", "1"], "agent-report");
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    let continuation = response["continuation"].as_str().unwrap();
    let output = cli(
        &[
            "inspect",
            "--page-size",
            "2",
            "--continuation",
            continuation,
        ],
        "agent-report",
    );
    assert_eq!(output.status.code(), Some(1));
    let stderr: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(stderr["error"]["code"], "changed_request");
    let temporary =
        std::env::temp_dir().join(format!("untack-review-changed-{}.cell", std::process::id()));
    let mut bytes = std::fs::read(fixture("agent-report")).unwrap();
    // Change only a valid ZIP timestamp in the first local and central headers.
    // Content remains parseable, while its original-file identity must change.
    assert_eq!(&bytes[..4], b"PK\x03\x04");
    bytes[10] ^= 1;
    let central = bytes
        .windows(4)
        .position(|window| window == b"PK\x01\x02")
        .unwrap();
    bytes[central + 12] ^= 1;
    std::fs::write(&temporary, bytes).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_untack"))
        .arg("inspect")
        .arg(&temporary)
        .args(["--page-size", "1", "--continuation", continuation])
        .output()
        .unwrap();
    std::fs::remove_file(temporary).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(stderr["error"]["code"], "changed_input");
}

#[test]
fn metadata_object_windows_recover_every_key_and_window_semantic_named_values() {
    let mut workbook = book();
    let mut row = RowMetadata {
        row: 1,
        ..RowMetadata::default()
    };
    for index in 0..100 {
        row.attributes
            .insert(format!("k{index:03}"), index.to_string());
    }
    row.attributes.insert("id".into(), "한글원본값".repeat(20));
    let keys = row.attributes.keys().cloned().collect::<BTreeSet<_>>();
    workbook.sheets[0].rows.push(row);
    let mut request = read_request(QueryOptions {
        object_limit: 7,
        text_limit: 8,
        max_output_bytes: 8192,
        expected_file_hash: Some(workbook.source.sha256.clone()),
        ..QueryOptions::default()
    });
    let mut recovered = BTreeSet::new();
    loop {
        let response = query::read(&workbook, &request, &Limits::default()).unwrap();
        let item = response
            .items
            .iter()
            .find(|item| item.kind == "row")
            .unwrap();
        recovered.extend(item.data["attributes"].as_object().unwrap().keys().cloned());
        if request.options.object_offset == 0 {
            assert_eq!(
                item.data["attributes"]["id"]
                    .as_str()
                    .unwrap()
                    .chars()
                    .count(),
                8
            );
            assert!(
                item.text_windows
                    .iter()
                    .any(|window| window.path == "/attributes/id")
            );
        }
        let window = item
            .object_windows
            .iter()
            .find(|window| window.path == "/attributes")
            .unwrap();
        assert_eq!(window.original_path, "/attributes");
        match window.next_offset {
            Some(offset) => request.options.object_offset = offset,
            None => break,
        }
    }
    assert_eq!(recovered, keys);
}

#[test]
fn nested_collection_recovery_uses_original_pointers_after_outer_slices() {
    let mut workbook = book();
    let outer = (0..8).map(|row| serde_json::json!({ "inner": (0..10).map(|column| format!("r{row}c{column}-한글")).collect::<Vec<_>>() })).collect::<Vec<_>>();
    workbook.derived.push(DerivedContent {
        kind: "review".into(),
        value: serde_json::json!(outer),
        provenance: DerivationProvenance {
            method: "manual".into(),
            version: None,
            sources: Vec::new(),
            assumptions: Vec::new(),
        },
    });
    let mut request = InspectRequest {
        options: QueryOptions {
            array_limit: 2,
            text_limit: 3,
            expected_file_hash: Some(workbook.source.sha256.clone()),
            ..QueryOptions::default()
        },
        preview_cells: 0,
    };
    request.options.window_offsets.insert("/value".into(), 3);
    request
        .options
        .window_offsets
        .insert("/value/3/inner".into(), 7);
    let response = query::inspect(&workbook, &request, &Limits::default()).unwrap();
    let item = response
        .items
        .iter()
        .find(|item| item.kind == "derived")
        .unwrap();
    assert_eq!(item.data["value"][0]["inner"][0], "r3c");
    let window = item
        .text_windows
        .iter()
        .find(|window| window.path == "/value/0/inner/0")
        .unwrap();
    assert_eq!(window.original_path, "/value/3/inner/7");
    let window = item
        .array_windows
        .iter()
        .find(|window| window.path == "/value/0/inner")
        .unwrap();
    assert_eq!(window.original_path, "/value/3/inner");
    assert_eq!(window.offset, 7);
}

#[test]
fn markdown_does_not_invent_absence_for_unverified_or_unsupported_sheet_cells() {
    let mut workbook = book();
    workbook.coverage.clear();
    let range = "A1:B2".parse().unwrap();
    assert!(matches!(
        tables::read_table(&workbook, "sheet:1", range, &MarkdownLimits::default()),
        Err(tables::TableError::UnverifiedCells { .. })
    ));
    workbook
        .coverage
        .push(FeatureCoverage::new("cells", CoverageStatus::Extracted));
    workbook.sheets[0].diagnostics.push(Diagnostic::new(
        "unsupported_sheet_type",
        Severity::Warning,
        "Chart sheet cells were not read",
    ));
    assert!(matches!(
        tables::read_table(&workbook, "sheet:1", range, &MarkdownLimits::default()),
        Err(tables::TableError::UnverifiedCells { .. })
    ));
}

#[test]
fn query_processing_budget_applies_even_when_a_large_scan_has_no_matches() {
    let mut workbook = book();
    for row in 1..=100_000 {
        workbook.sheets[0]
            .cells
            .push(number_cell(&format!("A{row}"), "1"));
    }
    let limits = Limits {
        max_processing_millis: 1,
        ..Limits::default()
    };
    assert_eq!(
        query::find(&workbook, &find_request("absent"), &limits)
            .unwrap_err()
            .code,
        "processing_limit"
    );
    let zero = Limits {
        max_processing_millis: 0,
        ..Limits::default()
    };
    assert_eq!(
        query::read(&book(), &read_request(QueryOptions::default()), &zero)
            .unwrap_err()
            .code,
        "processing_limit"
    );
}

#[test]
fn table_cli_matches_library_json_and_exposes_budget_errors_on_stderr() {
    let limits = Limits::default();
    let workbook = untack_core::extract::extract_path(fixture("agent-tables"), &limits).unwrap();
    let id = workbook.sheets[0].id.clone();
    let table_options = TableOptions {
        sheet_id: Some(id.clone()),
        ..TableOptions::default()
    };
    let response = tables::suggest_tables(&workbook, &table_options).unwrap();
    let output = cli(&["tables", "--sheet", "표문맥"], "agent-tables");
    assert_eq!(
        output.status.code(),
        Some(expected_exit(workbook.extraction_status, false))
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        output.stdout,
        query::bounded_json(&response, table_options.max_output_bytes as u64).unwrap()
    );
    let markdown_limits = MarkdownLimits::default();
    let response =
        tables::read_table(&workbook, &id, "A1:G11".parse().unwrap(), &markdown_limits).unwrap();
    let output = cli(
        &["read-table", "--sheet", "표문맥", "--range", "A1:G11"],
        "agent-tables",
    );
    assert_eq!(
        output.status.code(),
        Some(expected_exit(workbook.extraction_status, false))
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        output.stdout,
        query::bounded_json(&response, markdown_limits.max_output_bytes as u64).unwrap()
    );
    for args in [
        vec!["tables", "--max-label-bytes", "1"],
        vec![
            "read-table",
            "--sheet",
            "표문맥",
            "--range",
            "A1:XFD1048576",
        ],
        vec![
            "read-table",
            "--sheet",
            "표문맥",
            "--range",
            "A1:G11",
            "--max-output-bytes",
            "128",
        ],
    ] {
        let output = cli(&args, "agent-tables");
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        let error: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["error"]["code"], "table_request_failed");
        assert!(error["error"]["message"].as_str().unwrap().contains("read"));
    }
}
