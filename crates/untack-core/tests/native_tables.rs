//! Authored Cell8 archive records; no spreadsheet program is executed.
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read};
use untack_core::{
    extract::extract_bytes,
    limits::Limits,
    model::{CoverageStatus, NativeTableRecordKind, Workbook},
    query::{InspectRequest, QueryOptions, ReadRequest, inspect, read},
};

#[path = "support/native_tables.rs"]
mod support;

#[path = "native_tables/initial_names.rs"]
mod initial_names;

#[path = "native_tables/local_3d.rs"]
mod local_3d;

#[path = "native_tables/namex.rs"]
mod namex;

#[path = "native_tables/errors_and_offsets.rs"]
mod errors_and_offsets;

#[path = "native_tables/controls.rs"]
mod controls;

use support::{column, definition, parse, record, string, style, workbook, workbook_sheets};

#[test]
fn named_properties_preserve_content_codes_counts_and_nulls_without_styles() {
    use serde_json::json;
    let mut header: Vec<_> = [
        0u32,
        0,
        0,
        0,
        999,
        42,
        2,
        3,
        0xffff_fff1,
        0,
        11,
        12,
        13,
        14,
        15,
        99,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    for value in [
        Some(""),
        Some("Display😀"),
        None,
        Some("Header"),
        Some("Data"),
        Some("Totals"),
    ] {
        header.extend(string(value));
    }
    let mut col: Vec<_> = [0u32, 0xffff, 0, 21, u32::MAX, 77]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    for value in [
        Some(""),
        Some("Caption"),
        None,
        Some("Column header"),
        Some("Column data"),
        Some("Column totals"),
    ] {
        col.extend(string(value));
    }
    col.extend([0x83, 0xde, 0xad]);
    let model = parse(workbook(
        0x1001,
        &[record(0xb005, &header), record(0xb00b, &col)],
        &[],
    ));
    let definition = &model.native_table_records[0];
    assert_eq!(
        serde_json::to_value(&definition.definition_properties).unwrap(),
        json!({
            "table_type_code": 999, "header_row_count": 2, "totals_row_count": 3,
            "totals_row_shown": true,
            "connection_id": 99, "name": "", "display_name": "Display😀",
            "comment": null
        })
    );
    let column = &model.native_table_records[1];
    assert_eq!(
        serde_json::to_value(&column.column_properties).unwrap(),
        json!({
            "column_id": 0, "totals_row_function_code": 65535,
            "query_table_field_id": 77, "name": "", "caption": "Caption",
            "totals_row_label": null
        })
    );
    assert_eq!(definition.fields[8], 0xffff_fff1);
    assert_eq!(column.flags, Some(0x83));
    assert_eq!(column.opaque_tail_hex, "dead");
    assert!(model.sheets[0].cells.is_empty());
    assert!(model.sheets[0].native_table_associations.is_empty());
    let mut json = serde_json::to_value(&model).unwrap();
    assert!(
        json["native_table_records"][0]
            .get("column_properties")
            .is_none()
    );
    for record in json["native_table_records"].as_array_mut().unwrap() {
        record
            .as_object_mut()
            .unwrap()
            .remove("definition_properties");
        record.as_object_mut().unwrap().remove("column_properties");
        record.as_object_mut().unwrap().remove("formula_evidence");
    }
    let old: Workbook = serde_json::from_value(json).unwrap();
    assert!(old.native_table_records.iter().all(|record| {
        record.definition_properties.is_none()
            && record.column_properties.is_none()
            && record.formula_evidence.is_none()
    }));
}

fn example() -> Vec<u8> {
    workbook(
        0x1001,
        &[
            record(0xb005, &definition()),
            record(0xb00b, &column()),
            record(0xb00c, &style()),
            record(0xb00d, &[]),
        ],
        &[record(0xb00a, &42u32.to_le_bytes())],
    )
}

#[test]
fn native_records_keep_source_order_null_strings_and_opaque_formula_bytes() {
    let bytes = example();
    let model = parse(bytes.clone());
    let mut stream = Vec::new();
    cfb::CompoundFile::open(Cursor::new(&bytes))
        .unwrap()
        .open_stream("/Workbook")
        .unwrap()
        .read_to_end(&mut stream)
        .unwrap();
    assert_eq!(
        model.source.sha256.to_string(),
        hex::encode(Sha256::digest(&bytes))
    );
    assert_eq!(model.native_table_records.len(), 3);
    let header = &model.native_table_records[0];
    assert_eq!(header.kind, NativeTableRecordKind::Definition);
    assert_eq!(header.range.unwrap().to_string(), "B18:H21");
    assert_eq!(header.table_id, Some(42));
    assert_eq!(header.fields.len(), 16);
    assert_eq!(header.strings[0].as_deref(), Some("표😀"));
    assert_eq!(header.strings[2], None);
    assert_eq!(header.strings.len(), 3);
    let column = &model.native_table_records[1];
    assert_eq!(column.flags, Some(0x83));
    assert_eq!(column.opaque_tail_hex, "deadbeef");
    assert_eq!(column.table_id, None);
    assert_eq!(column.range, None);
    assert_eq!(
        model.native_table_records[2].kind,
        NativeTableRecordKind::End
    );
    let sheet = &model.sheets[0];
    assert_eq!(sheet.native_table_records[0].table_id, Some(42));
    assert!(sheet.cells.is_empty());
    assert!(sheet.observed_bounds.is_none());
    for item in model
        .native_table_records
        .iter()
        .chain(&sheet.native_table_records)
    {
        let raw = hex::decode(&item.source.raw_hex).unwrap();
        let offset = item.source.offset as usize;
        assert_eq!(raw, stream[offset..offset + raw.len()]);
        assert_eq!(item.source.stream, "Workbook");
    }
    assert!(model.coverage.iter().any(|c| {
        c.feature == "native_tables" && c.status == CoverageStatus::PresentButUnsupported
    }));
    let json = serde_json::to_value(&model).unwrap();
    assert_eq!(model, serde_json::from_value(json).unwrap());
}

#[test]
fn native_table_layouts_reject_truncation_bad_ranges_and_noncolumn_trailing_bytes() {
    for (id, payload, minimum) in [
        (0xb005, definition(), 0),
        (0xb00b, column(), column().len() - 4),
    ] {
        let stops: Vec<_> = if minimum == 0 {
            (0..payload.len()).collect()
        } else {
            // Truncated formula evidence does not invalidate the containing workbook.
            (0..minimum).collect()
        };
        for end in stops {
            assert!(
                extract_bytes(
                    workbook(0x1001, &[record(id, &payload[..end])], &[]),
                    &Limits::default()
                )
                .is_err(),
                "id={id:04x}, end={end}"
            );
        }
    }
    for (offset, value) in [(0, 21u32), (4, 1_048_576), (8, 8), (12, 16_384)] {
        let mut payload = definition();
        payload[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        assert!(
            extract_bytes(
                workbook(0x1001, &[record(0xb005, &payload)], &[]),
                &Limits::default()
            )
            .is_err()
        );
    }
    for (id, mut payload) in [(0xb005, definition()), (0xb00d, vec![])] {
        payload.push(0);
        assert!(
            extract_bytes(
                workbook(0x1001, &[record(id, &payload)], &[]),
                &Limits::default()
            )
            .is_err()
        );
    }
    for size in [0, 1, 2, 3, 5] {
        assert!(
            extract_bytes(
                workbook(0x1001, &[], &[record(0xb00a, &vec![0; size])]),
                &Limits::default()
            )
            .is_err()
        );
    }
    let mut bad_utf16 = definition();
    bad_utf16[68..70].copy_from_slice(&0xdc00u16.to_le_bytes());
    assert!(
        extract_bytes(
            workbook(0x1001, &[record(0xb005, &bad_utf16)], &[]),
            &Limits::default()
        )
        .is_err()
    );
}

#[test]
fn table_evidence_obeys_metadata_raw_text_and_processing_limits() {
    for limits in [
        Limits {
            max_metadata_items: 1,
            ..Limits::default()
        },
        Limits {
            max_string_bytes: 128,
            ..Limits::default()
        },
        Limits {
            max_decoded_text_bytes: 200,
            ..Limits::default()
        },
        Limits {
            max_processing_millis: 0,
            ..Limits::default()
        },
    ] {
        assert!(matches!(
            extract_bytes(example(), &limits),
            Err(untack_core::package::PackageError::Limit(_))
        ));
    }
    let mut huge_string = definition();
    huge_string[64..68].copy_from_slice(&0x7fff_ffffu32.to_le_bytes());
    assert!(
        extract_bytes(
            workbook(0x1001, &[record(0xb005, &huge_string)], &[]),
            &Limits::default()
        )
        .is_err()
    );
}

#[test]
fn other_dialects_and_wrong_scopes_do_not_decode_native_table_records() {
    for version in [0x0600, 0x1001] {
        // Both payloads are deliberately invalid if decoded.
        let model = parse(workbook(
            version,
            &[record(0xb00a, &[])],
            &[record(0xb005, &[])],
        ));
        assert!(model.native_table_records.is_empty());
        assert!(model.sheets[0].native_table_records.is_empty());
    }
    let model = parse(workbook(
        0x0600,
        &[record(0xb005, &[]), record(0xb00b, &[])],
        &[record(0xb00a, &[])],
    ));
    assert!(model.native_table_records.is_empty());
    assert!(model.sheets[0].native_table_records.is_empty());
    let json = serde_json::to_value(&model).unwrap();
    assert!(json.get("native_table_records").is_none());
    assert!(json["sheets"][0].get("native_table_records").is_none());
}

#[test]
fn table_records_preserve_extended_headers_and_rows_above_u16() {
    let mut header = definition();
    header[0..4].copy_from_slice(&70_000u32.to_le_bytes());
    header[4..8].copy_from_slice(&1_048_575u32.to_le_bytes());
    header[8..12].copy_from_slice(&300u32.to_le_bytes());
    header[12..16].copy_from_slice(&16_383u32.to_le_bytes());
    let mut data = vec![0; 24];
    data.extend(string(Some(&"x".repeat(20_000))));
    for _ in 0..5 {
        data.extend(string(Some("")));
    }
    data.push(0);
    let column = record(0xb00b, &data);
    assert_eq!(column.len(), data.len() + 6);
    let model = parse(workbook(
        0x1001,
        &[record(0xb005, &header), column.clone()],
        &[],
    ));
    assert_eq!(
        model.native_table_records[0].range.unwrap().to_string(),
        "KO70001:XFD1048576"
    );
    let result = &model.native_table_records[1];
    assert_eq!(result.source.raw_hex, hex::encode(column));
    assert_eq!(result.strings[0].as_ref().unwrap().len(), 20_000);
    assert!(model.sheets[0].cells.is_empty());
}

#[test]
fn orphan_and_duplicate_records_remain_physical_evidence_without_id_resolution() {
    let model = parse(workbook(
        0x1001,
        &[
            record(0xb00b, &column()),
            record(0xb005, &definition()),
            record(0xb005, &definition()),
        ],
        &[
            record(0xb00a, &99u32.to_le_bytes()),
            record(0xb00a, &42u32.to_le_bytes()),
        ],
    ));
    assert_eq!(model.native_table_records.len(), 3);
    assert_eq!(
        model.native_table_records[0].kind,
        NativeTableRecordKind::Column
    );
    assert_eq!(model.sheets[0].native_table_records.len(), 2);
    assert_eq!(model.sheets[0].native_table_records[0].table_id, Some(99));
}

#[test]
fn paginated_table_metadata_has_document_or_sheet_scope_and_exact_budgets() {
    let model = parse(example());
    let limits = Limits::default();
    let mut request = InspectRequest {
        preview_cells: 0,
        options: QueryOptions {
            page_size: 1,
            text_limit: 3,
            array_limit: 32,
            ..QueryOptions::default()
        },
    };
    let mut records = Vec::new();
    loop {
        let response = inspect(&model, &request, &limits).unwrap();
        for item in &response.items {
            if item.kind == "native_table_record" {
                records.push(item.clone());
            }
        }
        if response.continuation.is_none() {
            break;
        }
        request.options.continuation = response.continuation;
    }
    assert_eq!(records.len(), 4);
    assert!(
        records[..3]
            .iter()
            .all(|r| r.source.sheet_id.is_none() && r.source.range.is_none())
    );
    assert_eq!(records[3].source.sheet_id.as_deref(), Some("sheet1"));
    assert!(records[3].source.range.is_none());
    assert!(records.iter().any(|r| !r.text_windows.is_empty()));
    assert_eq!(
        records[0].data["definition_properties"]["display_name"],
        "Dis"
    );
    assert!(records[0].text_windows.iter().any(|window| {
        window.original_path == "/definition_properties/display_name"
            && window.total_chars == 7
            && window.next_offset == Some(3)
    }));
    request.options.continuation = None;
    request.options.page_size = 1000;
    let full = inspect(&model, &request, &limits).unwrap();
    assert!(full.continuation.is_none());
    let exact = serde_json::to_vec(&full).unwrap().len() as u64 + 1;
    request.options.max_output_bytes = exact;
    assert_eq!(
        serde_json::to_value(inspect(&model, &request, &limits).unwrap()).unwrap(),
        serde_json::to_value(&full).unwrap()
    );
    request.options.max_output_bytes -= 1;
    if let Ok(short) = inspect(&model, &request, &limits) {
        assert!(short.continuation.is_some());
        assert!(serde_json::to_vec(&short).unwrap().len() as u64 + 1 < exact);
    }
    let response = read(
        &model,
        &ReadRequest {
            cells_only: false,
            options: QueryOptions::default(),
            sheet: "sheet1".into(),
            range: "Z99".parse().unwrap(),
        },
        &limits,
    )
    .unwrap();
    // References have no proven anchor and remain visible on range reads.
    assert!(
        response
            .items
            .iter()
            .any(|i| i.kind == "native_table_record"
                && i.source.sheet_id.as_deref() == Some("sheet1"))
    );
}

fn table_group(id: u32, width: u32, columns: usize, finish: bool) -> Vec<Vec<u8>> {
    let mut header = definition();
    header[12..16].copy_from_slice(&width.to_le_bytes()); // Starts at zero-based column 1.
    header[20..24].copy_from_slice(&id.to_le_bytes());
    let mut records = vec![record(0xb005, &header)];
    records.extend((0..columns).map(|_| record(0xb00b, &column())));
    records.push(record(0xb00c, &style()));
    if finish {
        records.push(record(0xb00d, &[]));
    }
    records
}

#[test]
fn unique_finalized_table_id_associates_range_and_source_indices_without_cells() {
    use untack_core::model::NativeTableAssociationStatus as Status;
    let records = table_group(42, 2, 2, true);
    let bytes = workbook(
        0x1001,
        &records,
        &vec![record(0xb00a, &42u32.to_le_bytes()); 2],
    );
    let book = parse(bytes);
    let sheet = &book.sheets[0];
    assert!(sheet.cells.is_empty());
    assert!(sheet.observed_bounds.is_none());
    assert_eq!(sheet.native_table_associations.len(), 2);
    for (index, item) in sheet.native_table_associations.iter().enumerate() {
        assert_eq!(item.method, "unique_finalized_native_table_id_v1");
        assert_eq!(item.status, Status::Linked);
        assert_eq!(item.table_id, 42);
        assert_eq!(item.reference_record_index, index);
        assert_eq!(item.definition_record_indices, [0]);
        assert_eq!(item.column_record_indices, [1, 2]);
        assert_eq!(item.end_record_indices, [3]);
        assert_eq!(item.range.unwrap().to_string(), "B18:C21");
    }
    assert!(sheet.native_table_records.iter().all(|r| r.range.is_none()));
    let mut json = serde_json::to_value(&book).unwrap();
    assert_eq!(book, serde_json::from_value(json.clone()).unwrap());
    json["sheets"][0]
        .as_object_mut()
        .unwrap()
        .remove("native_table_associations");
    let old: Workbook = serde_json::from_value(json).unwrap();
    assert!(old.sheets[0].native_table_associations.is_empty());
}

#[test]
fn zero_missing_duplicate_unfinished_and_inconsistent_table_ids_stay_unresolved() {
    use untack_core::model::NativeTableAssociationStatus as Status;
    let mut duplicate = table_group(42, 2, 2, true);
    duplicate.extend(table_group(42, 2, 2, true));
    let mut repeated_end = table_group(42, 2, 2, true);
    repeated_end.push(record(0xb00d, &[]));
    for (records, id, status, definitions) in [
        (table_group(0, 2, 2, true), 0u32, Status::ZeroId, vec![0]),
        (vec![], 99, Status::MissingDefinition, vec![]),
        (duplicate, 42, Status::AmbiguousDefinition, vec![0, 4]),
        (
            table_group(42, 2, 2, false),
            42,
            Status::MissingEnd,
            vec![0],
        ),
        (repeated_end, 42, Status::RepeatedEnd, vec![0]),
        (
            table_group(42, 2, 1, true),
            42,
            Status::ColumnCountMismatch,
            vec![0],
        ),
        (
            table_group(42, 2, 3, true),
            42,
            Status::ColumnCountMismatch,
            vec![0],
        ),
    ] {
        let book = parse(workbook(
            0x1001,
            &records,
            &[record(0xb00a, &id.to_le_bytes())],
        ));
        let association = &book.sheets[0].native_table_associations[0];
        assert_eq!(association.status, status);
        assert_eq!(association.definition_record_indices, definitions);
        assert!(association.range.is_none());
        assert!(book.sheets[0].cells.is_empty());
    }
}

#[test]
fn native_table_groups_do_not_consume_orphans_or_reassign_completed_columns() {
    use untack_core::model::NativeTableAssociationStatus as Status;
    let mut records = vec![record(0xb00b, &column()), record(0xb00d, &[])];
    records.extend(table_group(42, 1, 1, true));
    // Table 42 is already complete. These extra fields do not rewrite it.
    records.push(record(0xb00b, &column()));
    records.push(record(0xb00c, &style()));
    records.extend(table_group(43, 2, 2, false));
    records.extend(table_group(44, 1, 1, true));
    let book = parse(workbook(
        0x1001,
        &records,
        &[
            record(0xb00a, &42u32.to_le_bytes()),
            record(0xb00a, &43u32.to_le_bytes()),
            record(0xb00a, &44u32.to_le_bytes()),
        ],
    ));
    let associations = &book.sheets[0].native_table_associations;
    assert_eq!(associations[0].status, Status::Linked);
    assert_eq!(associations[0].column_record_indices, [3]);
    assert_eq!(associations[0].end_record_indices, [4]);
    assert_eq!(associations[1].status, Status::MissingEnd);
    assert_eq!(associations[2].status, Status::Linked);
    assert_eq!(associations[2].definition_record_indices, [9]);
}

#[test]
fn repeated_native_table_associations_charge_each_retained_index() {
    let records = table_group(42, 100, 100, true);
    let references = vec![record(0xb00a, &42u32.to_le_bytes()); 100];
    let bytes = workbook(0x1001, &records, &references);
    let book = extract_bytes(
        bytes.clone(),
        &Limits {
            max_cells: 1,
            ..Limits::default()
        },
    )
    .unwrap();
    assert_eq!(book.sheets[0].native_table_associations.len(), 100);
    assert!(matches!(
        extract_bytes(
            bytes,
            &Limits {
                max_metadata_items: 1000,
                ..Limits::default()
            }
        ),
        Err(untack_core::package::PackageError::Limit(_))
    ));
}

#[test]
fn native_filter_dispatch_context_preserves_zero_attempts_and_taints_uncertain_references() {
    use untack_core::model::NativeTableFilterContextStatus as Status;
    let mut globals = table_group(42, 1, 1, true);
    globals.extend(table_group(43, 1, 1, true));
    globals.extend(table_group(99, 1, 1, true));
    globals.extend(table_group(99, 1, 1, true));
    let reference = |id: u32| record(0xb00a, &id.to_le_bytes());
    let info = || record(0xb007, &0u16.to_le_bytes());
    // Criteria deliberately precede any B007 and lie outside the table width.
    let mut criterion = vec![0; 24];
    criterion[..2].copy_from_slice(&u16::MAX.to_le_bytes());
    let records = vec![
        info(),
        reference(0),
        info(),
        reference(42),
        record(0xb008, &criterion),
        reference(0),
        record(0xb006, &[]),
        info(),
        info(),
        reference(99),
        info(),
        reference(0),
        info(),
        reference(43),
        info(),
        reference(42),
        info(),
        reference(123),
        info(),
        reference(0),
        info(),
        record(0x009d, &[0, 0]),
    ];
    let book = parse(workbook(0x1001, &globals, &records));
    let filters = &book.sheets[0].binary_auto_filter_records;
    let expected = [
        (Status::NoReference, None, None),
        (Status::NoReference, None, Some(0)),
        (Status::Linked, Some(1), Some(1)),
        (Status::Linked, Some(1), Some(2)),
        (Status::Linked, Some(1), Some(2)),
        (Status::UnresolvedReference, Some(3), Some(3)),
        (Status::UnresolvedReference, Some(3), Some(4)),
        (Status::Linked, Some(5), Some(5)),
        (Status::Linked, Some(6), Some(6)),
        (Status::UnresolvedReference, Some(7), Some(7)),
        (Status::UnresolvedReference, Some(7), Some(8)),
    ];
    assert_eq!(filters.len(), expected.len() + 1);
    for (filter, (status, basis, latest)) in filters.iter().zip(expected) {
        let context = filter.native_table_context.as_ref().unwrap();
        assert_eq!(context.method, "unique_finalized_native_table_dispatch_v1");
        assert_eq!(
            (
                context.status,
                context.association_index,
                context.latest_reference_record_index
            ),
            (status, basis, latest)
        );
    }
    assert!(filters.last().unwrap().native_table_context.is_none());
    assert_eq!(filters[2].column_index, Some(u16::MAX));
    assert!(book.sheets[0].cells.is_empty());

    let mut json = serde_json::to_value(&book).unwrap();
    assert!(
        json["sheets"][0]["binary_auto_filter_records"][expected.len()]
            .get("native_table_context")
            .is_none()
    );
    assert_eq!(book, serde_json::from_value(json.clone()).unwrap());
    for filter in json["sheets"][0]["binary_auto_filter_records"]
        .as_array_mut()
        .unwrap()
    {
        filter
            .as_object_mut()
            .unwrap()
            .remove("native_table_context");
    }
    let old: Workbook = serde_json::from_value(json).unwrap();
    assert!(
        old.sheets[0]
            .binary_auto_filter_records
            .iter()
            .all(|filter| filter.native_table_context.is_none())
    );
}

#[test]
fn native_filter_context_ignores_nested_chart_references_and_resets_per_worksheet() {
    use untack_core::model::NativeTableFilterContextStatus as Status;
    let mut globals = table_group(42, 1, 1, true);
    globals.extend(table_group(43, 1, 1, true));
    let mut chart_bof = vec![0; 16];
    chart_bof[..2].copy_from_slice(&0x1001u16.to_le_bytes());
    chart_bof[2] = 0x20;
    let first = vec![
        record(0xb00a, &42u32.to_le_bytes()),
        record(0x0809, &chart_bof),
        record(0xb00a, &43u32.to_le_bytes()),
        record(0xb007, &[1, 0]),
        record(0x000a, &[]),
        record(0xb007, &[1, 0]),
    ];
    let second = vec![
        record(0xb007, &[1, 0]),
        record(0xb00a, &43u32.to_le_bytes()),
    ];
    let book = parse(workbook_sheets(0x1001, &globals, &[&first, &second]));
    assert_eq!(book.sheets.len(), 2);
    for sheet in &book.sheets {
        assert_eq!(sheet.native_table_records.len(), 1);
        assert_eq!(sheet.binary_auto_filter_records.len(), 1);
    }
    let first = book.sheets[0].binary_auto_filter_records[0]
        .native_table_context
        .as_ref()
        .unwrap();
    assert_eq!(first.status, Status::Linked);
    assert_eq!(first.association_index, Some(0));
    assert_eq!(first.latest_reference_record_index, Some(0));
    let second = book.sheets[1].binary_auto_filter_records[0]
        .native_table_context
        .as_ref()
        .unwrap();
    assert_eq!(second.status, Status::NoReference);
    assert_eq!(second.association_index, None);
    assert_eq!(second.latest_reference_record_index, None);
}

#[test]
fn all_nonzero_unresolved_associations_taint_native_filter_context() {
    use untack_core::model::NativeTableFilterContextStatus as Status;
    let mut repeated = table_group(99, 1, 1, true);
    repeated.push(record(0xb00d, &[]));
    for unresolved in [
        table_group(99, 1, 1, false),
        repeated,
        table_group(99, 2, 1, true),
    ] {
        let mut globals = table_group(42, 1, 1, true);
        globals.extend(unresolved);
        let book = parse(workbook(
            0x1001,
            &globals,
            &[
                record(0xb00a, &42u32.to_le_bytes()),
                record(0xb00a, &99u32.to_le_bytes()),
                record(0xb00a, &0u32.to_le_bytes()),
                record(0xb009, &[0, 0, 5, 0, 0, 0]),
            ],
        ));
        let context = book.sheets[0].binary_auto_filter_records[0]
            .native_table_context
            .as_ref()
            .unwrap();
        assert_eq!(context.status, Status::UnresolvedReference);
        assert_eq!(context.association_index, Some(1));
        assert_eq!(context.latest_reference_record_index, Some(2));
    }
}

#[test]
fn native_filter_context_is_visible_on_inspect_and_unanchored_range_reads() {
    let book = parse(workbook(
        0x1001,
        &table_group(42, 1, 1, true),
        &[
            record(0xb00a, &42u32.to_le_bytes()),
            record(0xb007, &[1, 0]),
            record(0x009d, &[1, 0]),
        ],
    ));
    let limits = Limits::default();
    let mut request = InspectRequest {
        preview_cells: 0,
        options: QueryOptions {
            page_size: 1,
            ..QueryOptions::default()
        },
    };
    let mut found = Vec::new();
    loop {
        let page = inspect(&book, &request, &limits).unwrap();
        found.extend(
            page.items
                .into_iter()
                .filter(|item| item.kind == "binary_auto_filter_record"),
        );
        if page.continuation.is_none() {
            break;
        }
        request.options.continuation = page.continuation;
    }
    let page = read(
        &book,
        &ReadRequest {
            cells_only: false,
            options: QueryOptions::default(),
            sheet: "sheet1".into(),
            range: "Z99".parse().unwrap(),
        },
        &limits,
    )
    .unwrap();
    let from_read: Vec<_> = page
        .items
        .into_iter()
        .filter(|item| item.kind == "binary_auto_filter_record")
        .collect();
    for items in [&found, &from_read] {
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0].data["native_table_context"],
            serde_json::json!({
                "method": "unique_finalized_native_table_dispatch_v1",
                "status": "linked",
                "association_index": 0,
                "latest_reference_record_index": 0,
            })
        );
        assert!(items[1].data.get("native_table_context").is_none());
        assert!(
            items.iter().all(|item| item.source.range.is_none()
                && item.source.sheet_id.as_deref() == Some("sheet1"))
        );
    }
}

#[test]
fn table_association_queries_use_derived_ranges_and_paginate_source_indices() {
    let book = parse(workbook(
        0x1001,
        &table_group(42, 2, 2, true),
        &[
            record(0xb00a, &42u32.to_le_bytes()),
            record(0xb00a, &99u32.to_le_bytes()),
        ],
    ));
    let mut request = InspectRequest {
        preview_cells: 0,
        options: QueryOptions {
            page_size: 1,
            array_limit: 1,
            ..QueryOptions::default()
        },
    };
    let mut found = Vec::new();
    loop {
        let page = inspect(&book, &request, &Limits::default()).unwrap();
        found.extend(
            page.items
                .into_iter()
                .filter(|i| i.kind == "native_table_association"),
        );
        if page.continuation.is_none() {
            break;
        }
        request.options.continuation = page.continuation;
    }
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].source.range.unwrap().to_string(), "B18:C21");
    assert!(found[1].source.range.is_none());
    assert!(!found[0].array_windows.is_empty());
    for (range, count) in [("B19", 2), ("Z99", 1)] {
        let page = read(
            &book,
            &ReadRequest {
                cells_only: false,
                options: QueryOptions::default(),
                sheet: "sheet1".into(),
                range: range.parse().unwrap(),
            },
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(
            page.items
                .iter()
                .filter(|i| i.kind == "native_table_association")
                .count(),
            count
        );
        assert!(page.items.iter().all(|i| i.kind != "cell"));
    }
}

#[test]
fn formula_sections_retain_source_boundaries_and_are_visible_through_queries() {
    use untack_core::model::NativeTableFormulaStatus;
    let mut payload = column();
    payload.truncate(payload.len() - 5);
    payload.push(3);
    let offset = payload.len();
    // First section: native one-cell array. Second: integer literal.
    let tail = [
        0xa5, 8, 0, 0x20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0xf0, 0x3f,
        0x42, 3, 0, 0x1e, 42, 0,
    ];
    payload.extend(tail);
    let bytes = workbook(0x1001, &[record(0xb00b, &payload)], &[]);
    let book = parse(bytes.clone());
    let item = &book.native_table_records[0];
    let evidence = item.formula_evidence.as_ref().unwrap();
    assert_eq!(
        book.source.sha256.to_string(),
        hex::encode(Sha256::digest(&bytes))
    );
    assert_eq!(item.source.raw_hex, hex::encode(record(0xb00b, &payload)));
    assert_eq!(item.opaque_tail_hex, hex::encode(tail));
    assert_eq!(evidence.status, NativeTableFormulaStatus::Complete);
    assert_eq!(evidence.sections.len(), 2);
    assert_eq!(evidence.sections[0].payload_offset, offset as u64);
    assert_eq!(evidence.sections[1].payload_offset, (offset + 26) as u64);
    assert_eq!(evidence.sections[0].tokens_hex, "2000000000000000");
    assert_eq!(
        evidence.sections[0].extra_hex,
        "00000000000001000000000000f03f"
    );
    assert_eq!(evidence.sections[1].tokens_hex, "1e2a00");
    assert!(book.sheets[0].cells.is_empty());
    assert!(book.sheets[0].observed_bounds.is_none());
    let mut request = InspectRequest {
        preview_cells: 0,
        options: QueryOptions {
            page_size: 1,
            array_limit: 1,
            ..QueryOptions::default()
        },
    };
    let mut found = None;
    loop {
        let page = inspect(&book, &request, &Limits::default()).unwrap();
        for item in page.items {
            if item.kind == "native_table_record" {
                found = Some(serde_json::to_value(item).unwrap());
            }
        }
        if page.continuation.is_none() {
            break;
        }
        request.options.continuation = page.continuation;
    }
    let found = found.unwrap();
    assert_eq!(
        found["data"]["formula_evidence"]["sections"][0]["tokens_hex"],
        "2000000000000000"
    );
    assert_eq!(
        found["data"]["formula_evidence"]["sections"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(found["array_windows"].as_array().unwrap().iter().any(|w| {
        w["path"] == "/formula_evidence/sections" && w["total_items"] == 2 && w["next_offset"] == 1
    }));
    assert!(book.coverage.iter().any(|c| {
        c.feature == "native_tables"
            && c.status == CoverageStatus::PresentButUnsupported
            && c.detail
                .as_ref()
                .unwrap()
                .contains("2 sections across 1 columns")
    }));
    let mut old = serde_json::to_value(&book).unwrap();
    old["native_table_records"][0]
        .as_object_mut()
        .unwrap()
        .remove("formula_evidence");
    let old: Workbook = serde_json::from_value(old).unwrap();
    assert!(old.native_table_records[0].formula_evidence.is_none());
    assert_eq!(
        old.native_table_records[0].opaque_tail_hex,
        item.opaque_tail_hex
    );
}

#[test]
fn table_token_text_preserves_source_roles_and_recovers_unicode_query_windows() {
    use untack_core::model::{NativeTableFormulaRole, NativeTableFormulaStatus};
    let literal = "가나다😀\"9";
    let utf16: Vec<_> = literal.encode_utf16().collect();
    let mut tokens = vec![0x17];
    tokens.extend((utf16.len() as u16).to_le_bytes());
    tokens.push(1);
    tokens.extend(utf16.into_iter().flat_map(u16::to_le_bytes));
    let mut payload = column();
    payload[4..8].copy_from_slice(&9u32.to_le_bytes());
    payload.truncate(payload.len() - 5);
    payload.push(3);
    let offset = payload.len();
    for flags in [0xa5, 0] {
        payload.push(flags);
        payload.extend((tokens.len() as u16).to_le_bytes());
        payload.extend(&tokens);
    }
    let bytes = workbook(0x1001, &[record(0xb00b, &payload)], &[]);
    let book = parse(bytes.clone());
    assert_eq!(
        book.source.sha256.to_string(),
        hex::encode(Sha256::digest(&bytes))
    );
    let record = &book.native_table_records[0];
    assert_eq!(
        record.source.raw_hex,
        hex::encode(support::record(0xb00b, &payload))
    );
    let evidence = record.formula_evidence.as_ref().unwrap();
    assert_eq!(evidence.status, NativeTableFormulaStatus::Complete);
    let expected = format!("\"{}\"", literal.replace('"', "\"\""));
    for (index, section) in evidence.sections.iter().enumerate() {
        assert_eq!(
            section.payload_offset,
            (offset + index * (3 + tokens.len())) as u64
        );
        assert_eq!(section.tokens_hex, hex::encode(&tokens));
        assert_eq!(section.flags, if index == 0 { 0xa5 } else { 0 });
        assert_eq!(
            section.role,
            if index == 0 {
                None
            } else {
                Some(NativeTableFormulaRole::CustomTotals)
            }
        );
        assert!(section.token_expression_issue.is_none());
        let expression = section.token_expression.as_ref().unwrap();
        assert_eq!(expression.method, "cell8_unbound_a1_tokens_v18");
        assert_eq!(expression.value, expected);
    }
    assert!(book.sheets[0].cells.is_empty());
    assert!(book.sheets[0].observed_bounds.is_none());
    assert!(
        book.coverage
            .iter()
            .any(|c| c.feature == "native_tables"
                && c.status == CoverageStatus::PresentButUnsupported)
    );

    // Recover the second section through array + Unicode scalar text windows.
    let path = "/formula_evidence/sections/1/token_expression/value";
    let mut recovered = String::new();
    let mut offset = 0;
    loop {
        let mut options = QueryOptions {
            page_size: 1000,
            array_limit: 1,
            text_limit: 3,
            text_offset: offset,
            expected_file_hash: Some(book.source.sha256.clone()),
            ..Default::default()
        };
        options
            .window_offsets
            .insert("/formula_evidence/sections".into(), 1);
        let page = inspect(
            &book,
            &InspectRequest {
                preview_cells: 0,
                options,
            },
            &Limits::default(),
        )
        .unwrap();
        let item = page
            .items
            .iter()
            .find(|item| item.kind == "native_table_record")
            .unwrap();
        assert!(item.source.sheet_id.is_none());
        assert!(item.source.range.is_none());
        recovered.push_str(
            item.data["formula_evidence"]["sections"][0]["token_expression"]["value"]
                .as_str()
                .unwrap(),
        );
        let window = item
            .text_windows
            .iter()
            .find(|window| window.original_path == path)
            .unwrap();
        assert_eq!(
            window.path,
            "/formula_evidence/sections/0/token_expression/value"
        );
        match window.next_offset {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(recovered, expected);
    let serialized = serde_json::to_value(&book).unwrap();
    let roundtrip: Workbook = serde_json::from_value(serialized.clone()).unwrap();
    assert_eq!(serde_json::to_value(roundtrip).unwrap(), serialized);
    let mut old = serialized;
    for section in old["native_table_records"][0]["formula_evidence"]["sections"]
        .as_array_mut()
        .unwrap()
    {
        section.as_object_mut().unwrap().remove("token_expression");
        section
            .as_object_mut()
            .unwrap()
            .remove("token_expression_issue");
    }
    let old: Workbook = serde_json::from_value(old).unwrap();
    assert!(
        old.native_table_records[0]
            .formula_evidence
            .as_ref()
            .unwrap()
            .sections
            .iter()
            .all(|s| s.token_expression.is_none() && s.token_expression_issue.is_none())
    );
    assert_eq!(
        untack_core::export::markdown(&book, None, &Limits::default()).unwrap(),
        untack_core::export::markdown(&old, None, &Limits::default()).unwrap()
    );
}

#[test]
fn ordinary_table_formula_text_keeps_worksheet_binding_unresolved() {
    for (first_flags, last_flags, expected) in [
        (0, 0, "SUM($B$5:$D$9)"),
        (0x40, 0x80, "SUM(B$5:$D9)"),
        (0xc0, 0xc0, "SUM(B5:D9)"),
    ] {
        let mut payload = column();
        payload[4..8].copy_from_slice(&9u32.to_le_bytes());
        payload.truncate(payload.len() - 5);
        payload.push(2);
        // SUM of a saved ordinary native area, in the custom-totals section.
        let tokens = [
            0x45,
            4,
            0,
            0,
            0,
            8,
            0,
            0,
            0,
            1,
            first_flags,
            3,
            last_flags,
            0x42,
            1,
            4,
            0,
        ];
        payload.push(0);
        payload.extend((tokens.len() as u16).to_le_bytes());
        payload.extend(tokens);
        let bytes = workbook(0x1001, &[record(0xb00b, &payload)], &[]);
        let book = parse(bytes.clone());
        assert_eq!(
            book.source.sha256.to_string(),
            hex::encode(Sha256::digest(&bytes))
        );
        let physical = &book.native_table_records[0];
        assert_eq!(
            physical.source.raw_hex,
            hex::encode(record(0xb00b, &payload))
        );
        let section = &physical.formula_evidence.as_ref().unwrap().sections[0];
        assert_eq!(section.tokens_hex, hex::encode(tokens));
        assert_eq!(
            section.role,
            Some(untack_core::model::NativeTableFormulaRole::CustomTotals)
        );
        assert_eq!(
            section.token_expression.as_ref().unwrap().method,
            "cell8_unbound_a1_tokens_v18"
        );
        assert_eq!(section.token_expression.as_ref().unwrap().value, expected);
        assert!(section.token_expression_issue.is_none());
        assert!(book.sheets[0].cells.is_empty());
        assert!(book.sheets[0].observed_bounds.is_none());
        assert!(book.sheets[0].native_table_associations.is_empty());
        let page = inspect(
            &book,
            &InspectRequest {
                preview_cells: 0,
                options: QueryOptions {
                    page_size: 1000,
                    ..Default::default()
                },
            },
            &Limits::default(),
        )
        .unwrap();
        let item = page
            .items
            .iter()
            .find(|item| item.kind == "native_table_record")
            .unwrap();
        assert!(item.source.sheet_id.is_none());
        assert!(item.source.range.is_none());
        assert_eq!(
            item.data["formula_evidence"]["sections"][0]["token_expression"]["value"],
            expected
        );
    }
}

#[test]
fn table_reference_operators_preserve_framing_and_saved_grouping() {
    use untack_core::model::NativeTableFormulaStatus;
    let left = [0x24, 0, 0, 0, 0, 0, 0xc0];
    let right = [0x64, 1, 0, 0, 0, 1, 0xc0];
    for (suffix, expected) in [
        (vec![0x11], Some("A1:B2")),
        (vec![0x0f], Some("A1 B2")),
        (vec![0x10], Some("A1,B2")),
        (vec![0x10, 0x15, 0x42, 1, 4, 0], Some("SUM((A1,B2))")),
        (vec![0x10, 0x42, 1, 4, 0], None),
    ] {
        let tokens = [left.as_slice(), right.as_slice(), &suffix].concat();
        let mut payload = column();
        payload[4..8].copy_from_slice(&9u32.to_le_bytes());
        payload.truncate(payload.len() - 5);
        payload.push(3);
        for flags in [0xa5, 0] {
            payload.push(flags);
            payload.extend((tokens.len() as u16).to_le_bytes());
            payload.extend(&tokens);
        }
        let bytes = workbook(0x1001, &[record(0xb00b, &payload)], &[]);
        let book = parse(bytes.clone());
        assert_eq!(
            book.source.sha256.to_string(),
            hex::encode(Sha256::digest(bytes))
        );
        let physical = &book.native_table_records[0];
        assert_eq!(
            physical.source.raw_hex,
            hex::encode(record(0xb00b, &payload))
        );
        let evidence = physical.formula_evidence.as_ref().unwrap();
        assert_eq!(evidence.status, NativeTableFormulaStatus::Complete);
        assert_eq!(evidence.sections.len(), 2);
        for (index, section) in evidence.sections.iter().enumerate() {
            assert_eq!(section.tokens_hex, hex::encode(&tokens));
            assert_eq!(section.flag_bit, index as u8);
            assert_eq!(section.role.is_some(), index == 1);
            assert_eq!(
                section.token_expression.as_ref().map(|e| e.value.as_str()),
                expected
            );
            assert_eq!(section.token_expression_issue.is_some(), expected.is_none());
        }
        assert!(book.sheets[0].cells.is_empty());
        assert!(book.sheets[0].native_table_associations.is_empty());
        let page = inspect(&book, &InspectRequest::default(), &Limits::default()).unwrap();
        let item = page
            .items
            .iter()
            .find(|item| item.kind == "native_table_record")
            .unwrap();
        assert!(item.source.sheet_id.is_none());
        assert!(item.source.range.is_none());
        assert_eq!(
            item.data["formula_evidence"]["sections"][0]["token_expression"]["value"],
            serde_json::to_value(expected).unwrap()
        );
    }
}

#[test]
fn table_expression_failures_do_not_change_framing_or_erase_earlier_sections() {
    use untack_core::model::NativeTableFormulaStatus;
    for (second, status, count) in [
        (
            vec![0, 7, 0, 0x4c, 0, 0, 0, 0, 0, 0x40],
            NativeTableFormulaStatus::Complete,
            2,
        ),
        (vec![0, 1, 0, 0x03], NativeTableFormulaStatus::Complete, 2),
        (vec![0, 3, 0, 0x1e], NativeTableFormulaStatus::Truncated, 1),
    ] {
        let mut payload = column();
        payload.truncate(payload.len() - 5);
        payload.extend([3, 0, 3, 0, 0x1e, 42, 0]);
        payload.extend(&second);
        let book = parse(workbook(0x1001, &[record(0xb00b, &payload)], &[]));
        let evidence = book.native_table_records[0]
            .formula_evidence
            .as_ref()
            .unwrap();
        assert_eq!(evidence.status, status);
        assert_eq!(evidence.sections.len(), count);
        assert_eq!(
            evidence.sections[0]
                .token_expression
                .as_ref()
                .unwrap()
                .value,
            "42"
        );
        if count == 2 {
            assert!(evidence.sections[1].token_expression.is_none());
            assert!(evidence.sections[1].token_expression_issue.is_some());
            assert_eq!(evidence.sections[1].tokens_hex, hex::encode(&second[3..]));
        }
        assert!(book.sheets[0].cells.is_empty());
    }
}

#[test]
fn native_totals_function_labels_preserve_codes_unknowns_and_old_models() {
    for (code, label) in [
        (0u32, Some("none")),
        (1, Some("average")),
        (2, Some("count")),
        (3, Some("count_numbers")),
        (4, Some("maximum")),
        (5, Some("minimum")),
        (6, Some("sum")),
        (7, Some("standard_deviation")),
        (8, Some("variance")),
        (9, Some("custom")),
        (10, None),
        (65536, None),
        (u32::MAX, None),
    ] {
        let mut payload = column();
        payload[4..8].copy_from_slice(&code.to_le_bytes());
        let bytes = workbook(0x1001, &[record(0xb00b, &payload)], &[]);
        let model = parse(bytes.clone());
        let item = &model.native_table_records[0];
        assert_eq!(
            model.source.sha256.to_string(),
            hex::encode(Sha256::digest(&bytes))
        );
        assert_eq!(item.source.raw_hex, hex::encode(record(0xb00b, &payload)));
        assert_eq!(item.fields[1], code);
        assert_eq!(
            item.column_properties
                .as_ref()
                .unwrap()
                .totals_row_function_code,
            code
        );
        let mut value = serde_json::to_value(&model).unwrap();
        let properties = &mut value["native_table_records"][0]["column_properties"];
        assert_eq!(
            properties
                .get("totals_row_function")
                .and_then(|v| v.as_str()),
            label
        );
        properties
            .as_object_mut()
            .unwrap()
            .remove("totals_row_function");
        let old: Workbook = serde_json::from_value(value).unwrap();
        assert_eq!(
            old.native_table_records[0]
                .column_properties
                .as_ref()
                .unwrap()
                .totals_row_function,
            None
        );
        assert_eq!(old.native_table_records[0].fields[1], code);
        assert!(model.sheets[0].cells.is_empty());
        assert!(
            model.coverage.iter().any(|c| c.feature == "native_tables"
                && c.status == CoverageStatus::PresentButUnsupported)
        );
        let page = inspect(
            &model,
            &InspectRequest {
                preview_cells: 0,
                options: QueryOptions {
                    page_size: 256,
                    ..Default::default()
                },
            },
            &Limits::default(),
        )
        .unwrap();
        let found = page
            .items
            .iter()
            .find(|i| i.kind == "native_table_record")
            .unwrap();
        let projected = serde_json::to_value(found).unwrap();
        assert_eq!(
            projected["data"]["column_properties"]
                .get("totals_row_function")
                .and_then(|v| v.as_str()),
            label
        );
        assert_eq!(
            untack_core::export::markdown(&model, None, &Limits::default()).unwrap(),
            untack_core::export::markdown(&old, None, &Limits::default()).unwrap()
        );
    }
}

#[test]
fn custom_totals_role_requires_second_section_and_exact_native_function_code() {
    use untack_core::model::{NativeTableFormulaRole, NativeTableFormulaStatus};
    for code in [0u32, 1, 8, 9, 10, 0x10009, u32::MAX] {
        for flags in [1, 2, 3, 0x83] {
            let mut payload = column();
            payload[4..8].copy_from_slice(&code.to_le_bytes());
            payload.truncate(payload.len() - 5);
            payload.push(flags);
            for bit in [0, 1] {
                if flags & (1 << bit) != 0 {
                    payload.extend_from_slice(&[0, 3, 0, 0x1e, 42, 0]);
                }
            }
            let bytes = workbook(0x1001, &[record(0xb00b, &payload)], &[]);
            let book = parse(bytes.clone());
            let item = &book.native_table_records[0];
            assert_eq!(
                book.source.sha256.to_string(),
                hex::encode(Sha256::digest(&bytes))
            );
            assert_eq!(item.source.raw_hex, hex::encode(record(0xb00b, &payload)));
            let evidence = item.formula_evidence.as_ref().unwrap();
            assert_eq!(
                evidence.status,
                if flags == 0x83 {
                    NativeTableFormulaStatus::Unsupported
                } else {
                    NativeTableFormulaStatus::Complete
                }
            );
            for section in &evidence.sections {
                assert_eq!(
                    section.role,
                    (code == 9 && section.flag_bit == 1)
                        .then_some(NativeTableFormulaRole::CustomTotals)
                );
            }
            assert!(book.sheets[0].cells.is_empty());
            let page = inspect(&book, &InspectRequest::default(), &Limits::default()).unwrap();
            let query = page
                .items
                .iter()
                .find(|item| item.kind == "native_table_record")
                .unwrap();
            let value = serde_json::to_value(query).unwrap();
            assert_eq!(
                value["data"]["formula_evidence"],
                serde_json::to_value(evidence).unwrap()
            );
            let mut old = serde_json::to_value(&book).unwrap();
            for section in old["native_table_records"][0]["formula_evidence"]["sections"]
                .as_array_mut()
                .unwrap()
            {
                section.as_object_mut().unwrap().remove("role");
            }
            let old: Workbook = serde_json::from_value(old).unwrap();
            assert!(
                old.native_table_records[0]
                    .formula_evidence
                    .as_ref()
                    .unwrap()
                    .sections
                    .iter()
                    .all(|section| section.role.is_none())
            );
        }
    }
    let mut payload = column();
    payload[4..8].copy_from_slice(&9u32.to_le_bytes());
    payload.truncate(payload.len() - 5);
    payload.extend_from_slice(&[3, 0, 3, 0, 0x1e, 42, 0, 0, 3, 0, 0x1e]);
    let book = parse(workbook(0x1001, &[record(0xb00b, &payload)], &[]));
    let evidence = book.native_table_records[0]
        .formula_evidence
        .as_ref()
        .unwrap();
    assert_eq!(evidence.status, NativeTableFormulaStatus::Truncated);
    assert_eq!(evidence.sections.len(), 1);
    assert!(evidence.sections[0].role.is_none());
    assert_eq!(evidence.unparsed_tail_hex, "0003001e");
}
