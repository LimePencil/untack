use super::*;

mod repeated_rows;
fn record(id: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = id.to_le_bytes().to_vec();
    out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    out.extend_from_slice(payload);
    out
}
fn string(text: &str, short: bool) -> Vec<u8> {
    let chars = text.encode_utf16().collect::<Vec<_>>();
    let mut out = if short {
        vec![chars.len() as u8]
    } else {
        (chars.len() as u16).to_le_bytes().to_vec()
    };
    out.push(0);
    for c in chars {
        out.extend_from_slice(&c.to_le_bytes());
    }
    out
}
fn cell8_stream(global: Vec<Vec<u8>>, sheet: Vec<Vec<u8>>) -> Vec<u8> {
    let mut bof = vec![0; 16];
    bof[0..2].copy_from_slice(&0x1001u16.to_le_bytes());
    bof[2..4].copy_from_slice(&5u16.to_le_bytes());
    let mut out = record(0x0809, &bof);
    for r in global {
        out.extend(r);
    }
    let bound_at = out.len() + 4;
    let mut bound = vec![0; 6];
    bound.extend(string("검증", true));
    out.extend(record(0x85, &bound));
    out.extend(record(0xa, &[]));
    let offset = out.len() as u32;
    out[bound_at..bound_at + 4].copy_from_slice(&offset.to_le_bytes());
    bof[2..4].copy_from_slice(&16u16.to_le_bytes());
    out.extend(record(0x0809, &bof));
    for r in sheet {
        out.extend(r);
    }
    out.extend(record(0xa, &[]));
    out
}
fn parse(stream: &[u8]) -> Workbook {
    parse_stream(
        stream,
        "Workbook",
        SourceFile {
            sha256: FileHash::parse(&"ab".repeat(32)).unwrap(),
            size_bytes: stream.len() as u64,
            file_name: None,
        },
        &Limits::default(),
        Instant::now(),
    )
    .unwrap()
}
fn biff8_stream(global: Vec<Vec<u8>>, sheet: Vec<Vec<u8>>, kind: u8) -> Vec<u8> {
    let mut bof = vec![0; 16];
    bof[..4].copy_from_slice(&[0, 6, 5, 0]);
    let mut out = record(0x0809, &bof);
    out.extend(global.into_iter().flatten());
    let bound_at = out.len() + 4;
    out.extend(record(0x85, &[0, 0, 0, 0, 0, kind, 1, 0, b'S']));
    out.extend(record(0x0a, &[]));
    let offset = out.len() as u32;
    out[bound_at..bound_at + 4].copy_from_slice(&offset.to_le_bytes());
    bof[2] = if kind == 2 { 0x20 } else { 0x10 };
    out.extend(record(0x0809, &bof));
    out.extend(sheet.into_iter().flatten());
    out.extend(record(0x0a, &[]));
    out
}
fn parse_error(stream: &[u8]) -> String {
    parse_stream(
        stream,
        "Workbook",
        SourceFile {
            sha256: FileHash::parse(&"ab".repeat(32)).unwrap(),
            size_bytes: stream.len() as u64,
            file_name: None,
        },
        &Limits::default(),
        Instant::now(),
    )
    .unwrap_err()
    .to_string()
}
fn numeric(row: u16, xf: u16, value: f64) -> Vec<u8> {
    let mut payload = row.to_le_bytes().to_vec();
    payload.extend(0u16.to_le_bytes());
    payload.extend(xf.to_le_bytes());
    payload.extend(value.to_le_bytes());
    record(0x0203, &payload)
}

#[test]
fn biff8_formula_headers_without_formulas_still_fail_association() {
    for (id, message) in [
        (
            0x0221,
            "formula group is not immediately preceded by FORMULA",
        ),
        (
            0x04bc,
            "formula group is not immediately preceded by FORMULA",
        ),
        (0x0236, "TABLE is not immediately preceded by FORMULA"),
    ] {
        let stream = biff8_stream(Vec::new(), vec![record(id, &[])], 0);
        assert!(parse_error(&stream).contains(message), "record {id:#06x}");
    }
}

#[test]
fn cell8_column_alias_matches_colinfo_without_reinterpreting_other_dialects() {
    let payload = [1u16, 16383, 2304, 16, 1, 70]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    let regular = parse(&cell8_stream(vec![], vec![record(0x7d, &payload)]));
    let alias = parse(&cell8_stream(vec![], vec![record(0xb00e, &payload)]));
    assert_eq!(alias, regular);
    let column = &alias.sheets[0].columns[0];
    assert_eq!((column.first, column.last), (2, 16384));
    assert_eq!(column.style_index, Some(16));
    assert!(column.hidden);
    assert!(alias.sheets[0].cells.is_empty());

    let biff = parse(&biff8_stream(vec![], vec![record(0xb00e, &payload)], 0));
    assert!(biff.sheets[0].columns.is_empty());
    assert!(biff.coverage.iter().any(|c| {
        c.feature == "legacy_extension_records" && c.detail.as_deref() == Some("0xb00e: 1")
    }));
}

#[test]
fn cell8_column_alias_enforces_lengths_ranges_and_metadata_limits() {
    for payload in [
        vec![0; 9],
        [2u16, 1, 256, 0, 0]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect(),
        [0u16, 16384, 256, 0, 0]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect(),
    ] {
        let error = parse_error(&cell8_stream(vec![], vec![record(0xb00e, &payload)]));
        assert!(
            error.contains("COLINFO") || error.contains("column metadata"),
            "{error}"
        );
    }
    let payload = [0u16, 0, 0, u16::MAX, 0]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<_>>();
    let stream = cell8_stream(vec![], vec![record(0xb00e, &payload); 2]);
    let error = parse_stream(
        &stream,
        "Workbook",
        SourceFile {
            sha256: FileHash::parse(&"ab".repeat(32)).unwrap(),
            size_bytes: stream.len() as u64,
            file_name: None,
        },
        &Limits {
            max_cells: 1,
            ..Limits::default()
        },
        Instant::now(),
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("column metadata records"), "{error}");
}

#[test]
fn biff8_shared_and_rstring_cells_attach_saved_rich_runs_and_charge_copies() {
    let mut shared = 2u32.to_le_bytes().to_vec();
    shared.extend(1u32.to_le_bytes());
    shared.extend([4, 0, 9, 3, 0]); // cch, wide rich flags, cRun
    shared.extend("A😀B".encode_utf16().flat_map(u16::to_le_bytes));
    shared.extend([0, 0, 7, 0, 1, 0, 8, 0, 3, 0, 9, 0]);
    let mut second = vec![0; 10];
    second[2] = 1;
    let mut local = vec![0; 6];
    local[0] = 1;
    local.extend([2, 0, 0, b'A', 0xe9, 1, 0, 0, 0, 12, 0]);
    let stream = biff8_stream(
        vec![record(0xfc, &shared)],
        vec![
            record(0xfd, &[0; 10]),
            record(0xfd, &second),
            record(0xd6, &local),
        ],
        0,
    );
    let book = parse(&stream);
    let cells = &book.sheets[0].cells;
    let rich = cells[0].stored.rich_text.as_ref().unwrap();
    assert_eq!(
        cells[0].stored.value,
        Some(CellValue::String("A😀B".into()))
    );
    assert_eq!(rich, cells[1].stored.rich_text.as_ref().unwrap());
    assert!(!rich.runs[1].attributes.contains_key("ifnt"));
    assert_eq!(
        (rich.runs[1].start_character, rich.runs[1].end_character),
        (1, 2)
    );
    let local = cells[2].stored.rich_text.as_ref().unwrap();
    assert_eq!(local.runs[0].text, "Aé");
    assert!(!local.runs[0].attributes.contains_key("ifnt"));
    for limits in [
        Limits {
            max_metadata_items: 15,
            ..Limits::default()
        },
        Limits {
            max_shared_string_bytes: 32,
            ..Limits::default()
        },
    ] {
        assert!(
            parse_stream(
                &stream,
                "Workbook",
                book.source.clone(),
                &limits,
                Instant::now(),
            )
            .is_err()
        );
    }
}

#[test]
fn identical_binary_formats_are_retained_once_with_physical_evidence() {
    let first = record(0x41e, &[0xa4, 0, 1, 0, 0, b'0']);
    let other = record(0x41e, &[0xa5, 0, 1, 0, 0, b'#']);
    let stream = biff8_stream(
        vec![first.clone(), other, first.clone(), first.clone()],
        vec![],
        0,
    );
    let book = parse(&stream);
    assert_eq!(book.styles.number_formats.len(), 2);
    assert_eq!(book.styles.number_formats[0].format_code, "0");
    let offsets = stream
        .windows(first.len())
        .enumerate()
        .filter_map(|(at, bytes)| (bytes == first).then_some(at))
        .collect::<Vec<_>>();
    assert_eq!(offsets.len(), 3);
    let diagnostics = book
        .diagnostics
        .iter()
        .filter(|d| d.code == "legacy_identical_number_format")
        .collect::<Vec<_>>();
    assert_eq!(diagnostics.len(), 2);
    for (diagnostic, offset) in diagnostics.iter().zip(&offsets[1..]) {
        assert_eq!(diagnostic.part.as_deref(), Some("Workbook"));
        assert!(
            diagnostic
                .message
                .contains(&format!("byte {offset} repeats"))
        );
        assert!(
            diagnostic
                .message
                .contains(&format!("byte {};", offsets[0]))
        );
        assert!(diagnostic.message.ends_with(&hex::encode(&first[4..])));
    }
    let repeated = biff8_stream(vec![first; 64], vec![], 0);
    assert!(
        parse_stream(
            &repeated,
            "Workbook",
            book.source,
            &Limits {
                max_metadata_items: 8,
                ..Limits::default()
            },
            Instant::now(),
        )
        .is_err()
    );
}

#[test]
fn conflicting_or_differently_encoded_duplicate_formats_remain_errors() {
    for second in [
        vec![0xa4, 0, 1, 0, 0, b'#'],
        vec![0xa4, 0, 1, 0, 1, b'0', 0],
    ] {
        let stream = biff8_stream(
            vec![
                record(0x41e, &[0xa4, 0, 1, 0, 0, b'0']),
                record(0x41e, &second),
            ],
            vec![],
            0,
        );
        let source = parse(&biff8_stream(vec![], vec![], 0)).source;
        let error = parse_stream(
            &stream,
            "Workbook",
            source,
            &Limits::default(),
            Instant::now(),
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("duplicate number format identifier")
        );
    }
}

#[test]
fn biff_compatibility_keeps_original_label_format_and_wide_boolerr_bytes() {
    // Exact compatibility layouts present in original Apache POI fixtures
    // 51670, 57456, 61045_govdocs1_626534, and countblankExamples.
    let sst = record(0xfc, &[0, 0, 0, 0, 0xe1, 6, 0, 0]);
    let format = record(0x41e, &[0xa4, 0, 2, 0, 0, b'0']);
    let label = record(0x204, &[0, 0, 0, 0, 0, 0, 1, 0, 0, b'A', 0, 0]);
    let boolerr = record(0x205, &[1, 0, 0, 0, 0, 0, 1, 0, 0]);
    let stream = biff8_stream(
        vec![sst, format.clone()],
        vec![label.clone(), boolerr.clone()],
        0,
    );
    let workbook = parse(&stream);
    assert_eq!(workbook.styles.number_formats[0].format_code, "0");
    assert!(
        workbook
            .diagnostics
            .iter()
            .any(|d| d.code == "legacy_empty_sst_count_mismatch")
    );
    let diagnostic = workbook
        .diagnostics
        .iter()
        .find(|d| d.code == "legacy_number_format_count_mismatch")
        .unwrap();
    assert!(diagnostic.message.contains(&hex::encode(&format[4..])));
    let cells = &workbook.sheets[0].cells;
    assert_eq!(cells[0].stored.value, Some(CellValue::String("A".into())));
    assert_eq!(
        cells[0].binary_source.as_ref().unwrap().raw_hex,
        hex::encode(label)
    );
    assert_eq!(cells[1].stored.value, Some(CellValue::Boolean(true)));
    assert_eq!(
        cells[1].binary_source.as_ref().unwrap().raw_hex,
        hex::encode(boolerr)
    );
    assert!(
        workbook.sheets[0]
            .diagnostics
            .iter()
            .any(|d| d.code == "legacy_label_trailing_bytes")
    );
    assert!(
        workbook.sheets[0]
            .diagnostics
            .iter()
            .any(|d| d.code == "legacy_boolerr_wide_value")
    );
}

#[test]
fn empty_sst_never_invents_missing_referenced_text_or_suppresses_duplicate_tables() {
    let sst = record(0xfc, &[0, 0, 0, 0, 0xe1, 6, 0, 0]);
    let shared = record(0xfd, &[0; 10]);
    let stream = biff8_stream(vec![sst.clone()], vec![shared], 0);
    assert!(parse_error(&stream).contains("index lies outside SST"));
    let stream = biff8_stream(vec![sst.clone(), sst], Vec::new(), 0);
    assert!(parse_error(&stream).contains("duplicate SST"));
    let stream = biff8_stream(vec![record(0xfc, &[1, 0, 0, 0, 1, 0, 0, 0])], Vec::new(), 0);
    assert!(parse_error(&stream).contains("string record chain ended"));
}

#[test]
fn biff_dimensions_accepts_only_the_documented_two_byte_extension() {
    // Original POI 61045_govdocs1_626534.xls Workbook byte1544.
    let payload = hex::decode("000000002400000000000f0000000000").unwrap();
    let workbook = parse(&biff8_stream(Vec::new(), vec![record(0x200, &payload)], 0));
    assert_eq!(
        workbook.sheets[0].declared_bounds.unwrap().to_string(),
        "A1:O36"
    );
    assert!(
        workbook.sheets[0]
            .diagnostics
            .iter()
            .any(|d| d.code == "legacy_dimensions_extra_bytes")
    );
    for length in [13, 15] {
        let stream = biff8_stream(Vec::new(), vec![record(0x200, &payload[..length])], 0);
        assert!(parse_error(&stream).contains("DIMENSIONS has"));
    }
    let mut oversized = payload;
    oversized.push(0);
    assert!(
        parse_error(&biff8_stream(
            Vec::new(),
            vec![record(0x200, &oversized)],
            0
        ))
        .contains("DIMENSIONS has")
    );
}

#[test]
fn chart_cache_coordinates_are_skipped_without_creating_worksheet_cells() {
    let stream = biff8_stream(Vec::new(), vec![numeric(0, 0, 1.), numeric(0, 0, 2.)], 2);
    let workbook = parse(&stream);
    let sheet = &workbook.sheets[0];
    assert!(sheet.cells.is_empty());
    assert!(sheet.observed_bounds.is_none());
    let diagnostic = sheet
        .diagnostics
        .iter()
        .find(|d| d.code == "legacy_chart_substream_source")
        .unwrap();
    assert!(diagnostic.message.contains("outside extraction scope"));
    let worksheet = biff8_stream(Vec::new(), vec![numeric(0, 0, 1.), numeric(0, 0, 2.)], 0);
    assert!(parse_error(&worksheet).contains("duplicate cell A1"));
}

#[test]
fn disordered_biff_cells_preserve_values_evidence_and_sorted_addresses() {
    let later = numeric(4, 0, 5.);
    let first = numeric(0, 0, 1.);
    let last = numeric(7, 0, 8.);
    let workbook = parse(&biff8_stream(
        Vec::new(),
        vec![later.clone(), first.clone(), last.clone()],
        0,
    ));
    let cells = &workbook.sheets[0].cells;
    assert_eq!(cells.len(), 3);
    for (cell, (address, value, record)) in
        cells
            .iter()
            .zip([("A1", 1., first), ("A5", 5., later), ("A8", 8., last)])
    {
        assert_eq!(cell.address.to_string(), address);
        assert_eq!(cell.stored.value, Some(CellValue::Number(value)));
        assert_eq!(
            cell.binary_source.as_ref().unwrap().raw_hex,
            hex::encode(record)
        );
    }
}

#[test]
fn snapshots_release_unique_scalar_cells_after_validating_records() {
    let mut packed = vec![4, 0, 0, 0, 0, 0];
    packed.extend(22u32.to_le_bytes());
    packed.extend([0, 0]);
    let mut blank = [0; 6];
    blank[0] = 4;
    let label = record(0x0204, &[9, 0, 0, 0, 0, 0, 1, 0, 0, b'x']);
    let stream = biff8_stream(
        Vec::new(),
        vec![
            numeric(8, 0, 9.),
            numeric(0, 0, 1.),
            record(0x00bd, &packed),
            record(0x0201, &blank),
            numeric(7, 0, 8.),
            label,
        ],
        0,
    );
    let source = SourceFile {
        sha256: FileHash::parse(&"ab".repeat(32)).unwrap(),
        size_bytes: stream.len() as u64,
        file_name: None,
    };
    let mut omitted = BTreeMap::new();
    let compact = parse_stream_with_pivots(
        &stream,
        "Workbook",
        source.clone(),
        &Limits::default(),
        Instant::now(),
        None,
        ExtractOptions {
            cell_retention: Some(CellRetention::Range("A1".parse().unwrap())),
            omitted_cells: Some(&mut omitted),
            ..Default::default()
        },
    )
    .unwrap();
    let mut expected = parse(&stream);
    expected.sheets[0]
        .cells
        .retain(|cell| cell.address.row() <= 5);
    assert_eq!(compact, expected);
    assert_eq!(omitted, BTreeMap::from([(0, 3)]));

    omitted.clear();
    let inventory = parse_stream_with_pivots(
        &stream,
        "Workbook",
        source.clone(),
        &Limits::default(),
        Instant::now(),
        None,
        ExtractOptions {
            cell_retention: Some(CellRetention::Inventory),
            omitted_cells: Some(&mut omitted),
            ..Default::default()
        },
    )
    .unwrap();
    expected.sheets[0]
        .cells
        .retain(|cell| cell.address.row() == 5);
    assert_eq!(inventory, expected);
    assert_eq!(omitted, BTreeMap::from([(0, 4)]));

    let limits = Limits {
        max_cells: 4,
        ..Limits::default()
    };
    let consume = |options| {
        parse_stream_with_pivots(
            &stream,
            "Workbook",
            source.clone(),
            &limits,
            Instant::now(),
            None,
            options,
        )
        .unwrap_err()
        .to_string()
    };
    assert_eq!(
        consume(ExtractOptions {
            cell_retention: Some(CellRetention::Range("A1".parse().unwrap())),
            ..Default::default()
        }),
        consume(ExtractOptions::default())
    );
}

#[test]
fn same_xf_blank_reconciliation_preserves_both_sources_in_either_order() {
    let blank = record(0x201, &[0; 6]);
    let number = numeric(0, 0, 4.);
    for records in [
        vec![blank.clone(), number.clone()],
        vec![number.clone(), blank.clone()],
    ] {
        let workbook = parse(&biff8_stream(Vec::new(), records, 0));
        let cell = &workbook.sheets[0].cells[0];
        assert_eq!(cell.stored.value, Some(CellValue::Number(4.)));
        assert_eq!(
            cell.binary_source.as_ref().unwrap().raw_hex,
            hex::encode(&number)
        );
        assert_eq!(cell.derived[0].value["raw_hex"], hex::encode(&blank));
    }
    let multi = record(0xbe, &[0; 8]);
    let workbook = parse(&biff8_stream(Vec::new(), vec![multi, number.clone()], 0));
    let source = &workbook.sheets[0].cells[0].derived[0].value;
    assert_eq!(source["record_id"], 0xbe);
    assert_eq!(source["raw_hex"], "0000");
    assert!(source["raw_offset"].is_number());
    for records in [
        vec![blank.clone(), numeric(0, 1, 4.)],
        vec![numeric(0, 1, 4.), blank],
    ] {
        let workbook = parse(&biff8_stream(Vec::new(), records, 0));
        let cell = &workbook.sheets[0].cells[0];
        assert_eq!(cell.stored.value, Some(CellValue::Number(4.)));
        assert!(cell.style.is_none());
        assert!(
            workbook.sheets[0]
                .diagnostics
                .iter()
                .any(|d| d.code == "legacy_blank_style_ambiguity")
        );
        assert!(
            !cell.derived[0].value["raw_hex"]
                .as_str()
                .unwrap()
                .is_empty()
        );
    }
    let conflict = biff8_stream(Vec::new(), vec![number.clone(), number], 0);
    assert!(parse_error(&conflict).contains("duplicate cell A1"));
}

#[test]
fn complete_biff_tail_is_opaque_evidence_and_a_missing_sheet_is_an_error() {
    let mut stream = biff8_stream(Vec::new(), vec![numeric(0, 0, 3.)], 0);
    stream.extend([0xfe, 0xff, 0x34]);
    let workbook = parse(&stream);
    assert_eq!(
        workbook.sheets[0].cells[0].stored.value,
        Some(CellValue::Number(3.))
    );
    assert!(
        workbook
            .diagnostics
            .iter()
            .find(|d| d.code == "legacy_workbook_trailing_bytes")
            .unwrap()
            .message
            .contains("feff34")
    );
    let mut stream = biff8_stream(Vec::new(), Vec::new(), 0);
    stream.truncate(stream.len() - 4);
    assert!(parse_error(&stream).contains("missing sheet EOF"));
}

#[test]
fn complete_biff_zero_padding_is_informational() {
    let mut stream = biff8_stream(Vec::new(), vec![numeric(0, 0, 3.)], 0);
    stream.extend([0; 17]);
    let workbook = parse(&stream);
    let tail = workbook
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "legacy_workbook_trailing_bytes")
        .unwrap();
    assert_eq!(tail.severity, Severity::Info);
    assert!(tail.message.contains("17 zero padding bytes"));
}

#[test]
fn biff_value_outside_column_iv_does_not_hide_valid_cells() {
    let mut invalid_column = numeric(1, 0, 2.);
    invalid_column[6..8].copy_from_slice(&256u16.to_le_bytes());
    let stream = biff8_stream(Vec::new(), vec![invalid_column, numeric(0, 0, 3.)], 0);
    assert!(parse_error(&stream).contains("BIFF8 cell coordinate is out of range"));
    let workbook = extract_bytes_with_options(
        stream.as_slice().into(),
        None,
        &Limits::default(),
        ExtractOptions {
            recover_value_columns: true,
            ..Default::default()
        },
    )
    .unwrap();
    let sheet = &workbook.sheets[0];
    assert_eq!(sheet.cells.len(), 1);
    assert_eq!(sheet.cells[0].stored.value, Some(CellValue::Number(3.)));
    assert!(
        sheet
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "legacy_out_of_bounds_cell")
    );
}

#[test]
fn cfb_compatibility_messages_share_the_parsers_text_budget() {
    // Authored single normal-stream CFB; its DIFAT names the FAT correctly,
    // while the FAT's redundant self-marker is END instead of FATSECT.
    let stream = biff8_stream(Vec::new(), Vec::new(), 0);
    let mut bytes = vec![0; 5632];
    bytes[..8].copy_from_slice(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
    for (at, value) in [(24, 0x3eu16), (26, 3), (28, 0xfffe), (30, 9), (32, 6)] {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    let put32 = |bytes: &mut [u8], at: usize, value: u32| {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes())
    };
    for (at, value) in [
        (44, 1),
        (48, 1),
        (56, 4096),
        (60, 0xffff_fffe),
        (68, 0xffff_fffe),
    ] {
        put32(&mut bytes, at, value);
    }
    for at in (76..512).step_by(4) {
        put32(&mut bytes, at, 0xffff_ffff);
    }
    put32(&mut bytes, 76, 0);
    for at in (512..1024).step_by(4) {
        put32(&mut bytes, at, 0xffff_ffff);
    }
    put32(&mut bytes, 512, 0xffff_fffe);
    put32(&mut bytes, 516, 0xffff_fffe);
    for sector in 2..10 {
        put32(
            &mut bytes,
            512 + sector * 4,
            if sector == 9 {
                0xffff_fffe
            } else {
                sector as u32 + 1
            },
        );
    }
    for (at, name, kind, start, size) in [
        (1024, "Root Entry", 5, 0xffff_fffe, 0u64),
        (1152, "Workbook", 2, 2, 4096),
    ] {
        let units: Vec<_> = name.encode_utf16().chain([0]).collect();
        for (index, unit) in units.iter().enumerate() {
            bytes[at + index * 2..at + index * 2 + 2].copy_from_slice(&unit.to_le_bytes());
        }
        bytes[at + 64..at + 66].copy_from_slice(&((units.len() * 2) as u16).to_le_bytes());
        bytes[at + 66] = kind;
        bytes[at + 67] = 1;
        for offset in [68, 72, 76] {
            put32(&mut bytes, at + offset, 0xffff_ffff);
        }
        put32(&mut bytes, at + 116, start);
        bytes[at + 120..at + 128].copy_from_slice(&size.to_le_bytes());
    }
    put32(&mut bytes, 1100, 1);
    bytes[1536..1536 + stream.len()].copy_from_slice(&stream);
    let workbook = extract_bytes(&bytes, None, &Limits::default()).unwrap();
    let diagnostic = workbook
        .diagnostics
        .iter()
        .find(|d| d.code == "legacy_cfb_compatibility")
        .unwrap();
    assert!(diagnostic.message.contains("FAT self-markers"));
    let limits = Limits {
        max_string_bytes: diagnostic.message.len() as u64 - 1,
        ..Limits::default()
    };
    assert!(matches!(
        extract_bytes(&bytes, None, &limits),
        Err(PackageError::Limit(_))
    ));
    let limits = Limits {
        max_decoded_text_bytes: diagnostic.message.len() as u64,
        ..Limits::default()
    };
    assert!(matches!(
        extract_bytes(&bytes, None, &limits),
        Err(PackageError::Limit(_))
    ));
}
#[test]
fn extended_cell8_sst_and_formula_string_preserve_complete_text_and_bytes() {
    fn extended(id: u16, payload: &[u8]) -> Vec<u8> {
        let size = payload.len() as u32;
        let mut out = id.to_le_bytes().to_vec();
        out.extend(((size as u16 & 0x7fff) | 0x8000).to_le_bytes());
        out.extend(((size >> 15) as u16).to_le_bytes());
        out.extend(payload);
        out
    }
    for count in [16_384usize, 32_768, 65_535] {
        let expected = "가".repeat(count);
        let mut sst = 1u32.to_le_bytes().to_vec();
        sst.extend(1u32.to_le_bytes());
        sst.extend(string(&expected, false));
        let shared_cell = vec![0; 12];
        let mut formula = vec![0; 24];
        formula[..4].copy_from_slice(&1u32.to_le_bytes());
        formula[14..16].copy_from_slice(&[0xff, 0xff]);
        formula[22..24].copy_from_slice(&3u16.to_le_bytes());
        formula.extend([0x1e, 1, 0]);
        let raw_string = string(&expected, false);
        let stream = cell8_stream(
            vec![extended(0xfc, &sst)],
            vec![
                record(0xfd, &shared_cell),
                record(0x0006, &formula),
                extended(0x0207, &raw_string),
            ],
        );
        let result = parse(&stream);
        let cells = &result.sheets[0].cells;
        assert_eq!(cells.len(), 2);
        assert_eq!(
            cells[0].stored.value,
            Some(CellValue::String(expected.clone()))
        );
        let formula = cells[1].formula.as_ref().unwrap();
        assert_eq!(formula.cache.value, Some(CellValue::String(expected)));
        assert_eq!(
            formula.attributes["binary_string_record_hex"],
            hex::encode(raw_string)
        );
        assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
    }
}
#[test]
fn cell8_rich_string_tails_and_u32_merged_rows_preserve_sparse_evidence() {
    let mut shared = 1u32.to_le_bytes().to_vec();
    shared.extend(1u32.to_le_bytes());
    let mut text = string("한😀", false);
    text[2] = 5;
    shared.extend(text);
    shared.extend(1u16.to_le_bytes());
    shared.extend([0u8; 4]);
    shared.extend(3u32.to_le_bytes());
    shared.extend([1, 2, 3]);
    let mut cell = 70000u32.to_le_bytes().to_vec();
    cell.extend(500u16.to_le_bytes());
    cell.extend(0u16.to_le_bytes());
    cell.extend(0u32.to_le_bytes());
    let mut merge = 1u16.to_le_bytes().to_vec();
    merge.extend(70000u32.to_le_bytes());
    merge.extend(70001u32.to_le_bytes());
    merge.extend(500u16.to_le_bytes());
    merge.extend(502u16.to_le_bytes());
    let stream = cell8_stream(
        vec![record(0xfc, &shared)],
        vec![record(0xfd, &cell), record(0xe5, &merge)],
    );
    let workbook = parse(&stream);
    let sheet = &workbook.sheets[0];
    assert_eq!(sheet.cells.len(), 1);
    assert_eq!(sheet.cells[0].address.row(), 70001);
    assert_eq!(sheet.cells[0].address.column(), 501);
    assert_eq!(
        sheet.cells[0].stored.value,
        Some(CellValue::String("한😀".into()))
    );
    assert_eq!(sheet.merges[0].range.start(), sheet.cells[0].address);
    assert_eq!(sheet.merges[0].range.end().row(), 70002);
    assert_eq!(sheet.merges[0].range.end().column(), 503);
    let source = sheet.cells[0].binary_source.as_ref().unwrap();
    assert_eq!(
        source.raw_hex,
        hex::encode(&stream[source.offset as usize..source.offset as usize + 16])
    );
}
#[test]
fn multi_cell_evidence_contains_only_the_local_entry_and_retains_record_origin() {
    let mut multi = 0u32.to_le_bytes().to_vec();
    multi.extend(0u16.to_le_bytes());
    for n in 0..100u32 {
        multi.extend(0u16.to_le_bytes());
        multi.extend(((n << 2) | 2).to_le_bytes());
    }
    multi.extend(99u16.to_le_bytes());
    let stream = cell8_stream(Vec::new(), vec![record(0xbd, &multi)]);
    let workbook = parse(&stream);
    let cells = &workbook.sheets[0].cells;
    assert_eq!(cells.len(), 100);
    for (n, cell) in cells.iter().enumerate() {
        assert_eq!(cell.stored.value, Some(CellValue::Number(n as f64)));
        let evidence = cell.binary_source.as_ref().unwrap();
        assert_eq!(evidence.raw_hex.len(), 12);
        let offset = evidence.raw_offset.unwrap() as usize;
        assert_eq!(evidence.raw_hex, hex::encode(&stream[offset..offset + 6]));
        assert_eq!(
            evidence.offset,
            cells[0].binary_source.as_ref().unwrap().offset
        );
    }
}

#[test]
fn biff8_external_name_indices_keep_opaque_placeholders_and_source_evidence() {
    let tokens = hex::decode("390000020000001e03001e04004203ff00").unwrap();
    let mut formula = vec![0u8; 22];
    formula[6..14].copy_from_slice(&7f64.to_le_bytes());
    formula[20..22].copy_from_slice(&(tokens.len() as u16).to_le_bytes());
    formula.extend(&tokens);
    let stream = biff8_stream(
        vec![
            record(0x1ae, &[1, 0, 1, 0x3a]),
            record(0x23, &[0, 0]), // Unreadable first name still occupies index 1.
            record(
                0x23,
                &hex::decode("0000000000000700434f4d504c455802001c17").unwrap(),
            ),
            record(0x17, &[1, 0, 0, 0, 0xfe, 0xff, 0xfe, 0xff]),
        ],
        vec![record(6, &formula)],
        0,
    );
    let workbook = parse(&stream);
    let cell = &workbook.sheets[0].cells[0];
    let formula = cell.formula.as_ref().unwrap();
    assert_eq!(
        formula.derived_expression.as_ref().unwrap().value,
        "COMPLEX(3,4)"
    );
    assert_eq!(formula.cache.value, Some(CellValue::Number(7.)));
    assert_eq!(formula.attributes["binary_tokens_hex"], hex::encode(tokens));
    assert!(formula.text.is_empty());
    let diagnostics = workbook
        .diagnostics
        .iter()
        .filter(|d| d.code == "legacy_external_name_source")
        .collect::<Vec<_>>();
    assert_eq!(diagnostics.len(), 2);
    assert!(diagnostics[0].message.contains("raw_hex=0000"));
    assert!(diagnostics[1].message.contains("COMPLEX"));
    assert_eq!(
        formula
            .derived_expression
            .as_ref()
            .unwrap()
            .provenance
            .sources
            .len(),
        1
    );
}

#[test]
fn biff8_missing_external_sheets_keep_workbook_identity_tokens_and_caches() {
    let target = "\u{1}\u{1}DO'Brien\u{3}Book.xls";
    let mut book = vec![0, 0];
    book.extend((target.len() as u16).to_le_bytes());
    book.push(0);
    book.extend(target.bytes());
    for class in [0, 0x20, 0x40] {
        for (token, payload, expected) in [
            (0x3a, "0b001f00", "$AF$12"),
            (0x3b, "0b000c001f002000", "$AF$12:$AG$13"),
            (0x3c, "00000000", "#REF!"),
            (0x3d, "0000000000000000", "#REF!"),
        ] {
            let mut tokens = vec![token + class, 0, 0];
            tokens.extend(hex::decode(payload).unwrap());
            let mut formula = vec![0u8; 22];
            formula[6..14].copy_from_slice(&7f64.to_le_bytes());
            formula[20..22].copy_from_slice(&(tokens.len() as u16).to_le_bytes());
            formula.extend(&tokens);
            let stream = biff8_stream(
                vec![
                    record(0x1ae, &book),
                    record(0x17, &[1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]),
                ],
                vec![record(6, &formula)],
                0,
            );
            let workbook = parse(&stream);
            let formula = workbook.sheets[0].cells[0].formula.as_ref().unwrap();
            assert_eq!(
                formula.derived_expression.as_ref().unwrap().value,
                format!("'D:\\O''Brien\\[Book.xls]#REF'!{expected}")
            );
            assert_eq!(formula.cache.value, Some(CellValue::Number(7.)));
            assert_eq!(
                formula.attributes["binary_tokens_hex"],
                hex::encode(&tokens)
            );
            assert!(formula.text.is_empty());
        }
    }
    let mut formula = vec![0u8; 22];
    formula[20..22].copy_from_slice(&7u16.to_le_bytes());
    formula.extend(hex::decode("3a00000b001f00").unwrap());
    for (support, first, last, supbook) in [
        (book.clone(), 0xfffe, 0xfffe, 0),
        (book.clone(), 0xffff, 0, 0),
        (book.clone(), 0, 0xffff, 0),
        (book.clone(), 0xffff, 0xffff, 1),
        (vec![0, 0, 1, 0x3a], 0xffff, 0xffff, 0),
        (vec![0, 0, 0, 0], 0xffff, 0xffff, 0),
    ] {
        let mut xti = vec![1, 0];
        for value in [supbook, first, last] {
            xti.extend(u16::to_le_bytes(value));
        }
        let workbook = parse(&biff8_stream(
            vec![record(0x1ae, &support), record(0x17, &xti)],
            vec![record(6, &formula)],
            0,
        ));
        assert!(
            workbook.sheets[0].cells[0]
                .formula
                .as_ref()
                .unwrap()
                .derived_expression
                .is_none()
        );
    }
    let mut native_book = vec![0, 0];
    native_book.extend(string(target, false));
    let mut native_formula = vec![0u8; 24];
    native_formula[22..24].copy_from_slice(&9u16.to_le_bytes());
    native_formula.extend(hex::decode("3a00000b0000001f00").unwrap());
    let native = parse(&cell8_stream(
        vec![
            record(0x1ae, &native_book),
            record(0x17, &[1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]),
        ],
        vec![record(6, &native_formula)],
    ));
    assert!(
        native.sheets[0].cells[0]
            .formula
            .as_ref()
            .unwrap()
            .derived_expression
            .is_none()
    );
}

#[test]
fn biff8_deleted_local_xti_preserves_coordinates_without_external_resolution() {
    let mut payload = vec![0u8; 22];
    let tokens = hex::decode("5a00000b001fc0").unwrap();
    payload[20..22].copy_from_slice(&(tokens.len() as u16).to_le_bytes());
    payload.extend(tokens);
    let workbook = parse(&biff8_stream(
        vec![
            record(0x1ae, &[1, 0, 1, 4]),
            record(0x17, &[1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]),
        ],
        vec![record(6, &payload)],
        0,
    ));
    assert_eq!(
        workbook.sheets[0].cells[0]
            .formula
            .as_ref()
            .unwrap()
            .derived_expression
            .as_ref()
            .unwrap()
            .value,
        "#REF!AF12"
    );
    let unresolved = parse(&biff8_stream(
        vec![record(0x17, &[1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff])],
        vec![record(6, &payload)],
        0,
    ));
    assert!(
        unresolved.sheets[0].cells[0]
            .formula
            .as_ref()
            .unwrap()
            .derived_expression
            .is_none()
    );
}

#[test]
fn owned_compound_input_preserves_source_hash_and_errors() {
    let bytes = include_bytes!("../../../../fixtures/legacy/biff8.nxl");
    let extract = |bytes, limits: &Limits| {
        extract_bytes_with_options(
            bytes,
            None,
            limits,
            ExtractOptions {
                cell_retention: Some(CellRetention::Inventory),
                ..Default::default()
            },
        )
    };
    let limits = Limits::default();
    let workbook = extract(Cow::Owned(bytes.to_vec()), &limits).unwrap();
    assert_eq!(
        workbook.source.sha256.as_str(),
        "5584c1604440dc0e2d9815bfa0daf72d37be99f56d25662d6205c86dc8efcd1f"
    );
    assert_eq!(workbook, extract(Cow::Borrowed(bytes), &limits).unwrap());
    for (bytes, limits) in [
        (&bytes[..16], limits),
        (
            bytes.as_slice(),
            Limits {
                max_input_bytes: bytes.len() as u64 - 1,
                ..Limits::default()
            },
        ),
    ] {
        assert_eq!(
            extract(Cow::Owned(bytes.to_vec()), &limits)
                .unwrap_err()
                .to_string(),
            extract(Cow::Borrowed(bytes), &limits)
                .unwrap_err()
                .to_string()
        );
    }
}

#[test]
fn discarded_physical_cells_use_the_same_caps_as_retained_evidence() {
    let stream = numeric(0, 0, 2.0);
    let record = record::Record {
        id: 0x0203,
        offset: 0,
        header_size: 4,
        data: &stream[4..],
    };
    let styles = Styles {
        number_formats: vec![NumberFormatDefinition {
            id: 164,
            format_code: "0.0000".into(),
            decoded_code: None,
            source_part: "Workbook".into(),
        }],
        cell_formats: vec![CellFormat {
            number_format_id: Some(164),
            ..Default::default()
        }],
        ..Default::default()
    };
    let sources = CellSources {
        stream: &stream,
        stream_name: "Workbook",
        styles: &styles,
    };
    let run = |limits: &Limits, discard, range: Option<Range<usize>>| {
        let mut budget = Budget {
            limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        let result = if discard {
            sources.charge_discarded_cell(record, 0, &mut budget, range)
        } else {
            sources
                .physical_cell(
                    record,
                    "A1".parse().unwrap(),
                    0,
                    StoredCell::default(),
                    &mut budget,
                    range,
                )
                .map(|_| ())
        };
        (
            result.map_err(|error| error.to_string()),
            budget.cells,
            budget.text_bytes,
        )
    };
    assert_eq!(run(&Limits::default(), true, None), (Ok(()), 1, 50));
    for limits in [
        Limits::default(),
        Limits {
            max_cells: 0,
            ..Limits::default()
        },
        Limits {
            max_string_bytes: 35,
            ..Limits::default()
        },
        Limits {
            max_decoded_text_bytes: 41,
            ..Limits::default()
        },
        Limits {
            max_decoded_text_bytes: 49,
            ..Limits::default()
        },
        Limits {
            max_processing_millis: 0,
            ..Limits::default()
        },
    ] {
        for range in [None, Some(3..8), Some(2..99)] {
            assert_eq!(
                run(&limits, true, range.clone()),
                run(&limits, false, range)
            );
        }
    }
}

#[test]
fn discarded_shared_text_charges_both_copies_and_leaves_rich_cells_available() {
    let mut shared = strings::SharedStrings::default();
    let limits = Limits::default();
    for rich_text in [None, Some(RichText::default())] {
        shared
            .append(
                strings::DecodedString {
                    text: "text".into(),
                    rich_text,
                    unresolved_runs: false,
                },
                &limits,
            )
            .unwrap();
    }
    let run = |limits: &Limits, index, discard| {
        let mut budget = Budget {
            limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        let result = if discard {
            shared.charge_plain_cell(index, &mut budget)
        } else {
            shared.stored_cell(index, &mut budget).map(|_| true)
        };
        (result.map_err(|error| error.to_string()), budget.text_bytes)
    };
    assert_eq!(run(&limits, 0, true), (Ok(true), 8));
    assert_eq!(run(&limits, 1, true), (Ok(false), 0));
    assert_eq!(run(&limits, 2, true), run(&limits, 2, false));
    let limits = Limits {
        max_decoded_text_bytes: 7,
        ..limits
    };
    assert_eq!(run(&limits, 0, true), run(&limits, 0, false));
    assert!(run(&limits, 0, true).0.is_err());
}
