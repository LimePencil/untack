use super::operations::FindMatcher;
use super::*;
use crate::{
    address::{CellAddress, CellRange},
    limits::Limits,
    model::*,
};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};

#[test]
fn cached_extension_spans_preserve_sheet_visibility_and_page_boundaries() {
    let limits = Limits::default();
    let leaf = ExtensionElement {
        name: ExtensionName {
            namespace: Some("urn:test".into()),
            local_name: "note".into(),
        },
        attributes: vec![],
        text_segments: vec![ExtensionTextSegment {
            before_child: 0,
            text: "saved".into(),
        }],
        children: vec![],
    };
    for fragmented in [false, true] {
        let mut book = workbook();
        let mut hidden = Sheet::new("sheet:2", "Other", 1, "other.xml");
        hidden.visibility = SheetVisibility::Hidden;
        book.sheets.push(hidden);
        let parts = ["workbook.xml", "other.xml", &book.sheets[0].part];
        for index in 0..384 {
            let mut element = leaf.clone();
            if index % 37 == 0 {
                element.children.push(leaf.clone());
            }
            let part = if fragmented {
                index % 3
            } else {
                (index / 24) % 3
            };
            book.extension_content.push(ExtensionContent {
                source_part: parts[part].to_string(),
                source_element_index: index as u64 + 1,
                ancestors: vec![],
                namespace_bindings: Default::default(),
                kind: ExtensionContentKind::Element,
                element,
            });
        }
        let mut reader = RangeReader::new(&book);
        let mut previous_token = None;
        for (sheet, include_hidden, range, size, text_limit, budget) in [
            ("sheet:1", true, "A1:B1", 37, 256, 65_536),
            ("sheet:1", true, "A1:A3", 11, 3, 5_600),
            ("sheet:2", true, "A1:B1", 37, 256, 5_600),
            ("sheet:1", false, "A1", 37, 256, 8_192),
        ] {
            let mut req = ReadRequest {
                sheet: sheet.into(),
                range: range.parse().unwrap(),
                cells_only: false,
                options: QueryOptions {
                    include_hidden,
                    page_size: size,
                    text_limit,
                    max_output_bytes: budget,
                    ..Default::default()
                },
            };
            if let Some(token) = previous_token.take() {
                req.options.continuation = Some(token);
                assert_eq!(
                    reader.read_by_sheet_id(&req, &limits).unwrap_err().code,
                    "changed_request"
                );
                req.options.continuation = None;
            }
            for page in 0..7 {
                let expected = read_by_sheet_id(&book, &req, &limits).unwrap();
                let cached = reader.read_by_sheet_id(&req, &limits).unwrap();
                assert_eq!(
                    serde_json::to_vec(&cached).unwrap(),
                    serde_json::to_vec(&expected).unwrap()
                );
                if page == 0 {
                    previous_token = expected.continuation.clone();
                }
                req.options.continuation = expected.continuation;
                if req.options.continuation.is_none() {
                    break;
                }
            }
        }
    }
}

#[test]
fn shallow_projection_skips_collections_before_serializing_their_values() {
    struct Unserializable;
    impl Serialize for Unserializable {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom(
                "large omitted collection was visited",
            ))
        }
    }
    #[derive(Serialize)]
    struct Tree {
        name: &'static str,
        added_optional_field: Option<u32>,
        children: Vec<Unserializable>,
    }
    let tree = Tree {
        name: "root",
        added_optional_field: Some(7),
        children: vec![Unserializable],
    };
    assert_eq!(
        project_fields(&tree, &["children"]).unwrap(),
        json!({ "name": "root", "added_optional_field": 7 })
    );
    assert!(project_fields(&tree, &[]).is_err());
}

pub(super) fn workbook() -> Workbook {
    let mut workbook = Workbook::new(
        SourceFile {
            sha256: FileHash::parse(&"ab".repeat(32)).unwrap(),
            size_bytes: 123,
            file_name: Some("example.cell".into()),
        },
        DetectedFormat::OoxmlSpreadsheet,
        ExtractorInfo {
            name: "fixture".into(),
            version: "1".into(),
            backend: "author-known".into(),
            backend_version: "1".into(),
        },
    );
    let mut sheet = Sheet::new("sheet:1", "사업비", 0, "xl/worksheets/sheet1.xml");
    sheet.cells = [
        cell("A1", "총사업비"),
        cell("B1", "Alpha"),
        cell("A3", "alpha"),
        cell("XFD1048576", "far"),
    ]
    .to_vec();
    sheet.observed_bounds = Some("A1:XFD1048576".parse().unwrap());
    workbook.sheets.push(sheet);
    workbook
}

pub(super) fn cell(address: &str, text: &str) -> Cell {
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

pub(super) fn find_request(query: &str) -> FindRequest {
    FindRequest {
        options: QueryOptions::default(),
        query: query.into(),
        sheet: None,
        case_sensitive: true,
        include_formulas: false,
        context_radius: 0,
    }
}

#[test]
fn extension_evidence_tracks_visible_and_selected_sheet_owners() {
    let mut workbook = workbook();
    let mut hidden = Sheet::new("sheet:2", "Hidden", 1, "hidden.xml");
    hidden.visibility = SheetVisibility::Hidden;
    let shared_comment = Comment {
        author: None,
        text: "note".into(),
        rich_text: None,
        source_part: "shared-comments.xml".into(),
    };
    workbook.sheets[0].cells[0]
        .comments
        .push(shared_comment.clone());
    hidden.unattached_comments.push(UnattachedComment {
        address: "A1".parse().unwrap(),
        comment: shared_comment,
    });
    let visible_part = workbook.sheets[0].part.clone();
    workbook.sheets.push(hidden);
    let parts = [
        "workbook.xml",
        "hidden.xml",
        "shared-comments.xml",
        &visible_part,
    ];
    workbook.extension_content = parts
        .into_iter()
        .map(|part| ExtensionContent {
            source_part: part.into(),
            source_element_index: 1,
            kind: ExtensionContentKind::Element,
            ancestors: Vec::new(),
            namespace_bindings: Default::default(),
            element: ExtensionElement {
                name: ExtensionName {
                    namespace: Some("urn:test".into()),
                    local_name: "note".into(),
                },
                attributes: vec![ExtensionAttribute {
                    name: ExtensionName {
                        namespace: None,
                        local_name: "value".into(),
                    },
                    value: part.into(),
                }],
                text_segments: vec![ExtensionTextSegment {
                    before_child: 0,
                    text: "saved text".into(),
                }],
                children: Vec::new(),
            },
        })
        .collect();
    let listed_parts = |response: QueryResponse| {
        response
            .items
            .into_iter()
            .filter(|item| item.kind == "extension_content")
            .map(|item| item.data["source_part"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let limits = Limits::default();
    let mut inspect_request = InspectRequest::default();
    assert_eq!(
        listed_parts(inspect(&workbook, &inspect_request, &limits).unwrap()),
        parts
    );
    inspect_request.options.include_hidden = false;
    assert_eq!(
        listed_parts(inspect(&workbook, &inspect_request, &limits).unwrap()),
        ["workbook.xml", "shared-comments.xml", &visible_part]
    );
    let read_request = ReadRequest {
        sheet: "Hidden".into(),
        range: "A1".parse().unwrap(),
        cells_only: false,
        options: QueryOptions::default(),
    };
    let expected = read(&workbook, &read_request, &limits).unwrap();
    assert_eq!(
        listed_parts(expected.clone()),
        ["workbook.xml", "hidden.xml", "shared-comments.xml"]
    );
    // Single-item pages split each selected leaf's header, element, attribute
    // and text. The hidden/visible ownership filter still determines the total.
    let mut paged = read_request;
    paged.options.page_size = 1;
    let mut recovered = Vec::new();
    loop {
        let response = read(&workbook, &paged, &limits).unwrap();
        assert_eq!(response.start_index, recovered.len() as u64);
        assert_eq!(response.total_items, expected.total_items);
        recovered.extend(response.items);
        let Some(token) = response.continuation else {
            break;
        };
        paged.options.continuation = Some(token);
    }
    assert_eq!(
        serde_json::to_value(recovered).unwrap(),
        serde_json::to_value(expected.items).unwrap()
    );
}

#[test]
fn window_offsets_reject_invalid_pointer_escape_sequences() {
    let workbook = workbook();
    let limits = Limits::default();
    let mut request = InspectRequest::default();
    for (path, error) in [
        ("", None),
        ("/", None),
        ("/nested~0label/field~1name", None),
        ("/~01", None),
        ("/attributes~2", Some("invalid_offset")),
        ("/attributes~", Some("invalid_offset")),
        ("/~0~", Some("invalid_offset")),
        ("attributes", Some("invalid_offset")),
    ] {
        request.options.window_offsets = [(path.to_owned(), 0)].into();
        let actual = inspect(&workbook, &request, &limits)
            .err()
            .map(|error| error.code);
        assert_eq!(actual.as_deref(), error, "window pointer {path:?}");
    }
}

#[test]
fn literal_case_formula_cache_and_hidden_policy_are_explicit() {
    let mut workbook = workbook();
    workbook.sheets[0].rows.push(RowMetadata {
        row: 3,
        hidden: true,
        ..RowMetadata::default()
    });
    let formula = Cell {
        formula: Some(Box::new(Formula {
            text: "SUM(A1:A3)".into(),
            cache: CachedResult {
                value: Some(CellValue::Number(0.0)),
                raw: RawValue::Text("0".into()),
                ..CachedResult::default()
            },
            ..Formula::default()
        })),
        ..cell("C1", "unrelated")
    };
    workbook.sheets[0].cells.push(formula);
    let limits = Limits::default();
    assert_eq!(
        find(&workbook, &find_request("Alpha"), &limits)
            .unwrap()
            .total_items,
        1
    );
    let mut request = find_request("Alpha");
    request.case_sensitive = false;
    assert_eq!(find(&workbook, &request, &limits).unwrap().total_items, 2);
    request.options.include_hidden = false;
    assert_eq!(find(&workbook, &request, &limits).unwrap().total_items, 1);
    let mut request = find_request("SUM");
    assert_eq!(find(&workbook, &request, &limits).unwrap().total_items, 0);
    request.include_formulas = true;
    let found = find(&workbook, &request, &limits).unwrap();
    assert_eq!(
        found.items[0].data["matched_fields"],
        json!(["formula.text"])
    );
    let zero = find(&workbook, &find_request("0"), &limits).unwrap();
    assert_eq!(
        zero.items[0].data["matched_fields"],
        json!(["formula.cache.raw"])
    );
    assert!(zero.include_hidden);
    assert_eq!(zero.items[0].source.range.unwrap().to_string(), "C1");
}

#[test]
fn numeric_search_uses_raw_evidence_without_rounded_or_normalized_matches() {
    for raw in [
        "9007199254740993",
        "-9007199254740993",
        "1.2300",
        "1e3",
        "0",
        "-0.00",
        "9.007199254740993e15",
    ] {
        for cached in [false, true] {
            let mut cell = cell("A1", "unused");
            let value = Some(CellValue::Number(raw.parse().unwrap()));
            let evidence = RawValue::Text(raw.into());
            let field = if cached {
                cell.formula = Some(Box::new(Formula {
                    cache: CachedResult {
                        raw: evidence,
                        value,
                        ..CachedResult::default()
                    },
                    ..Formula::default()
                }));
                "formula.cache.raw"
            } else {
                cell.stored.value = value;
                cell.stored.raw_value = evidence;
                "stored.raw_value"
            };
            assert_eq!(
                FindMatcher::new(&find_request(raw), false)
                    .matching_fields(&cell)
                    .names()
                    .collect::<Vec<_>>(),
                [field]
            );
            for absent in ["9007199254740992", "1000", "1.23000"] {
                assert!(
                    FindMatcher::new(&find_request(absent), false)
                        .matching_fields(&cell)
                        .is_empty()
                );
            }
            let mut request = find_request("E15");
            assert!(
                FindMatcher::new(&request, false)
                    .matching_fields(&cell)
                    .is_empty()
            );
            request.case_sensitive = false;
            assert_eq!(
                FindMatcher::new(&request, false)
                    .matching_fields(&cell)
                    .names()
                    .count(),
                usize::from(raw.contains("e15"))
            );
        }
    }
}

#[test]
fn find_pager_preserves_page_bytes_and_validation() {
    let mut workbook = workbook();
    workbook.sheets[0].cells = vec![
        cell("A1", "needle"),
        cell("B1", "neighbor"),
        cell("A2", "NEEDLE"),
        cell("B2", "another neighbor"),
    ];
    let mut second = Sheet::new("sheet:2", "Other", 1, "sheet2.xml");
    second.cells = vec![cell("A1", "NEEDLE"), cell("B1", "needle")];
    workbook.sheets.push(second);
    let mut request = find_request("needle");
    request.case_sensitive = false;
    request.context_radius = 1;
    request.options.page_size = 2;
    request.options.expected_file_hash = Some(workbook.source.sha256.clone());

    let limits = Limits::default();
    let mut pager = FindPager::new(&workbook);
    let first = pager.find(&request, &limits).unwrap();
    assert_eq!(first.total_items, 4);
    request.options.continuation = first.continuation;
    let next = pager.find(&request, &limits).unwrap();
    let reference = find(&workbook, &request, &limits).unwrap();
    assert_eq!(
        serde_json::to_vec(&next).unwrap(),
        serde_json::to_vec(&reference).unwrap()
    );
    assert_eq!(next.items[0].source.sheet_id.as_deref(), Some("sheet:2"));
    let immediate_deadline = Limits {
        max_processing_millis: 0,
        ..Limits::default()
    };
    let skipped = pager.find(&request, &immediate_deadline).unwrap_err();
    assert_eq!(skipped.code, "processing_limit");
    let mut changed = request.clone();
    changed.query = "neighbor".into();
    assert_eq!(
        pager.find(&changed, &limits).unwrap_err().code,
        "changed_request"
    );
    changed = request.clone();
    changed.sheet = Some("Other".into());
    assert_eq!(
        pager.find(&changed, &limits).unwrap_err().code,
        "changed_request"
    );
    changed = request.clone();
    changed.include_formulas = true;
    assert_eq!(
        pager.find(&changed, &limits).unwrap_err().code,
        "changed_request"
    );
    changed = request.clone();
    changed.options.expected_file_hash = Some(FileHash::parse(&"cd".repeat(32)).unwrap());
    assert_eq!(
        pager.find(&changed, &limits).unwrap_err().code,
        "changed_input"
    );
    changed = request.clone();
    let request_hash = workbook_request_hash("find", &request, None, &workbook).unwrap();
    changed.options.continuation =
        Some(encode_cursor(&workbook, &request_hash, next.total_items).unwrap());
    assert_eq!(
        pager.find(&changed, &limits).unwrap_err().code,
        "invalid_continuation"
    );
    assert_eq!(
        serde_json::to_vec(&pager.find(&request, &limits).unwrap()).unwrap(),
        serde_json::to_vec(&reference).unwrap()
    );
}

#[test]
fn find_pager_can_replay_after_a_cached_match_exceeds_the_page_budget() {
    let mut workbook = workbook();
    workbook.sheets[0].cells = vec![cell("A1", "needle"), cell("A2", &"needle ".repeat(512))];
    let limits = Limits::default();
    let mut request = find_request("needle");
    request.options.page_size = 1;
    request.options.text_limit = 4_096;
    let reference = find(&workbook, &request, &limits).unwrap();
    request.options.max_output_bytes = serde_json::to_vec(&reference).unwrap().len() as u64 + 1;
    let mut pager = FindPager::new(&workbook);
    let first = pager.find(&request, &limits).unwrap();
    request.options.continuation = first.continuation.clone();
    assert_eq!(
        find(&workbook, &request, &limits).unwrap_err().code,
        "output_limit"
    );
    assert_eq!(
        pager.find(&request, &limits).unwrap_err().code,
        "output_limit"
    );
    request.options.continuation = None;
    assert_eq!(
        serde_json::to_vec(&pager.find(&request, &limits).unwrap()).unwrap(),
        serde_json::to_vec(&first).unwrap()
    );
}

#[test]
fn find_pager_tracks_sheet_selector_in_the_request() {
    let mut workbook = workbook();
    let mut second = Sheet::new("sheet:2", "Other", 1, "sheet2.xml");
    second.cells = vec![cell("C4", "alpha in Other"), cell("D4", "alpha in Other")];
    workbook.sheets.push(second);

    let mut request = find_request("alpha");
    request.case_sensitive = false;
    request.options.page_size = 1;
    request.sheet = Some("sheet:1".into());
    let limits = Limits::default();
    let mut pager = FindPager::new(&workbook);
    let first = pager.find_by_sheet_id(&request, &limits).unwrap();
    assert!(first.continuation.is_some());

    request.sheet = Some("Other".into());
    let other = pager.find(&request, &limits).unwrap();
    assert_eq!(other.items[0].source.sheet_id.as_deref(), Some("sheet:2"));
    assert_eq!(other.items[0].source.range.unwrap().to_string(), "C4");

    request.sheet = None;
    let range = "A1:D4".parse().unwrap();
    let first = pager
        .find_in_range(
            &request,
            &limits,
            SheetSelector::Id("sheet:1"),
            range,
            false,
        )
        .unwrap();
    let other = pager
        .find_in_range(
            &request,
            &limits,
            SheetSelector::Id("sheet:2"),
            range,
            false,
        )
        .unwrap();
    assert_eq!(other.items[0].source.sheet_id.as_deref(), Some("sheet:2"));
    assert!(first.continuation.is_some());
    request.options.continuation = first.continuation;
    let stale = pager
        .find_in_range(
            &request,
            &limits,
            SheetSelector::Id("sheet:2"),
            range,
            false,
        )
        .unwrap_err();
    assert_eq!(stale.code, "changed_request");
}

#[test]
fn case_insensitive_find_preserves_the_three_formula_match_fields_in_order() {
    let mut workbook = workbook();
    let mut evidence = cell("A2", "unused");
    evidence.formula = Some(Box::new(Formula {
        text: "NEEDLE()".into(),
        cache: CachedResult {
            value: Some(CellValue::String("NEEDLE cached".into())),
            ..CachedResult::default()
        },
        derived_expression: Some(DerivedContent {
            kind: "generated_formula".into(),
            value: json!("Needle()"),
            provenance: DerivationProvenance {
                method: "test".into(),
                version: None,
                sources: Vec::new(),
                assumptions: Vec::new(),
            },
        }),
        ..Formula::default()
    }));
    workbook.sheets[0].cells = vec![cell("A1", "needle"), evidence];
    let mut request = find_request("needle");
    request.case_sensitive = false;
    request.include_formulas = true;
    request.options.page_size = 1;
    let limits = Limits::default();
    let mut pager = FindPager::new(&workbook);
    request.options.continuation = pager.find(&request, &limits).unwrap().continuation;
    let response = pager.find(&request, &limits).unwrap();
    assert_eq!(
        response.items[0].data["matched_fields"],
        json!([
            "formula.cache.value",
            "formula.text",
            "formula.derived_expression.value"
        ])
    );
}

#[test]
fn calendar_find_requires_saved_numbers_and_verified_formats_and_respects_visibility() {
    let mut book = workbook();
    book.date_system = DateSystem::Excel1900;
    let numeric = |address: &str, format, origin| {
        let mut cell = Cell::new(
            address.parse().unwrap(),
            StoredCell {
                value: Some(CellValue::Number(59.0)),
                raw_value: RawValue::Text("59".into()),
                ..StoredCell::default()
            },
        );
        cell.style = Some(CellStyle {
            number_format_id: Some(format),
            number_format_origin: origin,
            ..CellStyle::default()
        });
        cell
    };
    let mut verified = numeric("A1", 14, NumberFormatOrigin::BuiltIn);
    verified.comments.push(Comment {
        source_part: "xl/comments1.xml".into(),
        text: "Reviewed 1900-02-28".into(),
        author: None,
        rich_text: None,
    });
    let mut missing_cache = numeric("E1", 14, NumberFormatOrigin::BuiltIn);
    missing_cache.formula = Some(Box::new(Formula::default()));
    book.sheets[0].cells = vec![
        verified,
        numeric("B1", 14, NumberFormatOrigin::Unresolved),
        numeric("C1", 20, NumberFormatOrigin::BuiltIn),
        numeric("D1", 46, NumberFormatOrigin::BuiltIn),
        missing_cache,
        numeric("A2", 14, NumberFormatOrigin::BuiltIn),
    ];
    book.sheets[0].rows.push(RowMetadata {
        row: 2,
        hidden: true,
        style_index: None,
        attributes: Default::default(),
    });
    let limits = Limits::default();
    let mut request = find_request("1900-02-28");
    let response = find_with_calendar_dates(&book, &request, &limits, None, true, true).unwrap();
    assert_eq!(response.items.len(), 3);
    for (item, address) in response.items[..2].iter().zip(["A1", "A2"]) {
        assert_eq!(item.source.range.unwrap().to_string(), address);
        assert_eq!(item.data["calendar_date"], "1900-02-28");
    }
    assert_eq!(response.items[2].kind, "annotation_match");
    assert_eq!(response.items[2].data["text"], "Reviewed 1900-02-28");
    assert!(response.items[2].data.get("calendar_date").is_none());

    request.options.include_hidden = false;
    let response = find_with_calendar_dates(&book, &request, &limits, None, false, false).unwrap();
    assert_eq!(response.items.len(), 1);
    assert_eq!(response.items[0].source.range.unwrap().to_string(), "A1");
    book.date_system = DateSystem::Unknown;
    let response = find_with_calendar_dates(&book, &request, &limits, None, false, false).unwrap();
    assert!(response.items.is_empty());
}

#[test]
fn nfc_find_matches_lowercased_formulas_and_annotations_with_original_evidence() {
    let mut workbook = workbook();
    let mut evidence = cell("A1", "unused");
    let saved = "J\u{30c}";
    evidence.formula = Some(Box::new(Formula {
        text: saved.into(),
        cache: CachedResult {
            value: Some(CellValue::String(saved.into())),
            ..CachedResult::default()
        },
        derived_expression: Some(DerivedContent {
            kind: "generated_formula".into(),
            value: json!(saved),
            provenance: DerivationProvenance {
                method: "test".into(),
                version: None,
                sources: Vec::new(),
                assumptions: Vec::new(),
            },
        }),
        ..Formula::default()
    }));
    evidence.comments.push(Comment {
        source_part: "xl/comments1.xml".into(),
        text: saved.into(),
        author: None,
        rich_text: None,
    });
    workbook.sheets[0].cells = vec![evidence];

    let mut request = find_request("ǰ");
    request.include_formulas = true;
    let limits = Limits::default();
    assert_eq!(
        find_with_nfc(&workbook, &request, &limits, None, true)
            .unwrap()
            .total_items,
        0
    );
    request.case_sensitive = false;
    assert_eq!(
        find_with_annotations(&workbook, &request, &limits, None)
            .unwrap()
            .total_items,
        0
    );

    let response = find_with_nfc(&workbook, &request, &limits, None, true).unwrap();
    let [cell, annotation] = response.items.as_slice() else {
        panic!("expected a formula match and a comment match");
    };
    assert_eq!(
        cell.data["matched_fields"],
        json!([
            "formula.cache.value",
            "formula.text",
            "formula.derived_expression.value"
        ])
    );
    assert_eq!(cell.data["cell"]["formula"]["text"], saved);
    assert_eq!(
        cell.data["cell"]["formula"]["cache"]["value"]["value"],
        saved
    );
    assert_eq!(
        cell.data["cell"]["formula"]["derived_expression"]["value"],
        saved
    );
    assert_eq!(annotation.kind, "annotation_match");
    assert_eq!(annotation.data["text"], saved);
    assert_eq!(annotation.data["source_part"], "xl/comments1.xml");
    assert_eq!(annotation.source.range, Some("A1".parse().unwrap()));
}

#[test]
fn nfc_find_keeps_compatibility_characters_distinct() {
    let mut workbook = workbook();
    workbook.sheets[0].cells = vec![cell("A1", "ｶ"), cell("B1", "カ")];
    let request = find_request("カ");
    let response = find_with_nfc(&workbook, &request, &Limits::default(), None, false).unwrap();
    assert_eq!(response.total_items, 1);
    assert_eq!(response.items[0].source.range, Some("B1".parse().unwrap()));
}

#[test]
fn nfc_find_binds_an_explicit_sheet_to_the_continuation() {
    let mut workbook = workbook();
    let mut other = Sheet::new("sheet:2", "Other", 1, "other.xml");
    other.cells = vec![cell("D1", "alpha"), cell("E1", "alpha")];
    workbook.sheets.push(other);

    let limits = Limits::default();
    let mut request = find_request("alpha");
    request.case_sensitive = false;
    request.sheet = Some("Other".into());
    request.options.page_size = 1;
    let selector = Some(SheetSelector::Id("sheet:1"));
    let first = find_with_nfc(&workbook, &request, &limits, selector, false).unwrap();
    assert_eq!(first.items[0].source.range, Some("B1".parse().unwrap()));
    request.options.continuation = Some(first.continuation.unwrap());

    let second = find_with_nfc(&workbook, &request, &limits, selector, false).unwrap();
    assert_eq!(second.items[0].source.range, Some("A3".parse().unwrap()));
    let other = Some(SheetSelector::Id("sheet:2"));
    let error = find_with_nfc(&workbook, &request, &limits, other, false).unwrap_err();
    assert_eq!(error.code, "changed_request");
}

#[test]
fn raw_numeric_matches_preserve_hidden_filter_and_pagination() {
    let mut workbook = workbook();
    workbook.sheets[0].cells.clear();
    for address in ["A1", "B1", "A2"] {
        let mut cell = cell(address, "unused");
        cell.stored.value = Some(CellValue::Number(9007199254740992.0));
        cell.stored.raw_value = RawValue::Text("9007199254740993".into());
        workbook.sheets[0].cells.push(cell);
    }
    workbook.sheets[0].rows.push(RowMetadata {
        row: 2,
        hidden: true,
        ..RowMetadata::default()
    });
    let limits = Limits::default();
    let mut request = find_request("9007199254740993");
    assert_eq!(find(&workbook, &request, &limits).unwrap().total_items, 3);
    request.options.include_hidden = false;
    request.options.page_size = 1;
    let first = find(&workbook, &request, &limits).unwrap();
    assert_eq!(first.total_items, 2);
    assert_eq!(first.items[0].source.range.unwrap().to_string(), "A1");
    request.options.continuation = first.continuation;
    let second = find(&workbook, &request, &limits).unwrap();
    assert_eq!(second.items[0].source.range.unwrap().to_string(), "B1");
    assert!(second.continuation.is_none());
}

#[test]
fn missing_numeric_evidence_and_non_numeric_values_keep_their_types() {
    let request = find_request("0");
    let mut matcher = FindMatcher::new(&request, false);
    for raw in [RawValue::Missing, RawValue::Empty] {
        let mut cell = cell("A1", "0");
        cell.formula = Some(Box::new(Formula {
            cache: CachedResult {
                raw,
                value: Some(CellValue::Number(0.0)),
                ..CachedResult::default()
            },
            ..Formula::default()
        }));
        assert!(matcher.matching_fields(&cell).is_empty());
        cell.formula.as_mut().unwrap().cache.value = None;
        assert!(matcher.matching_fields(&cell).is_empty());
        cell.stored.raw_value = cell.formula.as_ref().unwrap().cache.raw.clone();
        cell.stored.value = Some(CellValue::Number(0.0));
        cell.formula = None;
        assert!(matcher.matching_fields(&cell).is_empty());
    }
    for value in [
        CellValue::String("0".into()),
        CellValue::Error("#DIV/0!".into()),
    ] {
        let mut cell = cell("A1", "unrelated");
        cell.stored.value = Some(value.clone());
        assert_eq!(
            matcher.matching_fields(&cell).names().collect::<Vec<_>>(),
            ["stored.value"]
        );
        cell.formula = Some(Box::new(Formula {
            cache: CachedResult {
                value: Some(value),
                ..CachedResult::default()
            },
            ..Formula::default()
        }));
        assert_eq!(
            matcher.matching_fields(&cell).names().collect::<Vec<_>>(),
            ["formula.cache.value"]
        );
    }
}

#[test]
fn pagination_recovers_every_hit_and_rejects_changed_input_and_request() {
    let workbook = workbook();
    let limits = Limits::default();
    let mut request = find_request("a");
    request.case_sensitive = false;
    request.options.page_size = 1;
    let first = find(&workbook, &request, &limits).unwrap();
    assert_eq!(first.total_items, 3);
    assert_eq!(first.response_status, ResponseStatus::Truncated);
    assert_eq!(
        find(&workbook, &request, &limits).unwrap().continuation,
        first.continuation
    );
    request.options.continuation = first.continuation.clone();
    let second = find(&workbook, &request, &limits).unwrap();
    assert_eq!(second.start_index, 1);
    assert_ne!(first.items[0].source.range, second.items[0].source.range);
    let mut changed = workbook.clone();
    changed.source.sha256 = FileHash::parse(&"cd".repeat(32)).unwrap();
    assert_eq!(
        find(&changed, &request, &limits).unwrap_err().code,
        "changed_input"
    );
    request.options.include_hidden = false;
    assert_eq!(
        find(&workbook, &request, &limits).unwrap_err().code,
        "changed_request"
    );
    request.options.include_hidden = true;
    request.query = "Alpha".into();
    assert_eq!(
        find(&workbook, &request, &limits).unwrap_err().code,
        "changed_request"
    );
    let read_request = ReadRequest {
        cells_only: false,
        options: request.options.clone(),
        sheet: "sheet:1".into(),
        range: "A1:C3".parse().unwrap(),
    };
    assert_eq!(
        read(&workbook, &read_request, &limits).unwrap_err().code,
        "changed_request"
    );
}

#[test]
fn whole_sheet_read_is_sparse_and_preserves_partial_extraction_status() {
    let mut workbook = workbook();
    workbook.extraction_status = ExtractionStatus::Partial;
    let response = read(
        &workbook,
        &ReadRequest {
            cells_only: false,
            options: QueryOptions::default(),
            sheet: "사업비".into(),
            range: "A1:XFD1048576".parse().unwrap(),
        },
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(response.extraction_status, ExtractionStatus::Partial);
    assert_eq!(response.response_status, ResponseStatus::Complete);
    let cells: Vec<_> = response
        .items
        .iter()
        .filter(|item| item.kind == "cell")
        .collect();
    assert_eq!(cells.len(), 4);
    assert_eq!(
        cells.last().unwrap().source.range.unwrap().to_string(),
        "XFD1048576"
    );
}

#[test]
fn unicode_text_windows_reconstruct_original_without_splitting_utf8() {
    let mut workbook = workbook();
    let original = "사업비🙂日本語\n한글😀끝";
    workbook.sheets[0].cells = vec![cell("A1", original)];
    let mut request = ReadRequest {
        cells_only: false,
        options: QueryOptions {
            text_limit: 4,
            expected_file_hash: Some(workbook.source.sha256.clone()),
            ..QueryOptions::default()
        },
        sheet: "sheet:1".into(),
        range: "A1".parse().unwrap(),
    };
    let mut reconstructed = String::new();
    loop {
        let response = read(&workbook, &request, &Limits::default()).unwrap();
        let item = response
            .items
            .iter()
            .find(|item| item.kind == "cell")
            .unwrap();
        assert_eq!(item.data["stored"]["value"]["type"], "string");
        assert_eq!(item.data["address"], "A1");
        reconstructed.push_str(item.data["stored"]["value"]["value"].as_str().unwrap());
        let window = item
            .text_windows
            .iter()
            .find(|window| window.path == "/stored/value/value")
            .unwrap();
        match window.next_offset {
            Some(offset) => request.options.text_offset = offset,
            None => break,
        }
    }
    assert_eq!(reconstructed, original);
}

#[test]
fn tiny_text_windows_never_damage_nested_source_references_or_tags() {
    let mut workbook = workbook();
    let source = workbook.source_ref("sheet:1", "XFD1048576".parse().unwrap());
    workbook.sheets[0].cells[0].derived.push(DerivedContent {
        kind: "display_text".into(),
        value: json!("a long generated string"),
        provenance: DerivationProvenance {
            method: "test".into(),
            version: None,
            sources: vec![source.clone()],
            assumptions: Vec::new(),
        },
    });
    let response = read(
        &workbook,
        &ReadRequest {
            cells_only: false,
            options: QueryOptions {
                text_limit: 1,
                ..QueryOptions::default()
            },
            sheet: "sheet:1".into(),
            range: "A1".parse().unwrap(),
        },
        &Limits::default(),
    )
    .unwrap();
    let cell = response
        .items
        .iter()
        .find(|item| item.kind == "cell")
        .unwrap();
    assert_eq!(cell.source.file_hash, source.file_hash);
    let nested: SourceRef =
        serde_json::from_value(cell.data["derived"][0]["provenance"]["sources"][0].clone())
            .unwrap();
    assert_eq!(nested, source);
    assert_eq!(cell.data["stored"]["value"]["type"], "string");
    assert_eq!(cell.data["stored"]["raw_value"]["state"], "text");
}

#[test]
fn exact_json_byte_budget_and_canonical_failure_are_observable() {
    let workbook = workbook();
    let limits = Limits::default();
    let mut request = find_request("총사업비");
    let response = find(&workbook, &request, &limits).unwrap();
    let bytes = bounded_json(&response, limits.max_output_bytes).unwrap();
    request.options.max_output_bytes = bytes.len() as u64;
    assert_eq!(
        bounded_json(
            &find(&workbook, &request, &limits).unwrap(),
            bytes.len() as u64
        )
        .unwrap()
        .len(),
        bytes.len()
    );
    request.options.max_output_bytes -= 1;
    assert_eq!(
        find(&workbook, &request, &limits).unwrap_err().code,
        "output_limit"
    );
    assert_eq!(
        bounded_json(&workbook, 100).unwrap_err().code,
        "output_limit"
    );
    assert_eq!(bounded_json(&workbook, 0).unwrap_err().code, "output_limit");
}

#[test]
fn exact_budget_counts_item_separators_and_resumes_after_trimming() {
    let workbook = workbook();
    let limits = Limits::default();
    let mut request = ReadRequest {
        cells_only: true,
        options: QueryOptions::default(),
        sheet: "sheet:1".into(),
        range: "A1:XFD1048576".parse().unwrap(),
    };
    let full = read(&workbook, &request, &limits).unwrap();
    let complete_bytes = bounded_json(&full, limits.max_output_bytes).unwrap();
    request.options.max_output_bytes = complete_bytes.len() as u64;
    let exact = read(&workbook, &request, &limits).unwrap();
    assert_eq!(
        bounded_json(&exact, request.options.max_output_bytes).unwrap(),
        complete_bytes
    );

    request.options.max_output_bytes -= 1;
    let first = read(&workbook, &request, &limits).unwrap();
    assert!(!first.items.is_empty());
    bounded_json(&first, request.options.max_output_bytes).unwrap();
    request.options.continuation = Some(first.continuation.unwrap());
    let next = read(&workbook, &request, &limits).unwrap();
    assert_eq!(next.start_index, first.items.len() as u64);
    assert_eq!(
        next.items[0].source.range,
        full.items[first.items.len()].source.range
    );
}

#[test]
fn full_width_pages_recover_sparse_cells_and_metadata_after_byte_trimming() {
    let mut workbook = workbook();
    let text = "한글".repeat(96);
    workbook.sheets[0].cells = vec![
        cell("A1", &"한글".repeat(128)),
        cell("C3", &text),
        cell("XFD1048576", &text),
    ];
    let limits = Limits::default();
    let mut request = ReadRequest {
        cells_only: false,
        options: QueryOptions::default(),
        sheet: "sheet:1".into(),
        range: "A1:XFD1048576".parse().unwrap(),
    };
    let complete = read(&workbook, &request, &limits).unwrap();
    let page_size = request.options.page_size;
    request.options.page_size = 1;
    let one = read(&workbook, &request, &limits).unwrap();
    request.options.max_output_bytes =
        bounded_json(&one, limits.max_output_bytes).unwrap().len() as u64;
    request.options.page_size = page_size;

    let mut reader = RangeReader::new(&workbook);
    let mut recovered = Vec::new();
    loop {
        let page = reader.read(&request, &limits).unwrap();
        assert_eq!(page.start_index, recovered.len() as u64);
        assert_eq!(page.total_items, complete.total_items);
        assert!(!page.items.is_empty());
        let encoded = bounded_json(&page, request.options.max_output_bytes).unwrap();
        if recovered.is_empty() {
            assert_eq!(page.items.len(), 1);
            assert_eq!(encoded.len() as u64, request.options.max_output_bytes);
        }
        recovered.extend(page.items);
        match page.continuation {
            Some(next) => request.options.continuation = Some(next),
            None => break,
        }
    }
    assert_eq!(
        serde_json::to_value(&recovered).unwrap(),
        serde_json::to_value(&complete.items).unwrap()
    );
    assert_eq!(recovered[2].source.range.unwrap().to_string(), "XFD1048576");
    assert_eq!(recovered[3].kind, "workbook");
}

#[test]
fn narrow_read_prioritizes_cells_and_recovers_all_metadata_within_budget() {
    let mut workbook = workbook();
    let diagnostic_source = SourceRef {
        file_hash: FileHash::parse(&"ef".repeat(32)).unwrap(),
        sheet_id: workbook.sheets[0].id.clone(),
        range: "B2".parse().unwrap(),
    };
    for index in 0..150 {
        let mut diagnostic = Diagnostic::new(
            format!("fixture_{index}"),
            Severity::Info,
            "Workbook metadata remains recoverable after the requested cells",
        );
        if index == 0 {
            diagnostic.source = Some(diagnostic_source.clone());
        }
        workbook.diagnostics.push(diagnostic);
    }
    workbook.sheets[0].rows.push(RowMetadata {
        row: 1,
        ..RowMetadata::default()
    });
    workbook.sheets[0]
        .unattached_comments
        .push(UnattachedComment {
            address: "B1".parse().unwrap(),
            comment: Comment {
                rich_text: None,
                author: None,
                text: "retained comment".into(),
                source_part: "xl/comments1.xml".into(),
            },
        });
    let limits = Limits::default();
    let mut request = ReadRequest {
        cells_only: false,
        options: QueryOptions {
            page_size: 1,
            max_output_bytes: 4096,
            ..QueryOptions::default()
        },
        sheet: "sheet:1".into(),
        range: "B1".parse().unwrap(),
    };
    let first = read(&workbook, &request, &limits).unwrap();
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].kind, "cell");
    assert_eq!(first.items[0].source.range, Some(request.range));
    assert_eq!(first.items[0].data["stored"]["value"]["value"], "Alpha");
    assert_eq!(first.response_status, ResponseStatus::Truncated);
    assert_eq!(
        first.continuation,
        read(&workbook, &request, &limits).unwrap().continuation
    );

    // An unpaged request supplies the exact expected evidence sequence.
    let mut unpaged = request.clone();
    unpaged.options.page_size = 1000;
    unpaged.options.max_output_bytes = limits.max_output_bytes;
    let expected = read(&workbook, &unpaged, &limits).unwrap();
    assert!(expected.continuation.is_none());
    assert_eq!(expected.total_items, 155);
    let mut recovered = Vec::new();
    loop {
        let response = read(&workbook, &request, &limits).unwrap();
        assert_eq!(response.start_index, recovered.len() as u64);
        assert_eq!(response.total_items, expected.total_items);
        bounded_json(&response, request.options.max_output_bytes).unwrap();
        recovered.extend(response.items);
        match response.continuation {
            Some(token) => request.options.continuation = Some(token),
            None => break,
        }
    }
    assert_eq!(
        serde_json::to_value(&recovered).unwrap(),
        serde_json::to_value(&expected.items).unwrap()
    );
    assert_eq!(recovered[1].kind, "workbook");
    let cited_diagnostic = recovered
        .iter()
        .find(|item| item.kind == "diagnostic" && item.data["code"] == "fixture_0")
        .unwrap();
    assert_eq!(
        cited_diagnostic.source.file_hash,
        diagnostic_source.file_hash
    );
    assert_eq!(
        cited_diagnostic.source.sheet_id.as_deref(),
        Some(diagnostic_source.sheet_id.as_str())
    );
    assert_eq!(cited_diagnostic.source.range, Some(diagnostic_source.range));
    assert_eq!(
        recovered
            .iter()
            .filter(|item| item.kind == "diagnostic")
            .count(),
        150
    );
    assert_eq!(recovered.last().unwrap().kind, "unattached_comment");

    request.options.continuation = first.continuation;
    let mut changed = workbook.clone();
    changed.source.sha256 = FileHash::parse(&"cd".repeat(32)).unwrap();
    assert_eq!(
        read(&changed, &request, &limits).unwrap_err().code,
        "changed_input"
    );
    request.range = "A1:B1".parse().unwrap();
    assert_eq!(
        read(&workbook, &request, &limits).unwrap_err().code,
        "changed_request"
    );
}

#[test]
fn read_rejects_metadata_first_continuation() {
    let workbook = workbook();
    let mut request = ReadRequest {
        cells_only: false,
        options: QueryOptions {
            page_size: 1,
            ..QueryOptions::default()
        },
        sheet: "sheet:1".into(),
        range: "A1".parse().unwrap(),
    };
    let mut legacy_request = serde_json::to_value(&request).unwrap();
    legacy_request["options"]
        .as_object_mut()
        .unwrap()
        .remove("continuation");
    let legacy_binding = json!({ "operation": "read", "request": legacy_request });
    let legacy_hash = hex::encode(Sha256::digest(serde_json::to_vec(&legacy_binding).unwrap()));
    request.options.continuation = Some(encode_cursor(&workbook, &legacy_hash, 1).unwrap());
    assert_eq!(
        read(&workbook, &request, &Limits::default())
            .unwrap_err()
            .code,
        "changed_request"
    );
}

#[test]
fn page_boundaries_recover_all_metadata_and_unattached_comments() {
    let mut workbook = workbook();
    workbook.sheets[0]
        .unattached_comments
        .push(UnattachedComment {
            address: "E5".parse().unwrap(),
            comment: Comment {
                rich_text: None,
                author: None,
                text: "orphan note".into(),
                source_part: "xl/comments1.xml".into(),
            },
        });
    let mut request = ReadRequest {
        cells_only: false,
        options: QueryOptions {
            page_size: 1,
            ..QueryOptions::default()
        },
        sheet: "sheet:1".into(),
        range: "A1:F5".parse().unwrap(),
    };
    let mut kinds = Vec::new();
    let mut references = Vec::new();
    loop {
        let response = read(&workbook, &request, &Limits::default()).unwrap();
        kinds.extend(response.items.iter().map(|item| item.kind.clone()));
        references.extend(
            response
                .items
                .iter()
                .filter(|item| item.kind == "cell")
                .map(|item| item.source.range.unwrap().to_string()),
        );
        if let Some(continuation) = response.continuation {
            request.options.continuation = Some(continuation);
        } else {
            break;
        }
    }
    assert!(kinds.contains(&"unattached_comment".into()));
    assert_eq!(references, ["A1", "B1", "A3"]);
}

#[test]
fn read_pages_unsorted_cells_in_coordinate_order_and_keeps_equal_address_order() {
    let mut workbook = workbook();
    let sheet = &mut workbook.sheets[0];
    sheet.cells = vec![
        cell("A4", "outside"),
        cell("B2", "first B2"),
        cell("A2", "A2"),
        cell("A1", "hidden"),
        cell("B2", "second B2"),
        cell("B3", "B3"),
        cell("C2", "hidden column"),
        cell("D2", "outside narrow range"),
        cell("A10", "outside"),
    ];
    sheet.rows.push(RowMetadata {
        row: 1,
        hidden: true,
        ..RowMetadata::default()
    });
    sheet.columns.push(ColumnMetadata {
        first: 3,
        last: 3,
        hidden: true,
        ..ColumnMetadata::default()
    });
    let mut request = ReadRequest {
        cells_only: true,
        options: QueryOptions {
            page_size: 2,
            include_hidden: false,
            ..QueryOptions::default()
        },
        sheet: "sheet:1".into(),
        range: "A1:C3".parse().unwrap(),
    };
    let limits = Limits::default();
    let mut cached = RangeReader::new(&workbook);
    let cases: &[(&str, bool, &[&str])] = &[
        ("A1:C3", false, &["A2", "first B2", "second B2", "B3"]),
        (
            "A1:XFD3",
            false,
            &["A2", "first B2", "second B2", "outside narrow range", "B3"],
        ),
        (
            "A1:XFD3",
            true,
            &[
                "hidden",
                "A2",
                "first B2",
                "second B2",
                "hidden column",
                "outside narrow range",
                "B3",
            ],
        ),
    ];
    for &(range, include_hidden, expected) in cases {
        request.range = range.parse().unwrap();
        request.options.include_hidden = include_hidden;
        request.options.continuation = None;
        for (index, expected_chunk) in expected.chunks(2).enumerate() {
            let page = read(&workbook, &request, &limits).unwrap();
            let cached_page = cached.read(&request, &limits).unwrap();
            assert_eq!(
                bounded_json(&cached_page, request.options.max_output_bytes).unwrap(),
                bounded_json(&page, request.options.max_output_bytes).unwrap()
            );
            assert_eq!(page.total_items, expected.len() as u64);
            assert_eq!(page.start_index, (index * 2) as u64);
            let values: Vec<_> = page
                .items
                .iter()
                .map(|item| item.data["stored"]["value"]["value"].as_str().unwrap())
                .collect();
            assert_eq!(values, expected_chunk);
            assert_eq!(
                page.continuation.is_some(),
                index * 2 + expected_chunk.len() < expected.len()
            );
            request.options.continuation = page.continuation;
        }
    }

    let expired = Limits {
        max_processing_millis: 0,
        ..limits.clone()
    };
    let error = cached.read(&request, &expired).unwrap_err();
    assert_eq!(error.code, "processing_limit");

    request.options = QueryOptions::default();
    let page = cached.read(&request, &limits).unwrap();
    assert_eq!(page.total_items, 7);
}

#[test]
fn inspect_without_previews_keeps_the_correct_visible_cell_count() {
    let mut workbook = workbook();
    let sheet = &mut workbook.sheets[0];
    sheet.rows.push(RowMetadata {
        row: 3,
        hidden: true,
        ..RowMetadata::default()
    });
    sheet.columns.push(ColumnMetadata {
        first: 2,
        last: 2,
        hidden: true,
        ..ColumnMetadata::default()
    });
    for (include_hidden, expected) in [(true, 4), (false, 2)] {
        let request = InspectRequest {
            options: QueryOptions {
                include_hidden,
                ..QueryOptions::default()
            },
            preview_cells: 0,
        };
        let response = inspect(&workbook, &request, &Limits::default()).unwrap();
        let policy = response
            .items
            .iter()
            .find(|item| item.kind == "preview_policy")
            .unwrap();
        assert_eq!(policy.data["eligible_stored_cells"], expected);
        assert_eq!(policy.data["preview_cells"], 0);
        assert!(
            response
                .items
                .iter()
                .all(|item| item.kind != "preview_cell")
        );
    }
}

#[test]
fn visibility_index_preserves_unsorted_overlapping_hidden_definitions() {
    let mut sheet = workbook().sheets.remove(0);
    sheet.rows = [(8, true), (2, true), (8, false), (2, true), (4, false)]
        .into_iter()
        .map(|(row, hidden)| RowMetadata {
            row,
            hidden,
            ..RowMetadata::default()
        })
        .collect();
    sheet.columns = [
        (5, 8, true),
        (2, 4, true),
        (4, 6, false),
        (3, 5, true),
        (10, 10, true),
        (12, 14, true),
    ]
    .into_iter()
    .map(|(first, last, hidden)| ColumnMetadata {
        first,
        last,
        hidden,
        ..ColumnMetadata::default()
    })
    .collect();
    for (default_hidden, explicit_rows) in [
        (false, [false, true, false, true]),
        (true, [true, true, false, true]),
    ] {
        sheet.rows_hidden_by_default = default_hidden;
        let index = VisibilityIndex::new(&sheet, false, || Ok(())).unwrap();
        assert_eq!([1, 2, 4, 8].map(|row| index.row_hidden(row)), explicit_rows);
        assert_eq!(index.hidden_columns, [(2, 8), (10, 10), (12, 14)]);
        for row in 1..=10 {
            for column in 1..=16 {
                let address = CellAddress::new(row, column).unwrap();
                assert_eq!(
                    index.address_visible(address),
                    !sheet.is_row_hidden(row) && !sheet.is_column_hidden(column)
                );
            }
        }
        for range in ["A2:P2", "B1:H8", "A1:I8", "B1:I8", "J1:J10", "K1:L8"] {
            let range: CellRange = range.parse().unwrap();
            let expected = (range.start().row()..=range.end().row()).any(|row| {
                (range.start().column()..=range.end().column())
                    .any(|column| !sheet.is_row_hidden(row) && !sheet.is_column_hidden(column))
            });
            assert_eq!(index.range_has_visible_coordinate(range), expected);
        }
        assert_eq!(
            index.range_has_visible_coordinate("A9:XFD1048576".parse().unwrap()),
            !default_hidden
        );
    }
    let included = VisibilityIndex::new(&sheet, true, || Ok(())).unwrap();
    assert!(included.address_visible("B2".parse().unwrap()));
    assert!(included.range_has_visible_coordinate("B2".parse().unwrap()));
}

#[test]
fn visibility_index_checks_each_build_step_and_stops_at_a_cooperative_deadline() {
    let mut sheet = workbook().sheets.remove(0);
    sheet.rows = (1..=10_000)
        .map(|row| RowMetadata {
            row,
            ..RowMetadata::default()
        })
        .collect();
    sheet.columns = (1..=10_000)
        .rev()
        .map(|column| ColumnMetadata {
            first: column,
            last: column,
            hidden: true,
            ..ColumnMetadata::default()
        })
        .collect();
    let mut checks = 0;
    let index = VisibilityIndex::new(&sheet, false, || {
        checks += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(checks, sheet.rows.len() + 2 * sheet.columns.len() + 2);
    assert!(!index.row_hidden(1));
    assert_eq!(index.hidden_columns, [(1, 10_000)]);
    for stop_after in [1, 5_000, 15_000, 25_000] {
        let mut checks = 0;
        let result = VisibilityIndex::new(&sheet, false, || {
            checks += 1;
            if checks == stop_after {
                Err(QueryError::new("processing_limit", "simulated deadline"))
            } else {
                Ok(())
            }
        });
        assert!(matches!(result, Err(error) if error.code == "processing_limit"));
        assert_eq!(checks, stop_after);
    }
}

#[test]
fn preview_character_cap_is_enforced_without_limiting_read_or_find() {
    let mut workbook = workbook();
    let original = "가🙂나다라끝";
    workbook.sheets[0].cells = vec![cell("A1", original)];
    let mut limits = Limits {
        max_preview_chars: 2,
        ..Limits::default()
    };
    let mut request = InspectRequest {
        options: QueryOptions {
            text_limit: 2,
            expected_file_hash: Some(workbook.source.sha256.clone()),
            ..QueryOptions::default()
        },
        preview_cells: 1,
    };
    let mut recovered = String::new();
    loop {
        let response = inspect(&workbook, &request, &limits).unwrap();
        let preview = response
            .items
            .iter()
            .find(|item| item.kind == "preview_cell")
            .unwrap();
        recovered.push_str(preview.data["stored"]["value"]["value"].as_str().unwrap());
        let window = preview
            .text_windows
            .iter()
            .find(|window| window.path == "/stored/value/value")
            .unwrap();
        assert_eq!(window.returned_chars, 2);
        if let Some(offset) = window.next_offset {
            request.options.text_offset = offset;
        } else {
            break;
        }
    }
    assert_eq!(recovered, original);
    request.options.text_limit = 3;
    let error = inspect(&workbook, &request, &limits).unwrap_err();
    assert_eq!(error.code, "invalid_limit");
    assert!(error.message.contains("max_preview_chars"));
    limits.max_preview_chars = 0;
    request.options = QueryOptions::default();
    assert_eq!(
        inspect(&workbook, &request, &limits).unwrap_err().code,
        "invalid_limit"
    );
    request.preview_cells = 0;
    let inventory = inspect(&workbook, &request, &limits).unwrap();
    assert!(
        inventory
            .items
            .iter()
            .all(|item| item.kind != "preview_cell")
    );
    let response = read(
        &workbook,
        &ReadRequest {
            cells_only: false,
            options: QueryOptions::default(),
            sheet: "sheet:1".into(),
            range: "A1".parse().unwrap(),
        },
        &limits,
    )
    .unwrap();
    let read_cell = response
        .items
        .iter()
        .find(|item| item.kind == "cell")
        .unwrap();
    assert_eq!(read_cell.data["stored"]["value"]["value"], original);
    let response = find(&workbook, &find_request("🙂"), &limits).unwrap();
    assert_eq!(
        response.items[0].data["cell"]["stored"]["value"]["value"],
        original
    );
}
#[test]
fn cells_only_preserves_cells_context_and_visibility_without_metadata() {
    let mut book = workbook();
    book.date_system = DateSystem::Excel1904;
    book.sheets[0].rows.push(RowMetadata {
        row: 3,
        hidden: true,
        ..Default::default()
    });
    let mut request = ReadRequest {
        cells_only: false,
        options: QueryOptions::default(),
        sheet: "sheet:1".into(),
        range: "A1:XFD1048576".parse().unwrap(),
    };
    let full = read(&book, &request, &Limits::default()).unwrap();
    // Default request serialization stays compatible with previous cursors.
    assert!(
        serde_json::to_value(&request)
            .unwrap()
            .get("cells_only")
            .is_none()
    );
    request.cells_only = true;
    let compact = read(&book, &request, &Limits::default()).unwrap();
    assert_eq!(compact.items.len(), 4);
    assert!(compact.items.iter().all(|item| item.kind == "cell"));
    let full_cells: Vec<_> = full
        .items
        .iter()
        .filter(|item| item.kind == "cell")
        .map(|item| serde_json::to_value(item).unwrap())
        .collect();
    assert_eq!(
        serde_json::to_value(&compact.items).unwrap(),
        serde_json::to_value(full_cells).unwrap()
    );
    assert_eq!(
        compact.read_scope.as_ref().unwrap().date_system,
        DateSystem::Excel1904
    );
    assert_eq!(compact.read_scope.as_ref().unwrap().range, request.range);
    assert!(full.read_scope.is_none());
    assert!(serde_json::to_vec(&compact).unwrap().len() < serde_json::to_vec(&full).unwrap().len());
    request.options.include_hidden = false;
    let visible = read(&book, &request, &Limits::default()).unwrap();
    assert_eq!(visible.total_items, 3);
    request.range = "C9:D10".parse().unwrap();
    assert!(
        read(&book, &request, &Limits::default())
            .unwrap()
            .items
            .is_empty()
    );
    book.sheets[0].visibility = SheetVisibility::Hidden;
    assert_eq!(
        read(&book, &request, &Limits::default()).unwrap_err().code,
        "hidden_sheet_excluded"
    );
}

#[test]
fn cells_only_pagination_is_bound_to_mode_and_counts_scope_bytes() {
    let book = workbook();
    let mut request = ReadRequest {
        cells_only: true,
        options: QueryOptions {
            page_size: 1,
            ..Default::default()
        },
        sheet: "sheet:1".into(),
        range: "A1:XFD1048576".parse().unwrap(),
    };
    let first = read(&book, &request, &Limits::default()).unwrap();
    let size = serde_json::to_vec(&first).unwrap().len() + 1;
    request.options.max_output_bytes = size as u64;
    let bounded = read(&book, &request, &Limits::default()).unwrap();
    request.options.continuation = bounded.continuation;
    let second = read(&book, &request, &Limits::default()).unwrap();
    assert_eq!(second.start_index, 1);
    assert!(second.read_scope.is_some());
    request.cells_only = false;
    assert_eq!(
        read(&book, &request, &Limits::default()).unwrap_err().code,
        "changed_request"
    );
    request.cells_only = true;
    request.options.continuation = None;
    request.options.max_output_bytes = 100;
    assert!(read(&book, &request, &Limits::default()).is_err());
}

#[test]
fn exact_sheet_ids_ignore_name_collisions_and_require_unique_ids() {
    let mut workbook = workbook();
    workbook.sheets[0].name = "sheet:2".into();
    workbook
        .sheets
        .push(Sheet::new("sheet:2", "sheet:1", 1, "other.xml"));

    assert_eq!(
        resolve_sheet(&workbook, "sheet:1").unwrap_err().code,
        "ambiguous_sheet"
    );
    assert_eq!(
        SheetSelector::Id("sheet:1")
            .resolve(&workbook)
            .unwrap()
            .name,
        "sheet:2"
    );
    assert_eq!(
        SheetSelector::Id("SHEET:1")
            .resolve(&workbook)
            .unwrap_err()
            .code,
        "unknown_sheet"
    );
    workbook.sheets[1].id = "sheet:1".into();
    assert_eq!(
        SheetSelector::Id("sheet:1")
            .resolve(&workbook)
            .unwrap_err()
            .code,
        "ambiguous_sheet"
    );
}

#[test]
fn annotation_find_preserves_anchors_and_excludes_fully_hidden_evidence() {
    let mut workbook = workbook();
    let sheet = &mut workbook.sheets[0];
    sheet.rows.push(RowMetadata {
        row: 1,
        hidden: true,
        ..RowMetadata::default()
    });
    let note = Comment {
        source_part: "xl/comments1.xml".into(),
        text: "Saved note".into(),
        author: None,
        rich_text: None,
    };
    sheet.cells[0].comments.push(note.clone());
    sheet.unattached_comments.push(UnattachedComment {
        address: "C3".parse().unwrap(),
        comment: note,
    });
    sheet.threaded_comments.push(ThreadedComment {
        source_part: "xl/threadedComments/threadedComment1.xml".into(),
        relationship_id: "rel1".into(),
        reference: None,
        range: None,
        person_id: None,
        id: Some("unanchored-comment".into()),
        parent_id: None,
        date_time: None,
        done: None,
        source_text: Some("Saved note".into()),
        text: Some("Saved note".into()),
        mentions: Vec::new(),
        attributes: Default::default(),
        properties: Vec::new(),
    });
    for anchor in ["D1:E1", "D1:E3"] {
        sheet.drawing_text.push(DrawingText {
            source_part: "xl/drawings/drawing1.xml".into(),
            anchor: Some(anchor.parse().unwrap()),
            name: None,
            paragraphs: vec!["Saved note".into()],
            hidden: None,
        });
    }

    let mut request = find_request("note");
    request.context_radius = 1;
    request.options.include_hidden = false;
    request.options.text_limit = 4;
    let limits = Limits::default();
    let selector = Some(SheetSelector::Id("sheet:1"));
    let visible = find_with_annotations(&workbook, &request, &limits, selector).unwrap();
    assert_eq!(visible.total_items, 3);
    assert_eq!(visible.items[0].source.range, Some("C3".parse().unwrap()));
    assert_eq!(visible.items[0].data["source_part"], "xl/comments1.xml");
    assert_eq!(visible.items[0].data["text"], "Save");
    assert!(
        visible.items[0]
            .text_windows
            .iter()
            .any(|window| window.path == "/text")
    );
    assert_eq!(visible.items[1].data["comment_id"], "unanchored-comment");
    assert!(visible.items[1].source.range.is_none());
    assert!(visible.items[1].data.get("anchor").is_none());
    assert_eq!(
        visible.items[2].source.range,
        Some("D1:E3".parse().unwrap())
    );
    for item in visible.items {
        assert_eq!(item.source.sheet_id.as_deref(), Some("sheet:1"));
        assert!(item.data.get("context").is_none());
    }

    request.options.include_hidden = true;
    let all = find_with_annotations(&workbook, &request, &limits, selector).unwrap();
    assert_eq!(all.total_items, 5);
    assert_eq!(all.items[0].source.range, Some("A1".parse().unwrap()));
    assert_eq!(all.items[3].source.range, Some("D1:E1".parse().unwrap()));

    let selector = selector.unwrap();
    let bounded = |bounds: &str, request: &FindRequest| {
        find_in_range(
            &workbook,
            request,
            &limits,
            selector,
            bounds.parse().unwrap(),
            true,
        )
        .unwrap()
    };
    let intersecting = bounded("E1", &request);
    assert_eq!(intersecting.total_items, 2);
    assert_eq!(
        intersecting.items[0].source.range,
        Some("D1:E1".parse().unwrap())
    );
    assert_eq!(
        intersecting.items[1].source.range,
        Some("D1:E3".parse().unwrap())
    );

    request.options.include_hidden = false;
    assert_eq!(bounded("E1", &request).total_items, 0);
    let intersecting = bounded("C2:E3", &request);
    assert_eq!(intersecting.total_items, 2);
    assert_eq!(
        intersecting.items[0].source.range,
        Some("C3".parse().unwrap())
    );
    assert_eq!(
        intersecting.items[1].source.range,
        Some("D1:E3".parse().unwrap())
    );
}

#[test]
fn range_index_skips_empty_blocks_and_preserves_metadata_and_visibility() {
    let mut book = workbook();
    let sheet = &mut book.sheets[0];
    sheet.cells = (1..=1400)
        .rev()
        .map(|row| cell(&format!("A{row}"), "excluded"))
        .collect();
    for row in [1, 2, 3, 255, 256, 899, 900, 1400] {
        sheet.cells.push(cell(&format!("B{row}"), "selected"));
    }
    sheet.rows.push(RowMetadata {
        row: 899,
        hidden: true,
        ..Default::default()
    });
    let mut other = Sheet::new("sheet:2", "Other", 1, "other.xml");
    other.cells.push(cell("B3", "second sheet"));
    book.sheets.push(other);
    let mut reader = RangeReader::new(&book);
    let limits = Limits::default();
    for (id, bounds, include_hidden, cells_only) in [
        ("sheet:1", "B1:B1400", true, true),
        ("sheet:1", "B1:B1400", false, true),
        ("sheet:1", "B1:B1400", false, false),
        ("sheet:2", "B1:B1400", false, false),
        ("sheet:1", "C1:C1400", false, false),
        ("sheet:1", "B200:B1100", false, false),
    ] {
        let mut request = ReadRequest {
            sheet: id.into(),
            range: bounds.parse().unwrap(),
            cells_only,
            options: QueryOptions {
                page_size: 2,
                include_hidden,
                ..Default::default()
            },
        };
        loop {
            let expected = read_by_sheet_id(&book, &request, &limits).unwrap();
            let actual = reader.read_by_sheet_id(&request, &limits).unwrap();
            assert_eq!(
                serde_json::to_vec(&actual).unwrap(),
                serde_json::to_vec(&expected).unwrap()
            );
            if expected.continuation.is_none() {
                break;
            }
            request.options.continuation = expected.continuation;
        }
    }
}

#[test]
fn neighbor_seeks_match_ordered_scan_at_edges_and_duplicate_addresses() {
    let mut cells: Vec<_> = [
        "A1",
        "B1",
        "A2",
        "B2",
        "B2",
        "D2",
        "XFC1048576",
        "XFD1048576",
    ]
    .into_iter()
    .map(|address| cell(address, address))
    .collect();
    for _ in 0..2 {
        let ordered = OrderedCells::new(&cells);
        for anchor in cells.iter().map(|cell| cell.address) {
            for radius in [0, 1, 10] {
                let expected: Vec<_> = ordered
                    .iter(None)
                    .filter(|cell| {
                        cell.address != anchor
                            && cell.address.row().abs_diff(anchor.row()) <= radius
                            && cell.address.column().abs_diff(anchor.column()) <= radius
                    })
                    .map(std::ptr::from_ref)
                    .collect();
                let actual: Vec<_> = ordered
                    .neighbors(anchor, radius)
                    .map(std::ptr::from_ref)
                    .collect();
                assert_eq!(actual, expected);
            }
        }
        cells.reverse();
    }
}
