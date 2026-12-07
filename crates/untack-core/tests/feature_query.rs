use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use untack_core::{
    limits::Limits,
    model::*,
    query::{
        InspectRequest, QueryItem, QueryOptions, ReadRequest, SheetSelector, bounded_json, inspect,
        inspect_selected, read,
    },
};

fn model<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

fn workbook() -> Workbook {
    let mut book = Workbook::new(
        SourceFile {
            sha256: FileHash::parse(&"ab".repeat(32)).unwrap(),
            size_bytes: 100,
            file_name: Some("features.xlsx".into()),
        },
        DetectedFormat::OoxmlSpreadsheet,
        ExtractorInfo {
            name: "fixture".into(),
            version: "1".into(),
            backend: "fixture".into(),
            backend_version: "1".into(),
        },
    );
    let mut sheet = Sheet::new("sheet:1", "Evidence", 0, "xl/worksheets/sheet1.xml");
    sheet.cells.push(Cell::new(
        "Z9".parse().unwrap(),
        StoredCell {
            raw_value: RawValue::Text("7".into()),
            value: Some(CellValue::Number(7.0)),
            ..StoredCell::default()
        },
    ));
    sheet.observed_bounds = Some("Z9".parse().unwrap());
    book.sheets.push(sheet);
    book
}

fn references(ranges: &[&str]) -> Value {
    json!({ "sqref": ranges.join(" "), "ranges": ranges, "invalid_references": [] })
}

fn validation(ranges: &[&str]) -> DataValidation {
    model(json!({
        "references": references(ranges), "validation_type": "list",
        "formula1": "\"One,Two\"", "attributes": {},
    }))
}

fn pivot(range: &str) -> PivotTable {
    model(json!({
        "source_part": "xl/pivotTables/pivotTable1.xml", "relationship_id": "pivot",
        "name": "Saved", "cache_id": 7, "attributes": {}, "collection_attributes": {},
        "location": { "reference": range, "range": range, "attributes": {} },
        "fields": [], "row_fields": [], "column_fields": [], "page_fields": [],
        "data_fields": [], "row_items": [], "column_items": [], "metadata": [],
    }))
}

fn pivot_value(text: &str) -> PivotValue {
    model(json!({ "kind": "string", "raw_value": text, "attributes": {}, "metadata": [] }))
}

fn cache() -> PivotCache {
    model(json!({
        "cache_id": 7, "relationship_id": "cache", "source_part": "xl/pivotCache/definition.xml",
        "registration_attributes": {}, "attributes": {}, "declared_record_count": 999,
        "fields_attributes": { "count": "1" },
        "fields": [{
            "index": 0, "name": "Category", "attributes": {}, "metadata": [],
            "shared_items": { "declared_count": 3, "attributes": {}, "items": [
                pivot_value("가나다라마바사"), pivot_value(""), pivot_value("last"),
            ] },
        }],
        "records": {
            "source_part": "xl/pivotCache/records.xml", "relationship_id": "records",
            "declared_count": 999, "attributes": {}, "metadata": [], "rows": [
                [pivot_value("가나다라마바사"), pivot_value("아자차카타파하"), pivot_value("third")],
                [pivot_value("")],
            ],
        },
        "relationships": [], "metadata": [],
    }))
}

fn feature_book() -> Workbook {
    let mut book = workbook();
    book.pivot_caches.push(cache());
    let sheet = &mut book.sheets[0];
    sheet.data_validations = Some(model(json!({
        "source_part": sheet.part, "attributes": {}, "declared_count": 1,
        "rules": [validation(&["B2:D4"])],
    })));
    sheet.pivot_tables.push(pivot("B2:D4"));
    sheet.drawing_text.push(DrawingText {
        hidden: None,
        name: Some("shape".into()),
        anchor: Some("B2:D4".parse().unwrap()),
        paragraphs: vec!["한글 drawing text".into()],
        source_part: "xl/drawings/drawing1.xml".into(),
    });
    book
}

fn inspect_all(book: &Workbook, options: QueryOptions) -> Vec<QueryItem> {
    let mut request = InspectRequest {
        options,
        preview_cells: 0,
    };
    let mut result = Vec::new();
    loop {
        let response = inspect(book, &request, &Limits::default()).unwrap();
        assert!(bounded_json(&response, request.options.max_output_bytes).is_ok());
        assert_eq!(response.start_index, result.len() as u64);
        assert_eq!(response.file_hash, book.source.sha256);
        result.extend(response.items);
        request.options.continuation = response.continuation;
        if request.options.continuation.is_none() {
            assert_eq!(result.len() as u64, response.total_items);
            return result;
        }
    }
}

fn read_all(book: &Workbook, request: &ReadRequest) -> Vec<QueryItem> {
    let mut request = request.clone();
    let mut result = Vec::new();
    loop {
        let response = read(book, &request, &Limits::default()).unwrap();
        assert!(bounded_json(&response, request.options.max_output_bytes).is_ok());
        assert_eq!(response.start_index, result.len() as u64);
        result.extend(response.items);
        request.options.continuation = response.continuation;
        if request.options.continuation.is_none() {
            assert_eq!(result.len() as u64, response.total_items);
            return result;
        }
    }
}

#[test]
fn inspect_pages_recover_all_feature_items_and_original_citations() {
    let book = feature_book();
    let options = QueryOptions {
        page_size: 3,
        max_output_bytes: 4096,
        array_limit: 2,
        text_limit: 16,
        ..QueryOptions::default()
    };
    let paged = inspect_all(&book, options.clone());
    let all = inspect_all(
        &book,
        QueryOptions {
            page_size: 1000,
            max_output_bytes: Limits::default().max_output_bytes,
            ..options
        },
    );
    assert_eq!(
        serde_json::to_value(&paged).unwrap(),
        serde_json::to_value(&all).unwrap()
    );
    let kinds: BTreeSet<_> = all.iter().map(|item| item.kind.as_str()).collect();
    for kind in [
        "pivot_cache",
        "pivot_cache_field",
        "pivot_cache_shared_item",
        "pivot_cache_records",
        "pivot_cache_record",
        "data_validations",
        "data_validation",
        "pivot_table",
        "drawing_text",
    ] {
        assert!(kinds.contains(kind), "missing {kind}");
    }
    for item in all.iter().filter(|item| {
        ["data_validation", "pivot_table", "drawing_text"].contains(&item.kind.as_str())
    }) {
        assert_eq!(item.source.sheet_id.as_deref(), Some("sheet:1"));
        assert_eq!(item.source.range, Some("B2:D4".parse().unwrap()));
        assert_eq!(item.source.file_hash, book.source.sha256);
    }
    for item in all
        .iter()
        .filter(|item| item.kind.starts_with("pivot_cache"))
    {
        assert!(item.source.range.is_none());
        assert!(item.source.sheet_id.is_none());
    }
    let cache = all.iter().find(|item| item.kind == "pivot_cache").unwrap();
    assert_eq!(cache.data["field_count"], 1);
    assert_eq!(cache.data["record_count"], 2);
    assert!(cache.data.get("fields").is_none());
    assert!(cache.data.get("records").is_none());
}

#[test]
fn pivot_record_array_and_unicode_windows_recover_by_original_pointer() {
    let book = feature_book();
    let options = QueryOptions {
        page_size: 1000,
        text_limit: 3,
        array_limit: 1,
        ..QueryOptions::default()
    };
    let initial = inspect_all(&book, options.clone());
    let row = initial
        .iter()
        .find(|item| item.kind == "pivot_cache_record")
        .unwrap();
    assert_eq!(row.data["values"][0]["raw_value"], "가나다");
    assert_eq!(row.array_windows[0].original_path, "/values");
    assert_eq!(row.array_windows[0].total_items, 3);
    assert_eq!(row.array_windows[0].next_offset, Some(1));
    let mut recovered = options.clone();
    recovered.expected_file_hash = Some(book.source.sha256.clone());
    recovered.window_offsets.insert("/values".into(), 1);
    recovered.text_offset = 3;
    let recovered = inspect_all(&book, recovered);
    let row = recovered
        .iter()
        .find(|item| item.kind == "pivot_cache_record")
        .unwrap();
    assert_eq!(row.data["row_index"], 0);
    assert_eq!(row.data["values"][0]["raw_value"], "카타파");
    let text = row
        .text_windows
        .iter()
        .find(|window| window.original_path == "/values/1/raw_value")
        .unwrap();
    assert_eq!(text.path, "/values/0/raw_value");
    assert_eq!(text.offset, 3);
    assert_eq!(text.total_chars, 7);
    let field = initial
        .iter()
        .find(|item| item.kind == "pivot_cache_field")
        .unwrap();
    assert_eq!(field.data["shared_items"]["item_count"], 3);
    assert!(field.data["shared_items"].get("items").is_none());
    let shared: Vec<_> = initial
        .iter()
        .filter(|item| item.kind == "pivot_cache_shared_item")
        .collect();
    assert_eq!(shared.len(), 3);
    assert_eq!(shared[1].data["item"]["raw_value"], "");
    assert_eq!(shared[2].data["item_index"], 2);
}

#[test]
fn pivot_registration_attribute_maps_have_recoverable_entry_windows() {
    let mut book = workbook();
    let mut cache = cache();
    cache.registration_attributes = [
        ("a".into(), "first".into()),
        ("b".into(), "middle".into()),
        ("c".into(), "last".into()),
    ]
    .into();
    book.pivot_caches.push(cache);
    let options = QueryOptions {
        page_size: 1000,
        object_limit: 1,
        ..QueryOptions::default()
    };
    let initial = inspect_all(&book, options.clone());
    let cache = initial
        .iter()
        .find(|item| item.kind == "pivot_cache")
        .unwrap();
    assert_eq!(
        cache.data["registration_attributes"],
        json!({ "a": "first" })
    );
    let window = cache
        .object_windows
        .iter()
        .find(|window| window.original_path == "/registration_attributes")
        .unwrap();
    assert_eq!(window.total_entries, 3);
    assert_eq!(window.next_offset, Some(1));
    let mut recovery = options;
    recovery.expected_file_hash = Some(book.source.sha256.clone());
    recovery
        .window_offsets
        .insert("/registration_attributes".into(), 1);
    let items = inspect_all(&book, recovery);
    assert_eq!(
        items
            .iter()
            .find(|item| item.kind == "pivot_cache")
            .unwrap()
            .data["registration_attributes"],
        json!({ "b": "middle" })
    );
}

#[test]
fn read_filters_the_visible_intersection_without_materializing_anchor_cells() {
    let mut book = feature_book();
    let sheet = &mut book.sheets[0];
    sheet.rows.push(RowMetadata {
        row: 2,
        hidden: true,
        ..RowMetadata::default()
    });
    let mut request = ReadRequest {
        cells_only: false,
        options: QueryOptions {
            page_size: 1000,
            include_hidden: false,
            ..QueryOptions::default()
        },
        sheet: sheet.id.clone(),
        range: "B2".parse().unwrap(),
    };
    let hidden = read(&book, &request, &Limits::default()).unwrap();
    for kind in ["data_validation", "pivot_table", "drawing_text", "cell"] {
        assert!(
            !hidden.items.iter().any(|item| item.kind == kind),
            "unexpected {kind}"
        );
    }
    request.range = "B3".parse().unwrap();
    let visible = read(&book, &request, &Limits::default()).unwrap();
    for kind in ["data_validation", "pivot_table", "drawing_text"] {
        assert!(
            visible.items.iter().any(|item| item.kind == kind),
            "missing {kind}"
        );
    }
    assert!(!visible.items.iter().any(|item| item.kind == "cell"));
    assert_eq!(book.sheets[0].cells.len(), 1);
    request.cells_only = true;
    let cells = read(&book, &request, &Limits::default()).unwrap();
    assert!(cells.items.is_empty());
    assert!(cells.read_scope.unwrap().cells_only);
}

#[test]
fn a_small_page_counts_large_cache_pools_without_embedding_them() {
    let mut book = workbook();
    let mut cache = cache();
    let size = 20_000;
    cache.fields[0].shared_items.as_mut().unwrap().items = vec![pivot_value("saved value"); size];
    cache.records.as_mut().unwrap().rows = vec![vec![pivot_value("saved record")]; size];
    book.pivot_caches.push(cache);
    let response = inspect(
        &book,
        &InspectRequest {
            options: QueryOptions {
                page_size: 2,
                max_output_bytes: 4096,
                ..QueryOptions::default()
            },
            preview_cells: 0,
        },
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(response.total_items, 2 * size as u64 + 6);
    assert_eq!(response.items.len(), 2);
    assert_eq!(response.items[1].kind, "pivot_cache");
    assert_eq!(response.items[1].data["record_count"], size);
    assert!(response.items[1].data.get("records").is_none());
    assert!(response.items[1].data.get("fields").is_none());
    assert!(bounded_json(&response, 4096).unwrap().len() <= 4096);
    assert!(response.continuation.is_some());
}

#[test]
fn binary_pivot_cache_evidence_is_split_and_only_table_bodies_anchor_to_the_sheet() {
    let mut book = workbook();
    let record =
        json!({ "stream": "Workbook", "offset": 300, "record_id": 213, "raw_hex": "d5000000" });
    let item = json!({
        "value": { "type": "string", "value": "saved item" }, "source": record,
        "continuation_records": [],
    });
    let cache_field = json!({
        "index": 0, "name": "Category", "flags": 0, "parent_field": 0,
        "base_field": 0, "declared_shared_item_count": 1,
        "declared_unique_item_count": 1,
        "declared_group_item_count": 0, "declared_base_item_count": 0,
        "items": [item], "source": record, "other_records": [record],
        "shared_item_range": { "start": 0, "count": 1 },
        "group_item_range": { "start": 1, "count": 0 },
        "discrete_group_maps": [{ "record_offset": 304, "continuation_offsets": [308], "item_indices": [0] }],
        "record_metadata": [{ "record_offset": 300, "record_id": 213, "field_index": 0, "fields": { "saved": "field" } }],
    });
    book.binary_pivot_caches.push(model(json!({
        "index": 0, "stream_id": 10, "source_type": 1, "source": record,
        "source_reference": { "range": "D4:E5", "encoded_path": "\u{2}Unknown", "source": record },
        "definition_records": [record],
        "data": {
            "stream": "_SX_DB_CUR/000A", "declared_record_count": 999,
            "source_field_count": 1, "total_field_count": 1, "used_record_count": 2,
            "source_type": 1, "flags": 0, "source": record, "rows_decoded": true,
            "record_metadata": [{ "record_offset": 300, "record_id": 213, "fields": { "saved": "data" } }],
            "fields": [cache_field],
            "rows": [{
                "shared_indices": [{ "field_index": 0, "item_index": 0 }],
                "inline_values": [], "source": record,
            }, {
                "shared_indices": [], "inline_values": [{ "field_index": 0, "value": item }],
            }],
            "other_records": [record],
        },
    })));
    book.sheets[0].binary_pivot_tables.push(model(json!({
        "name": "Native", "body": "B2:C3", "cache_index": 0,
        "first_header_row": 1, "first_data_row": 2, "first_data_column": 1,
        "data_axis_flags": 0, "data_position": -1,
        "declared_field_count": 0, "declared_row_field_count": 0,
        "declared_column_field_count": 0, "declared_page_field_count": 0,
        "declared_data_field_count": 0, "declared_row_line_count": 0,
        "declared_column_line_count": 0, "flags": 0,
        "fields": [], "row_fields": [], "column_fields": [], "page_fields": [],
        "data_fields": [], "source": record, "other_records": [],
        "layout_lines": [{ "axis": "row", "record_offset": 400, "item_offset": 8,
            "repeated_count": 0, "item_type": 0, "displayed_item_count": 2,
            "flags": 0, "item_indices": [-1, 32767] }],
        "record_metadata": [{ "record_offset": 404, "record_id": 249, "fields": { "saved": "table" } }],
    })));
    let items = inspect_all(
        &book,
        QueryOptions {
            page_size: 3,
            max_output_bytes: 4096,
            ..QueryOptions::default()
        },
    );
    let caches: Vec<_> = items
        .iter()
        .filter(|item| item.kind.starts_with("binary_pivot_cache"))
        .collect();
    assert_eq!(caches.len(), 13);
    assert!(
        caches
            .iter()
            .all(|item| item.source.sheet_id.is_none() && item.source.range.is_none())
    );
    let header = caches
        .iter()
        .find(|item| item.kind == "binary_pivot_cache_data")
        .unwrap();
    assert_eq!(header.data["row_count"], 2);
    assert_eq!(header.data["declared_record_count"], 999);
    assert!(header.data.get("fields").is_none());
    assert!(header.data.get("rows").is_none());
    assert!(header.data.get("record_metadata").is_none());
    assert_eq!(header.data["record_metadata_count"], 1);
    let field = caches
        .iter()
        .find(|item| item.kind == "binary_pivot_cache_field")
        .unwrap();
    assert_eq!(
        field.data["shared_item_range"],
        json!({ "start": 0, "count": 1 })
    );
    assert_eq!(field.data["discrete_group_map_count"], 1);
    assert!(field.data.get("discrete_group_maps").is_none());
    assert!(field.data.get("record_metadata").is_none());
    let group = caches
        .iter()
        .find(|item| item.kind == "binary_pivot_cache_discrete_group_map")
        .unwrap();
    assert_eq!(group.data["record_offset"], 304);
    assert_eq!(group.data["continuation_offsets"], json!([308]));
    assert_eq!(group.data["item_count"], 1);
    assert!(group.data.get("item_indices").is_none());
    let group_item = caches
        .iter()
        .find(|item| item.kind == "binary_pivot_cache_discrete_group_item")
        .unwrap();
    assert_eq!(group_item.data["item_index"], 0);
    assert_eq!(group_item.data["group_item_index"], 0);
    let rows: Vec<_> = caches
        .iter()
        .filter(|item| item.kind == "binary_pivot_cache_row")
        .collect();
    assert_eq!(rows[0].data["row"]["shared_indices"][0]["item_index"], 0);
    assert_eq!(
        rows[1].data["row"]["inline_values"][0]["value"]["value"]["value"],
        "saved item"
    );
    let table = items
        .iter()
        .find(|item| item.kind == "binary_pivot_table")
        .unwrap();
    assert_eq!(table.source.sheet_id.as_deref(), Some("sheet:1"));
    assert_eq!(table.source.range, Some("B2:C3".parse().unwrap()));
    assert_eq!(table.data["first_data_row"], 2);
    assert!(table.data.get("layout_lines").is_none());
    assert!(table.data.get("record_metadata").is_none());
    assert_eq!(table.data["layout_line_count"], 1);
    let line = items
        .iter()
        .find(|item| item.kind == "binary_pivot_table_line")
        .unwrap();
    assert_eq!(line.data["line"]["item_indices"], json!([-1, 32767]));
    assert_eq!(line.source.range, table.source.range);
    let mut request = ReadRequest {
        cells_only: false,
        options: QueryOptions {
            page_size: 1000,
            ..QueryOptions::default()
        },
        sheet: "sheet:1".into(),
        range: "A1".parse().unwrap(),
    };
    assert!(
        !read(&book, &request, &Limits::default())
            .unwrap()
            .items
            .iter()
            .any(|item| item.kind == "binary_pivot_table")
    );
    request.range = "B2".parse().unwrap();
    assert!(
        read(&book, &request, &Limits::default())
            .unwrap()
            .items
            .iter()
            .any(|item| item.kind == "binary_pivot_table")
    );
    assert_eq!(book.sheets[0].cells.len(), 1);
}

fn extension_element(name: &str, children: Vec<ExtensionElement>) -> ExtensionElement {
    model(json!({
        "name": { "namespace": "urn:vendor", "local_name": name },
        "attributes": [], "text_segments": [], "children": children,
    }))
}

fn extension(part: &str, element: ExtensionElement) -> ExtensionContent {
    model(json!({
        "source_part": part, "source_element_index": 21, "kind": "element",
        "ancestors": [{ "namespace": "urn:main", "local_name": "workbook" }],
        "namespace_bindings": { "p0": "urn:main", "p1": "urn:vendor", "p2": "urn:mc" },
        "element": element,
    }))
}

#[test]
fn extension_nodes_attributes_and_mixed_text_are_recoverable_separate_items() {
    let mut book = workbook();
    let mut root = extension_element(
        "AlternateContent",
        vec![
            extension_element(
                "Choice",
                vec![extension_element("UnselectedVendor", vec![])],
            ),
            extension_element("Fallback", vec![]),
        ],
    );
    root.attributes.push(model(json!({
        "name": { "namespace": "urn:vendor", "local_name": "requires" }, "value": "p1",
    })));
    root.text_segments = ["가나다라마바사", "middle", "tail"]
        .into_iter()
        .enumerate()
        .map(|(index, text)| model(json!({ "before_child": index, "text": text })))
        .collect();
    book.extension_content
        .push(extension("xl/workbook.xml", root));
    let options = QueryOptions {
        page_size: 2,
        max_output_bytes: 4096,
        object_limit: 1,
        ..QueryOptions::default()
    };
    let items = inspect_all(&book, options.clone());
    let nodes: Vec<_> = items
        .iter()
        .filter(|item| item.kind == "extension_element")
        .collect();
    assert_eq!(nodes.len(), 4);
    assert_eq!(nodes[0].data["child_count"], 2);
    assert_eq!(nodes[0].data["text_segment_count"], 3);
    assert_eq!(nodes[2].data["name"]["local_name"], "UnselectedVendor");
    assert_eq!(nodes[2].data["node_path"], "/0/0/0");
    assert_eq!(nodes[3].data["name"]["local_name"], "Fallback");
    assert_eq!(nodes[3].data["node_path"], "/0/1");
    assert!(nodes.iter().all(
        |item| item.data.get("children").is_none() && item.data.get("text_segments").is_none()
    ));
    assert!(nodes.iter().all(|item| item.source.sheet_id.is_none()
        && item.source.range.is_none()
        && item.data["source_element_index"] == 21));
    let segments: Vec<_> = items
        .iter()
        .filter(|item| item.kind == "extension_text_segment")
        .collect();
    assert_eq!(
        segments
            .iter()
            .map(|item| item.data["before_child"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    let header = items
        .iter()
        .find(|item| item.kind == "extension_content")
        .unwrap();
    assert!(header.data.get("element").is_none());
    assert!(
        header.object_windows.iter().any(
            |window| window.original_path == "/namespace_bindings" && window.total_entries == 3
        )
    );
    let mut recovery = options;
    recovery.expected_file_hash = Some(book.source.sha256.clone());
    recovery
        .window_offsets
        .insert("/namespace_bindings".into(), 1);
    recovery.text_limit = 3;
    recovery.text_offset = 3;
    let recovered = inspect_all(&book, recovery);
    let segment = recovered
        .iter()
        .find(|item| item.kind == "extension_text_segment" && item.data["segment_index"] == 0)
        .unwrap();
    assert_eq!(segment.data["text"], "라마바");
    assert_eq!(segment.data["node_path"], "/0");
    let node = recovered
        .iter()
        .find(|item| item.kind == "extension_element" && item.data["node_path"] == "/0/0/0")
        .unwrap();
    assert!(
        !node
            .text_windows
            .iter()
            .any(|window| window.path == "/node_path")
    );
}

#[test]
fn generic_extensions_use_known_part_ownership_for_sheet_visibility_and_reads() {
    let mut book = workbook();
    let mut hidden = Sheet::new("sheet:hidden", "Hidden", 1, "xl/worksheets/hidden.xml");
    hidden.visibility = SheetVisibility::Hidden;
    book.sheets.push(hidden);
    for part in [
        "xl/workbook.xml",
        "xl/worksheets/sheet1.xml",
        "xl/worksheets/hidden.xml",
    ] {
        book.extension_content
            .push(extension(part, extension_element("Vendor", vec![])));
    }
    let options = QueryOptions {
        include_hidden: false,
        page_size: 1000,
        ..QueryOptions::default()
    };
    let items = inspect_all(&book, options.clone());
    let headers: Vec<_> = items
        .iter()
        .filter(|item| item.kind == "extension_content")
        .collect();
    assert_eq!(headers.len(), 2);
    assert!(
        !headers
            .iter()
            .any(|item| item.data["source_part"] == "xl/worksheets/hidden.xml")
    );
    let request = ReadRequest {
        cells_only: false,
        options: QueryOptions {
            include_hidden: true,
            ..options
        },
        sheet: "sheet:1".into(),
        range: "A1".parse().unwrap(),
    };
    let response = read(&book, &request, &Limits::default()).unwrap();
    assert_eq!(
        response
            .items
            .iter()
            .filter(|item| item.kind == "extension_content")
            .count(),
        2
    );
    assert!(!response.items.iter().any(|item| item.kind == "cell"));
    assert_eq!(book.sheets[0].cells.len(), 1);
}

#[test]
fn selected_inspection_scopes_details_but_counts_all_workbook_coverage() {
    let mut book = workbook();
    let mut hidden = Sheet::new("sheet:hidden", "Hidden", 1, "xl/worksheets/hidden.xml");
    hidden.visibility = SheetVisibility::Hidden;
    hidden
        .diagnostics
        .push(Diagnostic::new("sheet_notice", Severity::Info, ""));
    book.sheets.push(hidden);
    for (name, id, part) in [
        ("global", None, "xl/workbook.xml"),
        ("first", Some("sheet:1"), "xl/worksheets/sheet1.xml"),
        ("hidden", Some("sheet:hidden"), "xl/worksheets/hidden.xml"),
    ] {
        let mut detail = FeatureCoverage::new(name, CoverageStatus::Extracted);
        let mut diagnostic = Diagnostic::new(name, Severity::Info, "");
        if let Some(id) = id {
            detail.sheet_ids.push(id.into());
            diagnostic.source = Some(book.source_ref(id, "A1".parse().unwrap()));
        }
        book.coverage.push(detail);
        book.diagnostics.push(diagnostic);
        book.extension_content
            .push(extension(part, extension_element("Vendor", vec![])));
    }
    let scope = inspect_selected(
        &book,
        &InspectRequest::default(),
        Some(SheetSelector::Id("sheet:hidden")),
        &Limits::default(),
        false,
        ["coverage", "diagnostic", "extension_content", "sheet"],
    )
    .unwrap();
    for (kind, key, expected) in [
        ("coverage", "feature", &["global", "hidden"][..]),
        (
            "diagnostic",
            "code",
            &["global", "hidden", "sheet_notice"][..],
        ),
        (
            "extension_content",
            "source_part",
            &["xl/workbook.xml", "xl/worksheets/hidden.xml"][..],
        ),
        ("sheet", "id", &["sheet:hidden"][..]),
    ] {
        let values: Vec<_> = scope
            .items
            .iter()
            .filter(|item| item.kind == kind)
            .map(|item| item.data[key].as_str().unwrap())
            .collect();
        assert_eq!(values, expected, "{kind}");
    }
    assert_eq!(scope.coverage.extracted, 3);
    assert_eq!(scope.file_hash, book.source.sha256);
}

#[test]
fn selected_inspection_only_binds_default_hidden_rows_for_its_sheet() {
    let mut book = workbook();
    book.sheets.push(Sheet::new(
        "sheet:2",
        "Other",
        1,
        "xl/worksheets/sheet2.xml",
    ));
    let options = QueryOptions {
        include_hidden: false,
        page_size: 1,
        ..QueryOptions::default()
    };
    let request = InspectRequest {
        options,
        preview_cells: 0,
    };
    let first_page = |book: &Workbook| {
        inspect_selected(
            book,
            &request,
            Some(SheetSelector::Id("sheet:1")),
            &Limits::default(),
            false,
            ["workbook", "sheet"],
        )
        .unwrap()
        .continuation
        .unwrap()
    };
    let token = first_page(&book);
    book.sheets[1].rows_hidden_by_default = true;
    assert_eq!(first_page(&book), token);
    book.sheets[0].rows_hidden_by_default = true;
    assert_ne!(first_page(&book), token);
}

#[test]
fn a_small_extension_page_counts_a_large_tree_without_embedding_children() {
    let mut book = workbook();
    let leaf = extension_element("leaf", vec![]);
    let size = 20_000;
    book.extension_content.push(extension(
        "xl/workbook.xml",
        extension_element("root", vec![leaf; size]),
    ));
    let mut request = InspectRequest {
        options: QueryOptions {
            page_size: 2,
            max_output_bytes: 4096,
            ..QueryOptions::default()
        },
        preview_cells: 0,
    };
    let first = inspect(&book, &request, &Limits::default()).unwrap();
    assert_eq!(first.total_items, size as u64 + 5);
    assert_eq!(first.items[1].kind, "extension_content");
    assert!(first.items[1].data.get("element").is_none());
    request.options.continuation = first.continuation;
    let second = inspect(&book, &request, &Limits::default()).unwrap();
    assert_eq!(second.items[0].kind, "extension_element");
    assert_eq!(second.items[0].data["child_count"], size);
    assert!(second.items[0].data.get("children").is_none());
    assert_eq!(second.items[1].data["node_path"], "/0/0");
    assert!(bounded_json(&second, 4096).unwrap().len() <= 4096);
}

#[test]
fn opaque_extension_hex_is_recovered_by_bounded_item_chunks() {
    let mut book = workbook();
    let original = b"<v:shape><br>saved malformed HTML-like VML</v:shape>";
    book.opaque_extensions.push(model(json!({
        "source_part": "xl/drawings/comments.vml", "content_type": "application/vnd.openxmlformats-officedocument.vmlDrawing",
        "raw_hex": hex::encode(original), "reason": "original VML is not well-formed XML",
    })));
    let items = inspect_all(
        &book,
        QueryOptions {
            page_size: 2,
            text_limit: 7,
            max_output_bytes: 4096,
            ..QueryOptions::default()
        },
    );
    let summary = items
        .iter()
        .find(|item| item.kind == "opaque_extension")
        .unwrap();
    assert!(summary.data.get("raw_hex").is_none());
    assert_eq!(summary.data["raw_hex_chars"], original.len() * 2);
    let chunks: Vec<_> = items
        .iter()
        .filter(|item| item.kind == "opaque_extension_raw_hex")
        .collect();
    let mut recovered = String::new();
    for (index, item) in chunks.iter().enumerate() {
        let text = item.data["raw_hex"].as_str().unwrap();
        assert!(text.len() <= 7);
        assert_eq!(item.data["chunk_index"], index);
        assert_eq!(item.data["raw_hex_offset"], recovered.len());
        assert_eq!(item.data["raw_hex_total_chars"], original.len() * 2);
        assert!(item.source.sheet_id.is_none() && item.source.range.is_none());
        recovered.push_str(text);
    }
    assert_eq!(hex::decode(recovered).unwrap(), original);
    assert_eq!(summary.data["chunk_count"], chunks.len());
    assert_eq!(book.sheets[0].cells.len(), 1);
}

#[test]
fn deep_authored_extension_models_are_walked_without_recursive_serialization() {
    let mut book = workbook();
    let mut tree = extension_element("leaf", vec![]);
    let depth = 2000;
    for _ in 0..depth {
        let mut parent = extension_element("branch", vec![]);
        parent.children.push(tree);
        tree = parent;
    }
    let mut content = extension("xl/workbook.xml", extension_element("placeholder", vec![]));
    content.element = tree;
    book.extension_content.push(content);
    let response = inspect(
        &book,
        &InspectRequest {
            options: QueryOptions {
                page_size: 1,
                max_output_bytes: 4096,
                ..QueryOptions::default()
            },
            preview_cells: 0,
        },
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(response.total_items, depth + 5);
    assert_eq!(response.items.len(), 1);
    assert_eq!(response.items[0].kind, "workbook");
    assert!(response.continuation.is_some());
}

#[test]
fn pivot_cache_row_metadata_is_paginated_without_embedding_the_sparse_map() {
    let mut book = workbook();
    let mut cache = cache();
    cache.records.as_mut().unwrap().row_metadata.insert(1, model(json!({
        "namespace": "urn:spreadsheet", "element": "r", "attributes": { "{urn:vendor}row": "saved" },
        "text": "before", "children": [{ "namespace": "urn:vendor", "element": "annotation", "attributes": {}, "text": "extra", "children": [] }],
    })));
    book.pivot_caches.push(cache);
    let items = inspect_all(
        &book,
        QueryOptions {
            page_size: 2,
            max_output_bytes: 4096,
            ..QueryOptions::default()
        },
    );
    let header = items
        .iter()
        .find(|item| item.kind == "pivot_cache_records")
        .unwrap();
    assert_eq!(header.data["row_metadata_count"], 1);
    assert!(header.data.get("row_metadata").is_none());
    let metadata: Vec<_> = items
        .iter()
        .filter(|item| item.kind == "pivot_cache_record_metadata")
        .collect();
    assert_eq!(metadata.len(), 2);
    assert_eq!(
        metadata[0].data["context"],
        json!({ "cache_id": 7, "row_index": 1 })
    );
    assert_eq!(metadata[0].data["attributes"]["{urn:vendor}row"], "saved");
    assert_eq!(metadata[1].data["node_path"], "/0/0");
    assert!(
        metadata
            .iter()
            .all(|item| item.data.get("children").is_none()
                && item.source.sheet_id.is_none()
                && item.source.range.is_none())
    );
}

fn extended_node(name: &str, text: &str) -> ExtendedMetadataElement {
    model(
        json!({ "name": name, "namespace": "urn:saved", "attributes": {},
        "text": text, "children": [] }),
    )
}

fn xml_map_info() -> XmlMapInfo {
    model(json!({
        "source_part": "xl/xmlMaps.xml", "relationship_id": "maps:source", "source_element_index": 1,
        "selection_namespaces": "xmlns:kept='urn:saved'", "attributes": {},
        "schemas": [{ "source_element_index": 2, "id": "schema:source", "namespace": "urn:saved", "attributes": {}, "properties": [] }],
        "maps": [{ "source_element_index": 3, "id": 42, "name": "Saved mapping", "schema_id": "schema:source", "attributes": {},
            "data_binding": { "source_element_index": 4, "name": "Saved binding", "connection_id": 7, "attributes": {}, "properties": [] },
            "properties": [],
        }], "properties": [],
    }))
}

#[test]
fn xml_maps_and_bindings_preserve_source_identities_without_creating_cells() {
    let mut book = workbook();
    let mut info = xml_map_info();
    info.schemas[0]
        .properties
        .push(extended_node("schema", "가나다라마바사"));
    book.xml_maps.push(info);
    let mapping = json!({ "source_element_index": 5, "map_id": 42,
        "xpath": "/kept:root/kept:item", "xml_data_type": "string", "attributes": {}, "properties": [] });
    book.sheets[0].xml_cell_bindings.push(model(json!({
        "source_part": "xl/xmlTables/cells.xml", "relationship_id": "xml:cells", "source_element_index": 4,
        "id": 10, "reference": "B2", "range": "B2", "mapping": mapping,
        "attributes": {}, "properties": [],
    })));
    book.sheets[0].xml_table_bindings.push(model(json!({
        "source_part": "xl/tables/table1.xml", "relationship_id": "xml:table", "source_element_index": 6,
        "table_id": 3, "table_name": "Saved table", "table_reference": "D4:F9", "table_range": "D4:F9",
        "table_attributes": {}, "column_index": 1, "column_id": 99, "column_name": "Saved column",
        "column_attributes": {}, "mapping": mapping, "properties": [],
    })));
    let options = QueryOptions {
        page_size: 2,
        max_output_bytes: 4096,
        text_limit: 3,
        ..QueryOptions::default()
    };
    let items = inspect_all(&book, options.clone());
    for kind in [
        "xml_map_info",
        "xml_map_schema",
        "xml_map",
        "xml_map_data_binding",
        "xml_map_element",
        "xml_cell_binding",
        "xml_table_binding",
    ] {
        assert!(items.iter().any(|item| item.kind == kind), "missing {kind}");
    }
    let info = items
        .iter()
        .find(|item| item.kind == "xml_map_info")
        .unwrap();
    assert_eq!(info.data["source_part"], "xl/xmlMaps.xml");
    assert_eq!(info.data["relationship_id"], "maps:source");
    assert!(info.data.get("schemas").is_none());
    assert!(info.data.get("maps").is_none());
    let map = items.iter().find(|item| item.kind == "xml_map").unwrap();
    assert_eq!(map.data["schema_id"], "schema:source");
    assert!(map.data.get("data_binding").is_none());
    let mut request = ReadRequest {
        cells_only: false,
        options: QueryOptions {
            page_size: 1000,
            ..options
        },
        sheet: "sheet:1".into(),
        range: "B2".parse().unwrap(),
    };
    let response = read_all(&book, &request);
    let binding = response
        .iter()
        .find(|item| item.kind == "xml_cell_binding")
        .unwrap();
    assert_eq!(binding.source.range, Some("B2".parse().unwrap()));
    assert_eq!(binding.data["mapping"]["map_id"], 42);
    assert!(
        !response
            .iter()
            .any(|item| item.kind == "xml_table_binding" || item.kind == "cell")
    );
    request.range = "E5".parse().unwrap();
    let response = read_all(&book, &request);
    let table = response
        .iter()
        .find(|item| item.kind == "xml_table_binding")
        .unwrap();
    assert_eq!(table.source.range, Some("D4:F9".parse().unwrap()));
    assert_eq!(table.data["table_range"], "D4:F9");
    assert_eq!(table.data["column_id"], 99);
    assert_eq!(table.data["column_index"], 1);
    assert!(
        !response
            .iter()
            .any(|item| item.kind == "xml_cell_binding" || item.kind == "cell")
    );
    request.range = "B2".parse().unwrap();
    request.options.include_hidden = false;
    book.sheets[0].rows.push(RowMetadata {
        row: 2,
        hidden: true,
        ..RowMetadata::default()
    });
    let response = read_all(&book, &request);
    assert!(!response.iter().any(|item| item.kind == "xml_cell_binding"));
    assert_eq!(book.sheets[0].cells.len(), 1);
}

#[test]
fn xml_schema_and_cache_metadata_trees_are_paginated_before_serialization() {
    let mut book = workbook();
    let mut info = xml_map_info();
    let mut root = extended_node("schema", "");
    let size = 20_000;
    root.children = vec![extended_node("leaf", "saved"); size];
    info.schemas[0].properties.push(root);
    book.xml_maps.push(info);
    let mut request = InspectRequest {
        options: QueryOptions {
            page_size: 3,
            max_output_bytes: 4096,
            ..QueryOptions::default()
        },
        preview_cells: 0,
    };
    let response = inspect(&book, &request, &Limits::default()).unwrap();
    assert_eq!(response.items[1].kind, "xml_map_info");
    assert_eq!(response.items[2].kind, "xml_map_schema");
    assert!(response.items[2].data.get("properties").is_none());
    request.options.continuation = response.continuation;
    let response = inspect(&book, &request, &Limits::default()).unwrap();
    assert_eq!(response.items[0].kind, "xml_map_element");
    assert_eq!(response.items[0].data["child_count"], size);
    assert!(response.items[0].data.get("children").is_none());
    assert_eq!(response.items[1].data["node_path"], "/0/0");
    assert!(bounded_json(&response, 4096).unwrap().len() <= 4096);

    let mut book = workbook();
    let mut cache = cache();
    cache.metadata.push(model(json!({ "namespace": "urn:saved", "element": "fieldGroup", "attributes": {}, "text": "", "children": [] })));
    cache.metadata[0].children = vec![cache.metadata[0].clone(); size];
    book.pivot_caches.push(cache);
    let response = inspect(
        &book,
        &InspectRequest {
            options: QueryOptions {
                page_size: 3,
                max_output_bytes: 4096,
                ..QueryOptions::default()
            },
            preview_cells: 0,
        },
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(response.items[1].kind, "pivot_cache");
    assert!(response.items[1].data.get("metadata").is_none());
    assert_eq!(response.items[2].kind, "pivot_cache_metadata");
    assert_eq!(response.items[2].data["child_count"], size);
    assert!(response.items[2].data.get("children").is_none());
    assert!(bounded_json(&response, 4096).unwrap().len() <= 4096);
}

#[test]
fn dynamic_array_and_rich_value_metadata_keep_saved_indices_and_sparse_cells() {
    let mut book = workbook();
    book.cell_metadata.push(model(json!({
        "source_part": "xl/metadata.xml", "relationship_source_part": "xl/workbook.xml", "relationship_id": "metadata:source", "attributes": {},
        "metadata_types": [{ "index": 1, "name": "XLDAPR", "attributes": {} }],
        "future_metadata": [{ "name": "XLDAPR", "attributes": {}, "blocks": [{
            "index": 0, "attributes": {},
            "dynamic_arrays": [{ "dynamic": false, "collapsed": true, "attributes": {} }],
            "rich_value_indices": [3, null],
        }] }],
        "cell_metadata": [{ "index": 1, "attributes": {}, "records": [{ "metadata_type_index": 1, "metadata_record_index": 0, "attributes": {} }] }],
        "value_metadata": [], "properties": [],
    })));
    book.sheets[0].cells[0].metadata = Some(Box::new(model(json!({
        "metadata_part": "xl/metadata.xml", "cell_metadata_index": 1, "value_metadata_index": 0,
        "attributes": { "cm": "01", "vm": "0" },
    }))));
    let parts = [
        json!({ "kind": "data", "values": [{ "index": 3, "structure_index": 2, "attributes": {},
            "values": [{ "source_text": "_x0041_가나다", "text": "A가나다", "attributes": {} }, { "source_text": "", "text": "", "attributes": {} }] }] }),
        json!({ "kind": "structures", "structures": [{ "index": 2, "value_type": "SavedType", "attributes": {}, "keys": [{ "name": "SavedKey", "attributes": {} }] }] }),
        json!({ "kind": "types", "global_key_flags": [{ "name": "SavedKey", "attributes": {}, "flags": [{ "name": "ExcludeFromCalcComparison", "value": false, "attributes": {} }] }] }),
        json!({ "kind": "relationships", "relationships": [{ "index": 0, "relationship_id": "saved:relationship", "attributes": {} }] }),
    ];
    for (index, content) in parts.into_iter().enumerate() {
        book.rich_value_parts.push(model(json!({
            "source_part": format!("xl/richData/saved{index}.xml"), "relationship_source_part": "xl/workbook.xml", "relationship_id": format!("rich:{index}"),
            "content": content, "attributes": {}, "properties": [],
        })));
    }
    let options = QueryOptions {
        page_size: 3,
        max_output_bytes: 4096,
        text_limit: 2,
        array_limit: 1,
        ..QueryOptions::default()
    };
    let items = inspect_all(&book, options.clone());
    for kind in [
        "cell_metadata_part",
        "cell_metadata_type",
        "future_cell_metadata",
        "future_cell_metadata_block",
        "saved_dynamic_array_properties",
        "cell_metadata_rich_value_reference",
        "cell_metadata_block",
        "cell_metadata_record",
        "rich_value_part",
        "rich_value_record",
        "rich_value_scalar",
        "rich_value_structure",
        "rich_value_key",
        "rich_value_key_flags",
        "rich_value_key_flag",
        "rich_value_relationship",
    ] {
        assert!(items.iter().any(|item| item.kind == kind), "missing {kind}");
    }
    let metadata: Vec<_> = items
        .iter()
        .filter(|item| {
            item.kind.contains("metadata")
                || item.kind.starts_with("rich_value")
                || item.kind == "saved_dynamic_array_properties"
        })
        .collect();
    assert!(
        metadata
            .iter()
            .all(|item| item.source.sheet_id.is_none() && item.source.range.is_none())
    );
    let header = items
        .iter()
        .find(|item| item.kind == "cell_metadata_part")
        .unwrap();
    assert!(header.data.get("future_metadata").is_none());
    assert!(header.data.get("properties").is_none());
    let dynamic = items
        .iter()
        .find(|item| item.kind == "saved_dynamic_array_properties")
        .unwrap();
    assert_eq!(dynamic.data["properties"]["dynamic"], false);
    assert_eq!(dynamic.data["properties"]["collapsed"], true);
    let references: Vec<_> = items
        .iter()
        .filter(|item| item.kind == "cell_metadata_rich_value_reference")
        .collect();
    assert_eq!(references[0].data["value_index"], 3);
    assert!(references[1].data["value_index"].is_null());
    let record = items
        .iter()
        .find(|item| item.kind == "rich_value_record")
        .unwrap();
    assert_eq!(record.data["index"], 3);
    assert_eq!(record.data["structure_index"], 2);
    assert!(record.data.get("values").is_none());
    let scalars: Vec<_> = items
        .iter()
        .filter(|item| item.kind == "rich_value_scalar")
        .collect();
    assert_eq!(scalars[0].data["record_index"], 3);
    assert_eq!(scalars[0].data["value"]["text"], "A가");
    assert_eq!(scalars[1].data["value"]["text"], "");
    let response = read(
        &book,
        &ReadRequest {
            cells_only: false,
            options: QueryOptions {
                page_size: 1000,
                ..options
            },
            sheet: "sheet:1".into(),
            range: "Z9".parse().unwrap(),
        },
        &Limits::default(),
    )
    .unwrap();
    let cell = response
        .items
        .iter()
        .find(|item| item.kind == "cell")
        .unwrap();
    assert_eq!(cell.data["metadata"]["metadata_part"], "xl/metadata.xml");
    assert_eq!(cell.data["metadata"]["cell_metadata_index"], 1);
    assert_eq!(cell.data["metadata"]["attributes"]["cm"], "01");
    assert_eq!(book.sheets[0].cells.len(), 1);
}

#[test]
fn rich_value_pools_are_counted_without_embedding_their_values() {
    let mut book = workbook();
    let scalar: RichValueScalar =
        model(json!({ "source_text": "saved", "text": "saved", "attributes": {} }));
    let size = 20_000;
    let record = RichValueRecord {
        index: 17,
        structure_index: Some(9),
        values: vec![scalar; size],
        attributes: Default::default(),
    };
    book.rich_value_parts.push(RichValuePart {
        source_part: "xl/richData/data.xml".into(),
        relationship_source_part: "xl/workbook.xml".into(),
        relationship_id: "rich:data".into(),
        content: RichValueContent::Data {
            values: vec![record],
        },
        attributes: Default::default(),
        properties: Vec::new(),
    });
    let response = inspect(
        &book,
        &InspectRequest {
            options: QueryOptions {
                page_size: 3,
                max_output_bytes: 4096,
                ..QueryOptions::default()
            },
            preview_cells: 0,
        },
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(response.items[1].kind, "rich_value_part");
    assert!(response.items[1].data.get("content").is_none());
    assert_eq!(response.items[2].kind, "rich_value_record");
    assert_eq!(response.items[2].data["value_count"], size);
    assert!(response.items[2].data.get("values").is_none());
    assert_eq!(response.total_items, size as u64 + 5);
    assert!(bounded_json(&response, 4096).unwrap().len() <= 4096);
}

#[test]
fn large_discrete_pivot_maps_are_individually_paginated() {
    let mut book = workbook();
    let source: BinaryRecordEvidence = model(json!({ "stream": "_SX_DB_CUR/000A", "offset": 300,
        "record_id": 213, "raw_hex": "d5000000" }));
    let size = 20_000;
    let field: BinaryPivotCacheField = model(json!({
        "index": 7, "name": "Saved", "flags": 0, "parent_field": 0, "base_field": 0,
        "declared_shared_item_count": 0, "declared_unique_item_count": 0,
        "declared_group_item_count": 0, "declared_base_item_count": 0,
        "items": [], "source": source, "other_records": [],
    }));
    let mut field = field;
    field.discrete_group_maps.push(BinaryPivotDiscreteMap {
        record_offset: 304,
        continuation_offsets: vec![308],
        item_indices: vec![65535; size],
    });
    let mut cache: BinaryPivotCache =
        model(json!({ "index": 3, "stream_id": 10, "source": source, "definition_records": [] }));
    cache.data = Some(model(json!({
        "stream": "_SX_DB_CUR/000A", "declared_record_count": 0, "source_field_count": 0,
        "total_field_count": 1, "used_record_count": 0, "source_type": 1, "flags": 0,
        "source": source, "rows_decoded": false, "fields": [], "rows": [], "other_records": [],
    })));
    cache.data.as_mut().unwrap().fields.push(field);
    book.binary_pivot_caches.push(cache);
    let mut request = InspectRequest {
        options: QueryOptions {
            page_size: 5,
            max_output_bytes: 8192,
            ..QueryOptions::default()
        },
        preview_cells: 0,
    };
    let first = inspect(&book, &request, &Limits::default()).unwrap();
    assert_eq!(first.total_items, size as u64 + 7);
    let field = first
        .items
        .iter()
        .find(|item| item.kind == "binary_pivot_cache_field")
        .unwrap();
    assert!(field.data.get("discrete_group_maps").is_none());
    let map = first
        .items
        .iter()
        .find(|item| item.kind == "binary_pivot_cache_discrete_group_map")
        .unwrap();
    assert_eq!(map.data["item_count"], size);
    assert_eq!(map.data["field_index"], 7);
    assert!(map.data.get("item_indices").is_none());
    request.options.continuation = first.continuation;
    let next = inspect(&book, &request, &Limits::default()).unwrap();
    assert_eq!(next.items[0].kind, "binary_pivot_cache_discrete_group_item");
    assert_eq!(next.items[0].data["item_index"], 0);
    assert_eq!(next.items[0].data["group_item_index"], 65535);
    assert_eq!(next.items[4].data["item_index"], 4);
    assert!(
        next.items
            .iter()
            .all(|item| item.source.sheet_id.is_none() && item.source.range.is_none())
    );
    assert!(bounded_json(&next, 8192).unwrap().len() <= 8192);
}

#[test]
fn drawing_text_visibility_survives_removal_of_shape_geometry() {
    let mut book = feature_book();
    book.sheets[0].drawing_text[0].hidden = Some(true);
    let visible = inspect_all(
        &book,
        QueryOptions {
            include_hidden: false,
            ..Default::default()
        },
    );
    assert!(!visible.iter().any(|item| item.kind == "drawing_text"));
    let all = inspect_all(&book, QueryOptions::default());
    assert!(all.iter().any(|item| item.kind == "drawing_text"));
}
