//! Authored BIFF8/Cell8 filters. Criteria are metadata, never applied to cells.
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read, Write};
use untack_core::{
    extract::extract_bytes,
    limits::Limits,
    model::{BinaryFilterContext, BinaryFilterRecordKind, CellValue, Workbook},
    package::PackageError,
    query::{InspectRequest, QueryOptions, ReadRequest, inspect, read},
};

fn record(id: u16, payload: &[u8]) -> Vec<u8> {
    [
        id.to_le_bytes().as_slice(),
        &(payload.len() as u16).to_le_bytes(),
        payload,
    ]
    .concat()
}
fn workbook(cell8: bool, records: &[Vec<u8>]) -> Vec<u8> {
    workbook_with_globals(cell8, &[], records)
}

fn workbook_with_globals(cell8: bool, globals: &[Vec<u8>], records: &[Vec<u8>]) -> Vec<u8> {
    let mut bof = vec![0; 16];
    bof[..2].copy_from_slice(&(if cell8 { 0x1001u16 } else { 0x0600 }).to_le_bytes());
    bof[2] = 5;
    let mut stream = record(0x809, &bof);
    let pointer = stream.len() + 4;
    let mut bound = vec![0, 0, 0, 0, 0, 0, 1, 0, b'S'];
    if cell8 {
        bound.push(0);
    }
    stream.extend(record(0x85, &bound));
    stream.extend(globals.iter().flatten());
    stream.extend(record(0xa, &[]));
    let offset = stream.len() as u32;
    stream[pointer..pointer + 4].copy_from_slice(&offset.to_le_bytes());
    bof[2] = 0x10;
    stream.extend(record(0x809, &bof));
    let mut number = vec![0; if cell8 { 8 } else { 6 }];
    number.extend(1.0f64.to_le_bytes());
    stream.extend(record(0x203, &number));
    stream.extend(records.iter().flatten());
    stream.extend(record(0xa, &[]));
    let mut cfb = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    cfb.create_stream("/Workbook")
        .unwrap()
        .write_all(&stream)
        .unwrap();
    cfb.into_inner().into_inner()
}
fn parse(cell8: bool, records: &[Vec<u8>]) -> Workbook {
    extract_bytes(workbook(cell8, records), &Limits::default()).unwrap()
}
fn operand(kind: u8, comparison: u8, data: &[u8]) -> [u8; 10] {
    let mut value = [0; 10];
    value[0] = kind;
    value[1] = comparison;
    value[2..2 + data.len()].copy_from_slice(data);
    value
}
fn string_operand(count: u8) -> [u8; 10] {
    operand(6, 2, &[0, 0, 0, 0, count, 1, 0, 0])
}
fn criteria(first: [u8; 10], second: [u8; 10], flags: u16, tail: &[u8]) -> Vec<u8> {
    [
        3u16.to_le_bytes().as_slice(),
        &flags.to_le_bytes(),
        &first,
        &second,
        tail,
    ]
    .concat()
}
fn text(value: &str, wide: bool, flags: u8) -> Vec<u8> {
    let mut bytes = vec![flags];
    if wide {
        bytes.extend(value.encode_utf16().flat_map(u16::to_le_bytes));
    } else {
        bytes.extend(value.chars().map(|ch| ch as u8));
    }
    bytes
}

fn filter_database(cell8: bool, name: &str, builtin: bool, scope: u16, tokens: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; 14];
    bytes[0] = if builtin { 0x21 } else { 1 };
    bytes[3] = name.len() as u8;
    bytes[4..6].copy_from_slice(&(tokens.len() as u16).to_le_bytes());
    bytes[8..10].copy_from_slice(&scope.to_le_bytes());
    bytes.extend(text(name, cell8, 0));
    bytes.extend(tokens);
    record(0x0018, &bytes)
}

fn filter_database_area(cell8: bool, last_column: u16) -> Vec<u8> {
    let mut tokens = vec![0x3b, 0, 0];
    for row in [2_u32, 14] {
        if cell8 {
            tokens.extend(row.to_le_bytes());
        } else {
            tokens.extend((row as u16).to_le_bytes());
        }
    }
    tokens.extend(1u16.to_le_bytes());
    tokens.extend(last_column.to_le_bytes());
    tokens
}

#[test]
fn saved_filter_ranges_link_exact_name_info_and_criteria_on_both_formats() {
    for (bytes, sheet_index, range, mapped_columns, association_count) in [
        (
            include_bytes!("../../../fixtures/hancell/filters-native.cell").as_slice(),
            0,
            "B3:D15",
            &[2, 3][..],
            8,
        ),
        (
            include_bytes!("../../../fixtures/hancell/filters-biff8.xls").as_slice(),
            0,
            "B3:D15",
            &[2, 3][..],
            8,
        ),
        (
            include_bytes!("../../../fixtures/hancell/filter-top-native.cell").as_slice(),
            2,
            "A1:C8",
            &[2][..],
            2,
        ),
        (
            include_bytes!("../../../fixtures/hancell/filter-bottom-biff8.xls").as_slice(),
            2,
            "A1:C8",
            &[2][..],
            2,
        ),
    ] {
        let limits = Limits::default();
        let book = extract_bytes(bytes.to_vec(), &limits).unwrap();
        let sheet = &book.sheets[sheet_index];
        let filter = sheet.binary_worksheet_auto_filter.as_ref().unwrap();
        assert_eq!(filter.range.to_string(), range);
        assert_eq!(
            book.sheets
                .iter()
                .filter(|sheet| sheet.binary_worksheet_auto_filter.is_some())
                .count(),
            association_count
        );
        let name = &book.defined_names[filter.defined_name_index];
        assert_eq!(name.name, "_xlnm._FilterDatabase");
        assert_eq!(
            name.scope,
            untack_core::model::NameScope::Sheet {
                sheet_id: sheet.id.clone(),
            }
        );
        let source = &filter.defined_name_source;
        assert_eq!(source.record_id, 0x0018);
        let mut stream = Vec::new();
        cfb::CompoundFile::open(Cursor::new(bytes))
            .unwrap()
            .open_stream("/Workbook")
            .unwrap()
            .read_to_end(&mut stream)
            .unwrap();
        let raw = hex::decode(&source.raw_hex).unwrap();
        let offset = source.offset as usize;
        assert_eq!(raw, stream[offset..offset + raw.len()]);
        let info = &sheet.binary_auto_filter_records[filter.info_record_index];
        assert_eq!(info.source.record_id, 0x009d);
        assert_eq!(info.column_count, Some(3));
        assert_eq!(filter.criteria.len(), mapped_columns.len());
        for (criterion, &expected_column) in filter.criteria.iter().zip(mapped_columns) {
            assert_eq!(criterion.worksheet_column, expected_column);
            let record = &sheet.binary_auto_filter_records[criterion.record_index];
            assert_eq!(record.source.record_id, 0x009e);
            assert_eq!(
                filter.range.start().column() + u32::from(record.column_index.unwrap()),
                expected_column
            );
        }

        let options = QueryOptions {
            page_size: limits.max_response_items,
            ..QueryOptions::default()
        };
        let overview = inspect(
            &book,
            &InspectRequest {
                preview_cells: 0,
                options: options.clone(),
            },
            &limits,
        )
        .unwrap();
        let item = overview
            .items
            .iter()
            .find(|item| {
                item.kind == "binary_worksheet_auto_filter"
                    && item.source.sheet_id.as_ref() == Some(&sheet.id)
            })
            .unwrap();
        assert_eq!(item.source.file_hash, book.source.sha256);
        assert_eq!(item.source.range, Some(filter.range));
        assert_eq!(item.data, serde_json::to_value(filter).unwrap());

        let mut request = ReadRequest {
            cells_only: false,
            options,
            sheet: sheet.id.clone(),
            range: filter.range.start().into(),
        };
        let inside = read(&book, &request, &limits).unwrap();
        assert!(
            inside
                .items
                .iter()
                .any(|item| item.kind == "binary_worksheet_auto_filter")
        );
        assert_eq!(
            inside
                .items
                .iter()
                .filter(|item| item.kind == "binary_auto_filter_record")
                .count(),
            filter.criteria.len() + 2
        );
        request.range = "Z100".parse().unwrap();
        let outside = read(&book, &request, &limits).unwrap();
        assert!(
            outside
                .items
                .iter()
                .all(|item| item.kind != "binary_worksheet_auto_filter")
        );
        let physical: Vec<_> = outside
            .items
            .iter()
            .filter(|item| item.kind == "binary_auto_filter_record")
            .collect();
        assert_eq!(physical.len(), 1);
        assert_eq!(physical[0].data["kind"], "filter_mode");
        assert!(physical[0].source.range.is_none());

        let mut old_json = serde_json::to_value(&book).unwrap();
        assert_eq!(book, serde_json::from_value(old_json.clone()).unwrap());
        old_json["sheets"][sheet_index]
            .as_object_mut()
            .unwrap()
            .remove("binary_worksheet_auto_filter");
        let old: Workbook = serde_json::from_value(old_json).unwrap();
        assert!(
            old.sheets[sheet_index]
                .binary_worksheet_auto_filter
                .is_none()
        );
    }
}

#[test]
fn uncertain_worksheet_filter_ranges_leave_physical_records_unanchored() {
    let limits = Limits::default();
    let supbook = record(0x01ae, &[1, 0, 1, 4]);
    let xti = record(0x0017, &[1, 0, 0, 0, 0, 0, 0, 0]);
    let info = record(0x009d, &[3, 0]);
    let mut zero_column = criteria([0; 10], [0; 10], 0, &[]);
    let out_of_bounds = record(0x009e, &zero_column);
    zero_column[0] = 0;
    let valid_criterion = record(0x009e, &zero_column);
    for cell8 in [false, true] {
        let area = filter_database_area(cell8, 3);
        let name = filter_database(cell8, "\u{d}", true, 1, &area);
        let scoped = vec![supbook.clone(), xti.clone(), name.clone()];
        let valid_filters = vec![info.clone(), valid_criterion.clone()];
        let mut compound_area = area.clone();
        compound_area.extend_from_slice(&area);
        compound_area.push(0x10);
        let relative_area = filter_database_area(cell8, 0x4003);
        for (label, globals, filters) in [
            ("stale name", scoped.clone(), vec![]),
            (
                "duplicate NAME",
                [scoped.clone(), vec![name.clone()]].concat(),
                valid_filters.clone(),
            ),
            (
                "late XTI",
                vec![supbook.clone(), name.clone(), xti.clone()],
                valid_filters.clone(),
            ),
            (
                "late SUPBOOK",
                vec![xti.clone(), supbook.clone(), name.clone()],
                valid_filters.clone(),
            ),
            (
                "nonlocal link",
                vec![record(0x01ae, &[1, 0, 1, 0x3a]), xti.clone(), name.clone()],
                valid_filters.clone(),
            ),
            (
                "different sheet target",
                vec![
                    supbook.clone(),
                    record(0x0017, &[1, 0, 0, 0, 1, 0, 1, 0]),
                    name.clone(),
                ],
                valid_filters.clone(),
            ),
            (
                "sheet span",
                vec![
                    supbook.clone(),
                    record(0x0017, &[1, 0, 0, 0, 0, 0, 1, 0]),
                    name.clone(),
                ],
                valid_filters.clone(),
            ),
            (
                "workbook scope",
                vec![
                    supbook.clone(),
                    xti.clone(),
                    filter_database(cell8, "\u{d}", true, 0, &area),
                ],
                valid_filters.clone(),
            ),
            (
                "ordinary name spelling",
                vec![
                    supbook.clone(),
                    xti.clone(),
                    filter_database(cell8, "_xlnm._FilterDatabase", false, 1, &area),
                ],
                valid_filters.clone(),
            ),
            (
                "compound formula",
                vec![
                    supbook.clone(),
                    xti.clone(),
                    filter_database(cell8, "\u{d}", true, 1, &compound_area),
                ],
                valid_filters.clone(),
            ),
            (
                "relative area",
                vec![
                    supbook.clone(),
                    xti.clone(),
                    filter_database(cell8, "\u{d}", true, 1, &relative_area),
                ],
                valid_filters.clone(),
            ),
            (
                "criterion before info",
                scoped.clone(),
                vec![valid_criterion.clone(), info.clone()],
            ),
            (
                "criterion outside width",
                scoped.clone(),
                vec![info.clone(), out_of_bounds.clone()],
            ),
            (
                "repeated criterion",
                scoped.clone(),
                vec![
                    info.clone(),
                    valid_criterion.clone(),
                    valid_criterion.clone(),
                ],
            ),
            (
                "duplicate info",
                scoped.clone(),
                vec![info.clone(), info.clone()],
            ),
            (
                "inconsistent width",
                scoped.clone(),
                vec![record(0x009d, &[2, 0]), valid_criterion.clone()],
            ),
        ] {
            let raw = workbook_with_globals(cell8, &globals, &filters);
            let book = extract_bytes(raw, &limits).unwrap();
            let sheet = &book.sheets[0];
            assert!(sheet.binary_worksheet_auto_filter.is_none(), "{label}");
            assert_eq!(
                sheet.binary_auto_filter_records.len(),
                filters.len(),
                "{label}"
            );
        }
        let raw = workbook_with_globals(cell8, &scoped, std::slice::from_ref(&info));
        let book = extract_bytes(raw, &limits).unwrap();
        let filter = book.sheets[0]
            .binary_worksheet_auto_filter
            .as_ref()
            .unwrap();
        assert_eq!(filter.range.to_string(), "B3:D15");
        assert!(filter.criteria.is_empty());
    }

    let raw = include_bytes!("../../../fixtures/hancell/orders-native.cell");
    let book = extract_bytes(raw.to_vec(), &limits).unwrap();
    assert!(
        book.sheets
            .iter()
            .all(|sheet| sheet.binary_worksheet_auto_filter.is_none())
    );
    assert_eq!(
        book.sheets[0].binary_auto_filter_records[0].context,
        BinaryFilterContext::NativeTable
    );
}

#[test]
fn custom_view_filters_stay_physical_without_becoming_worksheet_criteria() {
    let limits = Limits::default();
    let globals = [
        record(0x01ae, &[1, 0, 1, 4]),
        record(0x0017, &[1, 0, 0, 0, 0, 0, 0, 0]),
        filter_database(false, "\u{d}", true, 1, &filter_database_area(false, 3)),
    ];
    let mut view = [0; 64];
    view[..16].fill(7);
    view[16] = 1;
    view[20] = 100;
    let begin = record(0x01aa, &view);
    let end = record(0x01ab, &[1, 0]);
    let mut criterion = criteria([0; 10], [0; 10], 0, &[]);
    criterion[0] = 0;
    let filters = vec![record(0x009d, &[3, 0]), record(0x009e, &criterion)];
    let custom_view = [vec![begin.clone()], filters.clone(), vec![end.clone()]].concat();
    for (records, expected_info_index) in [
        (custom_view.clone(), None),
        ([filters.clone(), custom_view.clone()].concat(), Some(0)),
        (
            [custom_view.clone(), filters.clone(), custom_view].concat(),
            Some(2),
        ),
        ([filters.clone(), vec![begin.clone()]].concat(), None),
        ([vec![end.clone()], filters.clone()].concat(), None),
        (
            [vec![begin.clone(), begin, end.clone(), end], filters].concat(),
            None,
        ),
    ] {
        let book =
            extract_bytes(workbook_with_globals(false, &globals, &records), &limits).unwrap();
        let sheet = &book.sheets[0];
        let original_filter_bytes: Vec<_> = records
            .iter()
            .filter(|record| matches!(record[0], 0x9d | 0x9e))
            .map(hex::encode)
            .collect();
        assert!(
            sheet
                .binary_auto_filter_records
                .iter()
                .map(|record| &record.source.raw_hex)
                .eq(&original_filter_bytes)
        );
        let association = sheet.binary_worksheet_auto_filter.as_ref();
        assert_eq!(
            association.map(|filter| filter.info_record_index),
            expected_info_index
        );
        if let Some(association) = association {
            assert_eq!(association.range.to_string(), "B3:D15");
            assert_eq!(association.criteria.len(), 1);
            assert_eq!(
                association.criteria[0].record_index,
                association.info_record_index + 1
            );
            assert_eq!(association.criteria[0].worksheet_column, 2);
        }

        let outside = read(
            &book,
            &ReadRequest {
                cells_only: false,
                options: QueryOptions::default(),
                sheet: sheet.id.clone(),
                range: "Z100".parse().unwrap(),
            },
            &limits,
        )
        .unwrap();
        let expected_physical = (0..original_filter_bytes.len()).filter(|index| {
            expected_info_index.is_none_or(|info| *index != info && *index != info + 1)
        });
        assert!(
            outside
                .items
                .iter()
                .filter(|item| item.kind == "binary_auto_filter_record")
                .map(|item| item.data["record_index"].as_u64().unwrap() as usize)
                .eq(expected_physical)
        );
        assert!(
            outside
                .items
                .iter()
                .all(|item| item.kind != "binary_worksheet_auto_filter")
        );
    }
}

#[test]
fn native_and_biff8_filter_strings_keep_flags_offsets_and_original_hashes() {
    for (cell8, wide, flags, value) in [
        (false, false, 0, "éø"),
        (false, true, 1, "😀"),
        (true, true, 0, "😀"),
        (true, true, 0x80, "한글"),
    ] {
        let tail = [text(value, wide, flags), text("", wide, flags), vec![0xaa]].concat();
        let payload = criteria(string_operand(2), string_operand(0), 5, &tail);
        let raw = workbook(
            cell8,
            &[
                record(0x9b, &[]),
                record(0x9d, &[4, 0]),
                record(0x9e, &payload),
            ],
        );
        let model = extract_bytes(raw.clone(), &Limits::default()).unwrap();
        assert_eq!(
            model.source.sha256.to_string(),
            hex::encode(Sha256::digest(&raw))
        );
        let sheet = &model.sheets[0];
        assert_eq!(sheet.cells.len(), 1);
        assert_eq!(sheet.cells[0].stored.value, Some(CellValue::Number(1.0)));
        assert_eq!(sheet.observed_bounds.unwrap().to_string(), "A1");
        let records = &sheet.binary_auto_filter_records;
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].kind, BinaryFilterRecordKind::FilterMode);
        assert_eq!(records[1].column_count, Some(4));
        assert_eq!(records[2].column_index, Some(3));
        assert_eq!(records[2].flags, Some(5));
        assert_eq!(records[2].context, BinaryFilterContext::Worksheet);
        assert_eq!(
            records[2].operands[0].value,
            Some(CellValue::String(value.into()))
        );
        assert_eq!(
            records[2].operands[1].value,
            Some(CellValue::String("".into()))
        );
        assert_eq!(records[2].operands[0].text_flags, Some(flags));
        assert_eq!(records[2].trailing_bytes_hex, "aa");
        let mut stream = Vec::new();
        cfb::CompoundFile::open(Cursor::new(&raw))
            .unwrap()
            .open_stream("/Workbook")
            .unwrap()
            .read_to_end(&mut stream)
            .unwrap();
        for r in records {
            let original = hex::decode(&r.source.raw_hex).unwrap();
            let offset = r.source.offset as usize;
            assert_eq!(original, stream[offset..offset + original.len()]);
        }
        assert_eq!(
            model,
            serde_json::from_value(serde_json::to_value(&model).unwrap()).unwrap()
        );
    }
}

#[test]
fn filter_scalars_cover_rk_double_boolean_errors_and_uninterpreted_types() {
    let cases = [
        (
            operand(2, 4, &((12345u32 << 2) | 3).to_le_bytes()),
            Some(CellValue::Number(123.45)),
        ),
        (
            operand(4, 1, &(-3.5f64).to_le_bytes()),
            Some(CellValue::Number(-3.5)),
        ),
        (operand(8, 2, &[0, 0]), Some(CellValue::Boolean(false))),
        (operand(8, 2, &[1, 0]), Some(CellValue::Boolean(true))),
        (
            operand(8, 5, &[0x2a, 1]),
            Some(CellValue::Error("#N/A".into())),
        ),
        (operand(8, 5, &[1, 2]), None),
        (operand(8, 2, &[2, 0]), None),
        (operand(0, 0, &[0xff; 8]), None),
        (operand(12, 2, &[0; 8]), None),
        (operand(14, 5, &[0; 8]), None),
        (operand(0xff, 0xfe, &[0xaa; 8]), None),
    ];
    for cell8 in [false, true] {
        for (source, expected) in &cases {
            let model = parse(cell8, &[record(0x9e, &criteria(*source, [0; 10], 0, &[]))]);
            let item = &model.sheets[0].binary_auto_filter_records[0].operands[0];
            assert_eq!(&item.value, expected);
            assert_eq!(item.raw_hex, hex::encode(source));
            assert_eq!(item.comparison_code, source[1]);
        }
        let model = parse(
            cell8,
            &[record(
                0x9e,
                &criteria(operand(4, 2, &f64::NAN.to_le_bytes()), [0; 10], 0, &[]),
            )],
        );
        assert!(matches!(
            &model.sheets[0].binary_auto_filter_records[0].operands[0].value,
            Some(CellValue::Unsupported { .. })
        ));
        assert_eq!(
            model,
            serde_json::from_value(serde_json::to_value(&model).unwrap()).unwrap()
        );
    }
}

#[test]
fn top_n_preserves_undefined_operand_bytes_without_attempting_string_reads() {
    for cell8 in [false, true] {
        let payload = criteria(
            string_operand(255),
            string_operand(255),
            (10 << 7) | 0x70,
            &[0xde, 0xad],
        );
        let model = parse(cell8, &[record(0x9e, &payload)]);
        let r = &model.sheets[0].binary_auto_filter_records[0];
        assert!(r.operands.is_empty());
        assert_eq!(r.flags, Some((10 << 7) | 0x70));
        assert_eq!(
            serde_json::to_value(r).unwrap()["native_top_n"],
            serde_json::json!({"direction":"top", "unit":"percent", "quantity":10})
        );
        assert_eq!(r.trailing_bytes_hex, "dead");
        assert_eq!(r.source.raw_hex, hex::encode(record(0x9e, &payload)));
    }
}

#[test]
fn native_top_n_parameters_preserve_source_cells_and_saved_exports() {
    for (flags, expected) in [
        (
            0x10,
            serde_json::json!({"direction":"bottom", "unit":"items", "quantity":0}),
        ),
        (
            (100 << 7) | 0x70,
            serde_json::json!({"direction":"top", "unit":"percent", "quantity":100}),
        ),
        (
            u16::MAX,
            serde_json::json!({"direction":"top", "unit":"percent", "quantity":511}),
        ),
    ] {
        let payload = criteria(
            string_operand(255),
            string_operand(255),
            flags,
            &[0xde, 0xad],
        );
        let raw = workbook(true, &[record(0xb008, &payload)]);
        let model = extract_bytes(raw.clone(), &Limits::default()).unwrap();
        let r = &model.sheets[0].binary_auto_filter_records[0];
        assert_eq!(serde_json::to_value(r).unwrap()["native_top_n"], expected);
        assert_eq!(r.flags, Some(flags));
        assert!(r.operands.is_empty());
        assert_eq!(r.trailing_bytes_hex, "dead");
        assert_eq!(r.source.raw_hex, hex::encode(record(0xb008, &payload)));
        assert_eq!(
            model.source.sha256.to_string(),
            hex::encode(Sha256::digest(&raw))
        );
        assert_eq!(model.sheets[0].cells.len(), 1);
        assert_eq!(
            model.sheets[0].cells[0].stored.value,
            Some(CellValue::Number(1.0))
        );
        assert_eq!(model.sheets[0].observed_bounds.unwrap().to_string(), "A1");
        let mut without = model.clone();
        without.sheets[0].binary_auto_filter_records[0].native_top_n = None;
        assert_eq!(
            untack_core::export::markdown(&model, None, &Limits::default()).unwrap(),
            untack_core::export::markdown(&without, None, &Limits::default()).unwrap()
        );
        let request = untack_core::query::FindRequest {
            options: QueryOptions::default(),
            query: "1".into(),
            sheet: None,
            case_sensitive: true,
            include_formulas: true,
            context_radius: 0,
        };
        assert_eq!(
            serde_json::to_value(
                untack_core::query::find(&model, &request, &Limits::default()).unwrap()
            )
            .unwrap(),
            serde_json::to_value(
                untack_core::query::find(&without, &request, &Limits::default()).unwrap()
            )
            .unwrap(),
        );
        let mut old_json = serde_json::to_value(&model).unwrap();
        old_json["sheets"][0]["binary_auto_filter_records"][0]
            .as_object_mut()
            .unwrap()
            .remove("native_top_n");
        let old_model: Workbook = serde_json::from_value(old_json).unwrap();
        assert!(
            old_model.sheets[0].binary_auto_filter_records[0]
                .native_top_n
                .is_none()
        );
        assert_eq!(old_model, without);
    }
    for cell8 in [false, true] {
        let model = parse(
            cell8,
            &[record(0x9e, &criteria([0; 10], [0; 10], 0xffff, &[]))],
        );
        assert_eq!(
            serde_json::to_value(&model.sheets[0].binary_auto_filter_records[0]).unwrap()["native_top_n"],
            serde_json::json!({"direction":"top", "unit":"percent", "quantity":511})
        );
    }
    let model = parse(
        true,
        &[record(0xb008, &criteria([0; 10], [0; 10], 0x6f, &[]))],
    );
    assert!(
        model.sheets[0].binary_auto_filter_records[0]
            .native_top_n
            .is_none()
    );
}

#[test]
fn native_top_n_metadata_survives_inspect_pagination_and_read_without_a_cell_range() {
    let model = parse(
        true,
        &[record(
            0xb008,
            &criteria([0; 10], [0; 10], (17 << 7) | 0x50, &[]),
        )],
    );
    let expected = serde_json::json!({"direction":"bottom", "unit":"percent", "quantity":17});
    let mut request = InspectRequest {
        preview_cells: 0,
        options: QueryOptions {
            page_size: 1,
            ..QueryOptions::default()
        },
    };
    let mut count = 0;
    loop {
        let response = inspect(&model, &request, &Limits::default()).unwrap();
        for item in response
            .items
            .iter()
            .filter(|item| item.kind == "binary_auto_filter_record")
        {
            assert_eq!(item.data["native_top_n"], expected);
            assert!(item.source.range.is_none());
            count += 1;
        }
        if response.continuation.is_none() {
            break;
        }
        request.options.continuation = response.continuation;
    }
    assert_eq!(count, 1);
    let response = read(
        &model,
        &ReadRequest {
            cells_only: false,
            options: QueryOptions::default(),
            sheet: "sheet1".into(),
            range: "Z99".parse().unwrap(),
        },
        &Limits::default(),
    )
    .unwrap();
    let item = response
        .items
        .iter()
        .find(|item| item.kind == "binary_auto_filter_record")
        .unwrap();
    assert_eq!(item.data["native_top_n"], expected);
    assert!(item.source.range.is_none());
    assert!(response.items.iter().all(|item| item.kind != "cell"));
}

#[test]
fn native_table_filters_remain_unresolved_records_and_do_not_allocate_columns() {
    let value = [
        3u16.to_le_bytes().as_slice(),
        &[5],
        &2u16.to_le_bytes(),
        &text("가*", true, 0),
    ]
    .concat();
    let records = [
        record(0xb007, &u16::MAX.to_le_bytes()),
        record(
            0xb008,
            &criteria(string_operand(2), [0; 10], 0, &text("가*", true, 0)),
        ),
        record(0xb009, &value),
    ];
    let model = extract_bytes(
        workbook(true, &records),
        &Limits {
            max_cells: 1,
            ..Limits::default()
        },
    )
    .unwrap();
    let items = &model.sheets[0].binary_auto_filter_records;
    assert_eq!(items.len(), 3);
    assert!(
        items
            .iter()
            .all(|r| r.context == BinaryFilterContext::NativeTable)
    );
    assert_eq!(items[0].column_count, Some(u16::MAX));
    assert_eq!(
        items[1].operands[0].value,
        Some(CellValue::String("가*".into()))
    );
    assert_eq!(items[2].criterion_type, Some(5));
    assert_eq!(items[2].text.as_deref(), Some("가*"));
    assert_eq!(items[2].text_flags, Some(0));
    assert!(model.sheets[0].native_table_records.is_empty());
    let biff = parse(false, &records);
    assert!(biff.sheets[0].binary_auto_filter_records.is_empty());
}

#[test]
fn malformed_filter_headers_strings_and_utf16_fail_explicitly() {
    let payload = criteria(string_operand(2), [0; 10], 0, &text("가나", true, 0));
    for end in 0..payload.len() {
        assert!(
            extract_bytes(
                workbook(true, &[record(0x9e, &payload[..end])]),
                &Limits::default()
            )
            .is_err(),
            "{end}"
        );
    }
    for (id, bytes) in [
        (0x9b, vec![0]),
        (0x9d, vec![]),
        (0x9d, vec![1]),
        (0xb007, vec![0; 3]),
    ] {
        assert!(extract_bytes(workbook(true, &[record(id, &bytes)]), &Limits::default()).is_err());
    }
    let invalid = criteria(string_operand(1), [0; 10], 0, &[0, 0, 0xdc]);
    assert!(
        extract_bytes(
            workbook(true, &[record(0x9e, &invalid)]),
            &Limits::default()
        )
        .is_err()
    );
    let value = [0, 0, 2, 1, 0, 0, 65, 0];
    for end in 0..value.len() {
        assert!(
            extract_bytes(
                workbook(true, &[record(0xb009, &value[..end])]),
                &Limits::default()
            )
            .is_err()
        );
    }
}

#[test]
fn filter_evidence_and_scalar_values_obey_resource_limits() {
    let payload = criteria([0; 10], [0; 10], 0, &vec![0; 600]);
    let raw = workbook(true, &[record(0x9e, &payload), record(0x9e, &payload)]);
    for limits in [
        Limits {
            max_metadata_items: 2,
            ..Limits::default()
        },
        Limits {
            max_string_bytes: 1000,
            ..Limits::default()
        },
        Limits {
            max_decoded_text_bytes: 2000,
            ..Limits::default()
        },
        Limits {
            max_processing_millis: 0,
            ..Limits::default()
        },
    ] {
        assert!(matches!(
            extract_bytes(raw.clone(), &limits),
            Err(PackageError::Limit(_))
        ));
    }
}

#[test]
fn filter_metadata_paginates_without_inventing_range_or_cell_matches() {
    let model = parse(
        true,
        &[
            record(0x9d, &[4, 0]),
            record(
                0x9e,
                &criteria(string_operand(3), [0; 10], 0, &text("a*b", true, 0)),
            ),
        ],
    );
    let mut request = InspectRequest {
        preview_cells: 0,
        options: QueryOptions {
            page_size: 1,
            text_limit: 2,
            ..QueryOptions::default()
        },
    };
    let mut found = Vec::new();
    loop {
        let response = inspect(&model, &request, &Limits::default()).unwrap();
        found.extend(
            response
                .items
                .into_iter()
                .filter(|i| i.kind == "binary_auto_filter_record"),
        );
        if response.continuation.is_none() {
            break;
        }
        request.options.continuation = response.continuation;
    }
    assert_eq!(found.len(), 2);
    assert!(
        found
            .iter()
            .all(|i| i.source.sheet_id.as_deref() == Some("sheet1") && i.source.range.is_none())
    );
    assert!(found.iter().any(|i| !i.text_windows.is_empty()));
    let response = read(
        &model,
        &ReadRequest {
            cells_only: false,
            options: QueryOptions::default(),
            sheet: "sheet1".into(),
            range: "Z99".parse().unwrap(),
        },
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(
        response
            .items
            .iter()
            .filter(|i| i.kind == "binary_auto_filter_record")
            .count(),
        2
    );
    assert!(response.items.iter().all(|i| i.kind != "cell"));
}

#[test]
fn extended_native_filter_records_preserve_headers_and_skip_nested_substreams() {
    let value = "가".repeat(20_000);
    let mut payload = vec![2, 0, 5];
    payload.extend(20_000u16.to_le_bytes());
    payload.push(0);
    payload.extend(value.encode_utf16().flat_map(u16::to_le_bytes));
    let size = payload.len();
    let mut extended = 0xb009u16.to_le_bytes().to_vec();
    extended.extend(((size as u16 & 0x7fff) | 0x8000).to_le_bytes());
    extended.extend(((size >> 15) as u16).to_le_bytes());
    extended.extend(payload);
    let mut nested_bof = vec![0; 16];
    nested_bof[..2].copy_from_slice(&0x1001u16.to_le_bytes());
    nested_bof[2] = 0x20;
    let mut records = vec![
        record(0x0809, &nested_bof),
        record(0x0809, &nested_bof),
        record(0x009e, &[]),
        record(0x000a, &[]),
        record(0x009e, &[]),
        record(0x000a, &[]),
    ];
    let nested_bytes = records
        .iter()
        .map(|record| record.len() as u64)
        .sum::<u64>();
    records.push(extended.clone());
    let book = parse(true, &records);
    let sheet = &book.sheets[0];
    let filters = &sheet.binary_auto_filter_records;
    assert_eq!(filters.len(), 1);
    assert_eq!(filters[0].text.as_deref(), Some(value.as_str()));
    assert_eq!(filters[0].source.raw_hex, hex::encode(extended));
    assert_eq!(sheet.cells.len(), 1);
    let diagnostics: Vec<_> = sheet
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.code == "legacy_nested_substream_source")
        .collect();
    let after_nested = filters[0].source.offset;
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].message.contains(&format!(
        "Workbook bytes {}..{after_nested}",
        after_nested - nested_bytes
    )));
}
