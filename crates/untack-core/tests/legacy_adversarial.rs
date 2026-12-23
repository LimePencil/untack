//! Independent, authored binary fixtures. No downloaded document is embedded.
//! Exercise the public extraction path, including CFB ownership and evidence.

use untack_core::{
    extract::extract_bytes,
    limits::Limits,
    model::{CacheFreshness, CellValue, RawValue},
    package::{PackageError, PackageFormat},
    spreadsheet::{self, OpenOptions, Selection},
};

const FREE: u32 = 0xffff_ffff;
const END: u32 = 0xffff_fffe;
const FAT: u32 = 0xffff_fffd;

fn put16(bytes: &mut [u8], at: usize, n: u16) {
    bytes[at..at + 2].copy_from_slice(&n.to_le_bytes());
}
fn put32(bytes: &mut [u8], at: usize, n: u32) {
    bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
}
fn put64(bytes: &mut [u8], at: usize, n: u64) {
    bytes[at..at + 8].copy_from_slice(&n.to_le_bytes());
}

fn entry(bytes: &mut [u8], at: usize, name: &str, kind: u8, start: u32, size: usize) {
    let units: Vec<_> = name.encode_utf16().chain([0]).collect();
    for (i, unit) in units.iter().enumerate() {
        put16(bytes, at + i * 2, *unit);
    }
    put16(bytes, at + 64, (units.len() * 2) as u16);
    bytes[at + 66] = kind;
    bytes[at + 67] = 1;
    for offset in [68, 72, 76] {
        put32(bytes, at + offset, FREE);
    }
    put32(bytes, at + 116, start);
    put64(bytes, at + 120, size as u64);
}

/// A single-stream CFB v3, independently laid out from the published container
/// fields. Small streams use a mini FAT; large ones use physical sectors.
fn compound(stream: &[u8]) -> Vec<u8> {
    let small = stream.len() < 4096;
    let allocated = if small {
        stream.len().div_ceil(64) * 64
    } else {
        stream.len()
    };
    let data_sectors = allocated.div_ceil(512);
    let data_start = if small { 3usize } else { 2usize };
    let sector_count = data_start + data_sectors;
    assert!(sector_count < 128);
    let mut bytes = vec![0; (sector_count + 1) * 512];
    bytes[..8].copy_from_slice(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
    for (at, n) in [(24, 0x3e), (26, 3), (28, 0xfffe), (30, 9), (32, 6)] {
        put16(&mut bytes, at, n);
    }
    put32(&mut bytes, 44, 1);
    put32(&mut bytes, 48, 1);
    put32(&mut bytes, 56, 4096);
    put32(&mut bytes, 60, if small { 2 } else { END });
    put32(&mut bytes, 64, u32::from(small));
    put32(&mut bytes, 68, END);
    for at in (76..512).step_by(4) {
        put32(&mut bytes, at, FREE);
    }
    put32(&mut bytes, 76, 0);
    for at in (512..1024).step_by(4) {
        put32(&mut bytes, at, FREE);
    }
    put32(&mut bytes, 512, FAT);
    put32(&mut bytes, 516, END);
    if small {
        put32(&mut bytes, 520, END);
    }
    for id in data_start..sector_count {
        put32(
            &mut bytes,
            512 + id * 4,
            if id + 1 == sector_count {
                END
            } else {
                id as u32 + 1
            },
        );
    }
    entry(
        &mut bytes,
        1024,
        "Root Entry",
        5,
        if small { data_start as u32 } else { END },
        if small { allocated } else { 0 },
    );
    put32(&mut bytes, 1100, 1);
    entry(
        &mut bytes,
        1152,
        "Workbook",
        2,
        if small { 0 } else { data_start as u32 },
        stream.len(),
    );
    if small {
        for at in (1536..2048).step_by(4) {
            put32(&mut bytes, at, FREE);
        }
        let minis = allocated / 64;
        for mini in 0..minis {
            put32(
                &mut bytes,
                1536 + mini * 4,
                if mini + 1 == minis {
                    END
                } else {
                    mini as u32 + 1
                },
            );
        }
    }
    let at = (data_start + 1) * 512;
    bytes[at..at + stream.len()].copy_from_slice(stream);
    bytes
}

fn rec(id: u16, payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() < 0x8000);
    let mut result = id.to_le_bytes().to_vec();
    result.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    result.extend_from_slice(payload);
    result
}
fn bof(version: u16, kind: u16) -> Vec<u8> {
    let mut bytes = vec![0; 16];
    put16(&mut bytes, 0, version);
    put16(&mut bytes, 2, kind);
    rec(0x0809, &bytes)
}
fn text(value: &str, cell8: bool, short: bool) -> Vec<u8> {
    let units: Vec<u16> = value.encode_utf16().collect();
    let mut bytes = if short {
        vec![units.len() as u8]
    } else {
        (units.len() as u16).to_le_bytes().to_vec()
    };
    bytes.push(u8::from(!cell8));
    for unit in units {
        bytes.extend(unit.to_le_bytes());
    }
    bytes
}

fn workbook(cell8: bool, globals: &[Vec<u8>], sheets: &[Vec<Vec<u8>>]) -> Vec<u8> {
    let version = if cell8 { 0x1001 } else { 0x0600 };
    let mut bytes = bof(version, 5);
    for item in globals {
        bytes.extend(item);
    }
    let mut positions = Vec::new();
    for index in 0..sheets.len() {
        positions.push(bytes.len() + 4);
        let mut payload = vec![0; 6];
        payload.extend(text(&format!("S{index}"), cell8, true));
        bytes.extend(rec(0x0085, &payload));
    }
    bytes.extend(rec(0x000a, &[]));
    for (records, position) in sheets.iter().zip(positions) {
        let offset = bytes.len() as u32;
        put32(&mut bytes, position, offset);
        bytes.extend(bof(version, 0x0010));
        for item in records {
            bytes.extend(item);
        }
        bytes.extend(rec(0x000a, &[]));
    }
    bytes
}
fn number(cell8: bool, row: u32, col: u16, value: f64) -> Vec<u8> {
    let mut payload = if cell8 {
        row.to_le_bytes().to_vec()
    } else {
        (row as u16).to_le_bytes().to_vec()
    };
    payload.extend(col.to_le_bytes());
    payload.extend(0u16.to_le_bytes());
    payload.extend(value.to_le_bytes());
    rec(0x0203, &payload)
}
fn formula(cell8: bool, row: u32, cache: [u8; 8], tokens: &[u8]) -> Vec<u8> {
    let mut payload = if cell8 {
        row.to_le_bytes().to_vec()
    } else {
        (row as u16).to_le_bytes().to_vec()
    };
    payload.extend([0; 4]);
    payload.extend(cache);
    payload.extend([0; 6]);
    payload.extend((tokens.len() as u16).to_le_bytes());
    payload.extend(tokens);
    rec(0x0006, &payload)
}
fn parse(stream: &[u8]) -> Result<untack_core::model::Workbook, PackageError> {
    extract_bytes(compound(stream), &Limits::default())
}
fn malformed(stream: &[u8]) {
    assert!(matches!(
        parse(stream),
        Err(PackageError::MalformedPackage(_))
    ));
}

#[test]
fn legacy_source_sheet_selection_keeps_slots_and_checks_encryption() {
    let limits = Limits {
        max_cells: 1,
        ..Limits::default()
    };
    let options = OpenOptions {
        sheet_indices: Some(vec![1]),
        ..OpenOptions::default()
    };
    for cell8 in [false, true] {
        let selected = vec![number(cell8, 0, 0, 13.0)];
        let stream = workbook(cell8, &[], &[vec![rec(0x0203, &[0, 0])], selected.clone()]);
        malformed(&stream);
        let snapshot =
            spreadsheet::extract_bytes_with_options(compound(&stream), &limits, options.clone())
                .unwrap();
        let view: serde_json::Value = serde_json::from_slice(
            &snapshot
                .bounded_json(Selection::default(), &limits)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(snapshot.source_sheet_count(), 2);
        assert_eq!(view["sheet_count"], 2);
        assert_eq!(view["sheets"][0]["id"], "sheet1");
        assert_eq!(view["sheets"][0]["cells"], serde_json::json!([]));
        assert_eq!(view["sheets"][1]["order"], 1);
        assert_eq!(view["sheets"][1]["cells"][0][2], "13");

        let encrypted = workbook(cell8, &[], &[vec![rec(0x002f, &[0, 0])], selected]);
        assert!(matches!(
            spreadsheet::extract_bytes_with_options(compound(&encrypted), &limits, options.clone()),
            Err(PackageError::UnsupportedFormat {
                format: PackageFormat::Encrypted,
                ..
            })
        ));
    }
}

#[test]
fn legacy_snapshot_can_retain_a_prefix_of_an_over_limit_catalog() {
    let defaults = Limits::default();
    for cell8 in [false, true] {
        let sheets = vec![vec![number(cell8, 0, 0, 13.0)]; 257];
        let bytes = compound(&workbook(cell8, &[], &sheets));
        assert!(matches!(
            extract_bytes(bytes.clone(), &defaults),
            Err(PackageError::Limit(_))
        ));
        let limits = Limits {
            max_cells: 1,
            ..Limits::default()
        };
        let options = OpenOptions {
            sheet_limit: std::num::NonZeroU32::new(100),
            sheet_indices: Some(vec![0, 100, 256]),
            ..OpenOptions::default()
        };
        let snapshot = spreadsheet::extract_bytes_with_options(bytes, &limits, options).unwrap();
        let view: serde_json::Value = serde_json::from_slice(
            &snapshot
                .bounded_json(Selection::default(), &limits)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(snapshot.source_sheet_count(), 257);
        assert_eq!(view["sheet_count"], 100);
        assert_eq!(view["sheets"][0]["cells"][0][2], "13");
        assert_eq!(view["sheets"][99]["cells"], serde_json::json!([]));
        assert!(
            view["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["code"] == "sheet_limit_reached"
                    && item["message"] == "Retained the first 100 of 257 workbook sheets")
        );
    }
}

#[test]
fn stored_biff_xf_records_consume_the_metadata_allowance() {
    for cell8 in [false, true] {
        let stream = workbook(
            cell8,
            &[rec(0x00e0, &[0; 20])],
            &[vec![number(cell8, 0, 0, 5.0)]],
        );
        let source = compound(&stream);
        let mut limits = Limits {
            max_metadata_items: 0,
            ..Limits::default()
        };
        let error = extract_bytes(source.clone(), &limits)
            .err()
            .expect("retained XF must use the metadata allowance");
        let PackageError::Limit(limit) = error else {
            panic!("unexpected style budget error {error}");
        };
        assert_eq!(limit.resource, "metadata items");
        assert_eq!((limit.limit, limit.actual), (0, 1));

        limits.max_metadata_items = 1;
        let book = extract_bytes(source, &limits).unwrap();
        assert_eq!(book.styles.cell_formats.len(), 1);
        assert_eq!(
            book.sheets[0].cells[0].stored.value,
            Some(CellValue::Number(5.0))
        );
    }
}

#[test]
fn biff8_rstring_keeps_text_style_and_exact_record_evidence() {
    let mut payload = vec![0; 6];
    payload.extend(text("한셀 rich", false, false));
    payload.extend(1u16.to_le_bytes());
    payload.extend(0u16.to_le_bytes());
    payload.extend(2u16.to_le_bytes());
    let original = rec(0x00d6, &payload);
    let result = parse(&workbook(false, &[], &[vec![original.clone()]])).unwrap();
    let cell = &result.sheets[0].cells[0];
    assert_eq!(
        cell.stored.value,
        Some(CellValue::String("한셀 rich".into()))
    );
    assert_eq!(cell.style.as_ref().unwrap().style_index, Some(0));
    assert_eq!(
        cell.binary_source.as_ref().unwrap().raw_hex,
        hex::encode(original)
    );
    payload.pop();
    malformed(&workbook(false, &[], &[vec![rec(0x00d6, &payload)]]));
    assert!(matches!(
        parse(&workbook(true, &[], &[vec![rec(0x00d6, &payload)]])),
        Err(PackageError::UnsupportedFormat { .. })
    ));
}

fn comment_object(id: u16) -> Vec<u8> {
    let mut payload = vec![0; 52];
    put16(&mut payload, 0, 0x0015);
    put16(&mut payload, 2, 18);
    put16(&mut payload, 4, 0x0019);
    put16(&mut payload, 6, id);
    put16(&mut payload, 22, 0x000d);
    put16(&mut payload, 24, 22);
    rec(0x005d, &payload)
}

fn cell8_note(id: u16, row: u32, col: u16, author: &str) -> Vec<u8> {
    let mut payload = row.to_le_bytes().to_vec();
    payload.extend(col.to_le_bytes());
    payload.extend(2u16.to_le_bytes());
    payload.extend(id.to_le_bytes());
    payload.extend(text(author, true, false));
    rec(0x001c, &payload)
}

fn cell8_txo(body: &str) -> Vec<u8> {
    let mut payload = vec![0; 10];
    payload.extend(text(body, true, false));
    rec(0x01b6, &payload)
}

fn defined_name_record(name: &str, tokens: &[u8], cell8: bool) -> Vec<u8> {
    let mut payload = vec![0; 14];
    payload[3] = name.encode_utf16().count() as u8;
    put16(&mut payload, 4, tokens.len() as u16);
    payload.extend_from_slice(&text(name, cell8, true)[1..]);
    payload.extend_from_slice(tokens);
    rec(0x0018, &payload)
}

#[test]
fn legacy_defined_names_keep_authored_fields_distinct_from_derived_expressions() {
    use untack_core::model::CoverageStatus;
    for cell8 in [false, true] {
        let globals = [
            defined_name_record("", &[], cell8),
            defined_name_record("Count", &[0x1e, 7, 0], cell8),
        ];
        let result = parse(&workbook(
            cell8,
            &globals,
            &[vec![formula(
                cell8,
                0,
                7f64.to_le_bytes(),
                &[0x23, 2, 0, 0, 0],
            )]],
        ))
        .unwrap();
        assert_eq!(result.defined_names.len(), 2);
        let name = &result.defined_names[1];
        assert_eq!(name.name, "Count");
        assert!(name.definition.is_empty());
        assert!(name.resolved_ranges.is_empty());
        assert_eq!(name.attributes["binary_tokens_hex"], "1e0700");
        assert_eq!(name.attributes["derived_expression"], "7");
        assert_eq!(
            name.attributes["expression_origin"],
            "legacy_postfix_token_decode"
        );
        assert!(
            result.defined_names[0]
                .attributes
                .contains_key("expression_decode_error")
        );
        assert_eq!(
            result.sheets[0].cells[0]
                .formula
                .as_ref()
                .unwrap()
                .derived_expression_text(),
            Some("Count")
        );
        assert_eq!(
            result
                .coverage
                .iter()
                .find(|c| c.feature == "defined_name_expressions")
                .unwrap()
                .status,
            CoverageStatus::PresentButUnsupported
        );
    }
}

#[test]
fn native_memory_n_names_keep_full_payloads_and_unresolved_reference_context() {
    for class in [0x2e, 0x2f, 0x4e, 0x4f, 0x6e, 0x6f] {
        let tokens = [class, 0xff, 0xff, 0x1e, 7, 0];
        let original = defined_name_record("Count", &tokens, true);
        let result = parse(&workbook(true, &[original.clone()], &[vec![]])).unwrap();
        let name = &result.defined_names[0];
        assert_eq!(name.name, "Count");
        assert!(name.definition.is_empty());
        assert!(name.resolved_ranges.is_empty());
        assert_eq!(name.attributes["derived_expression"], "7");
        assert_eq!(
            name.attributes["expression_origin"],
            "legacy_postfix_token_decode"
        );
        assert_eq!(name.attributes["binary_tokens_hex"], hex::encode(tokens));
        assert_eq!(
            name.attributes["binary_name_record_hex"],
            hex::encode(&original[4..])
        );
        let unresolved = [class, 0xff, 0xff, 0x24, 0, 0, 0, 0, 0, 0];
        let result = parse(&workbook(
            true,
            &[defined_name_record("Count", &unresolved, true)],
            &[vec![]],
        ))
        .unwrap();
        let name = &result.defined_names[0];
        assert!(!name.attributes.contains_key("derived_expression"));
        assert!(name.attributes.contains_key("expression_decode_error"));
        assert_eq!(
            name.attributes["binary_tokens_hex"],
            hex::encode(unresolved)
        );
    }
}

#[test]
fn legacy_defined_names_retain_full_payload_flags_and_existing_evidence() {
    use untack_core::model::NameScope;

    for cell8 in [false, true] {
        let mut hidden = defined_name_record("HiddenΣ", &[0x1e, 7, 0], cell8)[4..].to_vec();
        put16(&mut hidden, 0, 0x8001); // Hidden plus an uninterpreted high bit.
        hidden[2] = 0xa5;
        put16(&mut hidden, 6, 0xbeef);
        put16(&mut hidden, 8, 1);
        hidden.extend_from_slice(&[0xde, 0xad, 0, 0xff]);
        let mut visible = defined_name_record("Visible", &[0x1e, 9, 0], cell8)[4..].to_vec();
        put16(&mut visible, 0, 0x8000);
        let records = [rec(0x0018, &hidden), rec(0x0018, &visible)];
        let book = parse(&workbook(cell8, &records, &[vec![]])).unwrap();
        assert_eq!(book.defined_names.len(), 2);
        let hidden_name = &book.defined_names[0];
        assert_eq!(hidden_name.name, "HiddenΣ");
        assert!(hidden_name.hidden);
        assert!(matches!(
            &hidden_name.scope,
            NameScope::Sheet { sheet_id } if sheet_id == "sheet1"
        ));
        assert_eq!(hidden_name.attributes["binary_flags"], "32769");
        assert_eq!(
            hidden_name.attributes["binary_name_record_hex"],
            hex::encode(&hidden)
        );
        assert_eq!(hidden_name.attributes["binary_tokens_hex"], "1e0700");
        assert_eq!(hidden_name.attributes["binary_extra_hex"], "dead00ff");
        assert_eq!(hidden_name.attributes["binary_record_offset"], "20");
        assert!(hidden_name.definition.is_empty());
        assert!(hidden_name.resolved_ranges.is_empty());

        let visible_name = &book.defined_names[1];
        assert_eq!(visible_name.name, "Visible");
        assert!(!visible_name.hidden);
        assert!(matches!(visible_name.scope, NameScope::Workbook));
        assert_eq!(visible_name.attributes["binary_flags"], "32768");
        assert_eq!(
            visible_name.attributes["binary_name_record_hex"],
            hex::encode(&visible)
        );
        assert_eq!(visible_name.attributes["binary_tokens_hex"], "1e0900");
        assert!(!visible_name.attributes.contains_key("binary_extra_hex"));
        assert_eq!(
            visible_name.attributes["binary_record_offset"],
            (20 + records[0].len()).to_string()
        );
        assert_eq!(visible_name.attributes["derived_expression"], "9");
    }
}

#[test]
fn legacy_defined_names_keep_builtin_identifiers_in_raw_payloads() {
    for cell8 in [false, true] {
        for (raw_id, flags, expected_name, hidden) in [
            ("\u{d}", 0x8021, "_xlnm._FilterDatabase", true),
            ("\u{7f}", 0x8020, "_xlnm.Builtin_127", false),
        ] {
            let mut payload = defined_name_record(raw_id, &[0x1e, 7, 0], cell8)[4..].to_vec();
            put16(&mut payload, 0, flags);
            let book = parse(&workbook(cell8, &[rec(0x0018, &payload)], &[vec![]])).unwrap();
            assert_eq!(book.defined_names.len(), 1);
            let name = &book.defined_names[0];
            assert_eq!(name.name, expected_name);
            assert_eq!(name.hidden, hidden);
            assert_eq!(name.attributes["binary_flags"], flags.to_string());
            assert_eq!(
                name.attributes["binary_name_record_hex"],
                hex::encode(&payload)
            );
            assert_eq!(name.attributes["binary_tokens_hex"], "1e0700");
            assert_eq!(name.attributes["binary_record_offset"], "20");
            assert!(!name.attributes.contains_key("binary_extra_hex"));
            assert!(name.definition.is_empty());
            assert!(name.resolved_ranges.is_empty());
        }
    }
}

#[test]
fn legacy_defined_name_full_payload_hex_obeys_string_and_total_text_limits() {
    for cell8 in [false, true] {
        let long_name = "A".repeat(128);
        let mut payload = defined_name_record(&long_name, &[0x1e, 7, 0], cell8)[4..].to_vec();
        // Keep the raw payload larger than the workbook's fixed coverage text;
        // its existing extra-byte hex still fits below the full-payload cap.
        payload.extend_from_slice(&[0xa5; 4096]);
        let record = rec(0x0018, &payload);
        let hex_bytes = ((record.len() - 4) * 2) as u64;
        let bytes = compound(&workbook(cell8, &[record], &[vec![]]));
        let exact = Limits {
            max_string_bytes: hex_bytes,
            ..Limits::default()
        };
        let book = extract_bytes(bytes.clone(), &exact).unwrap();
        assert_eq!(
            book.defined_names[0].attributes["binary_name_record_hex"].len() as u64,
            hex_bytes
        );
        let too_short = Limits {
            max_string_bytes: hex_bytes - 1,
            ..Limits::default()
        };
        let Err(PackageError::Limit(error)) = extract_bytes(bytes.clone(), &too_short) else {
            panic!("full NAME payload hex must obey the individual string limit");
        };
        assert_eq!(error.resource, "individual record evidence bytes");
        assert_eq!(error.actual, hex_bytes);
        assert_eq!(error.limit, hex_bytes - 1);

        // The entire raw payload fits on its own, but must also be charged
        // alongside the decoded name and existing token evidence.
        let cumulative = Limits {
            max_decoded_text_bytes: hex_bytes,
            ..Limits::default()
        };
        let Err(PackageError::Limit(error)) = extract_bytes(bytes, &cumulative) else {
            panic!("full NAME payload hex must contribute to cumulative text usage");
        };
        assert_eq!(error.resource, "decoded model text bytes");
        assert!(error.actual >= hex_bytes + long_name.len() as u64);
        assert_eq!(error.limit, hex_bytes);
        let short = workbook(
            cell8,
            &[defined_name_record("A", &[0x1e, 7, 0], cell8)],
            &[vec![]],
        );
        assert!(extract_bytes(compound(&short), &cumulative).is_ok());
    }
}

#[test]
fn cell8_comments_attach_without_fabricating_cells_or_duplicating_drawing_text() {
    use untack_core::model::CoverageStatus;
    let stream = workbook(
        true,
        &[],
        &[vec![
            number(true, 0, 0, 7.0),
            cell8_txo("Drawing title"),
            comment_object(2),
            cell8_txo("Unattached\r\ncomment"),
            comment_object(1),
            rec(0x00ec, &[0, 0, 0x0d, 0xf0, 0, 0, 0, 0]),
            cell8_txo("Stored-cell comment"),
            cell8_note(1, 0, 0, "Author one"),
            cell8_note(2, 70000, 3, "Author two"),
        ]],
    );
    let result = parse(&stream).unwrap();
    let sheet = &result.sheets[0];
    assert_eq!(sheet.cells.len(), 1);
    assert_eq!(sheet.cells[0].stored.value, Some(CellValue::Number(7.0)));
    assert_eq!(sheet.cells[0].comments[0].text, "Stored-cell comment");
    assert_eq!(
        sheet.cells[0].comments[0].author.as_deref(),
        Some("Author one")
    );
    assert_eq!(sheet.unattached_comments.len(), 1);
    assert_eq!(sheet.unattached_comments[0].address.to_string(), "D70001");
    assert_eq!(
        sheet.unattached_comments[0].comment.text,
        "Unattached\r\ncomment"
    );
    assert_eq!(sheet.observed_bounds.unwrap().to_string(), "A1");
    assert_eq!(sheet.drawing_text.len(), 1);
    assert_eq!(sheet.drawing_text[0].paragraphs, ["Drawing title"]);
    assert_eq!(
        sheet
            .diagnostics
            .iter()
            .filter(|d| d.code == "legacy_comment_source")
            .count(),
        2
    );
    assert_eq!(
        result
            .coverage
            .iter()
            .find(|c| c.feature == "comments")
            .unwrap()
            .status,
        CoverageStatus::Extracted
    );

    let unresolved = parse(&workbook(true, &[], &[vec![cell8_note(9, 0, 0, "A")]])).unwrap();
    assert!(unresolved.sheets[0].cells.is_empty());
    assert!(unresolved.sheets[0].unattached_comments.is_empty());
    assert_eq!(
        unresolved
            .coverage
            .iter()
            .find(|c| c.feature == "comments")
            .unwrap()
            .status,
        CoverageStatus::PresentButUnsupported
    );
}

#[test]
fn both_dialects_preserve_the_original_number_record_at_its_stream_offset() {
    for cell8 in [false, true] {
        let record = number(cell8, if cell8 { 70_000 } else { 65_535 }, 3, -0.0);
        let stream = workbook(cell8, &[], &[vec![record.clone()]]);
        let result = parse(&stream).unwrap();
        let cell = &result.sheets[0].cells[0];
        assert_eq!(
            cell.address.to_string(),
            if cell8 { "D70001" } else { "D65536" }
        );
        assert!(
            matches!(cell.stored.value, Some(CellValue::Number(n)) if n.to_bits() == (-0.0f64).to_bits())
        );
        let evidence = cell.binary_source.as_ref().unwrap();
        assert_eq!(evidence.stream, "Workbook");
        assert_eq!(evidence.raw_hex, hex::encode(&record));
        assert_eq!(
            &stream[evidence.offset as usize..evidence.offset as usize + record.len()],
            record
        );
        assert_eq!(evidence.raw_offset, None);
    }
}

#[test]
fn cell8_can_identify_a_version_inside_an_extended_length_first_bof() {
    let mut stream = workbook(true, &[], &[vec![number(true, 0, 0, 42.0)]]);
    let sheet = u32::from_le_bytes(stream[24..28].try_into().unwrap());
    put16(&mut stream, 2, 0x8010);
    stream.splice(4..4, [0, 0]);
    put32(&mut stream, 26, sheet + 2);
    let result = parse(&stream).unwrap();
    assert_eq!(
        result.sheets[0].cells[0].stored.value,
        Some(CellValue::Number(42.0))
    );
    let evidence = result.sheets[0].cells[0].binary_source.as_ref().unwrap();
    assert_eq!(
        &stream[evidence.offset as usize..evidence.offset as usize + 4],
        &[3, 2, 16, 0]
    );
}

#[test]
fn packed_cells_prove_each_owning_record_and_the_exact_value_slice() {
    for cell8 in [false, true] {
        let mut payload = if cell8 {
            7u32.to_le_bytes().to_vec()
        } else {
            7u16.to_le_bytes().to_vec()
        };
        payload.extend(2u16.to_le_bytes());
        for integer in [10i32, -25] {
            payload.extend(0u16.to_le_bytes());
            payload.extend(((integer << 2) as u32 | 2).to_le_bytes());
        }
        payload.extend(3u16.to_le_bytes());
        let record = rec(0x00bd, &payload);
        let stream = workbook(cell8, &[], &[vec![record]]);
        let result = parse(&stream).unwrap();
        for (index, (cell, expected)) in
            result.sheets[0].cells.iter().zip([10.0, -25.0]).enumerate()
        {
            assert_eq!(cell.stored.value, Some(CellValue::Number(expected)));
            let evidence = cell.binary_source.as_ref().unwrap();
            let relative = if cell8 { 6 } else { 4 } + index * 6;
            let absolute = evidence.offset + 4 + relative as u64;
            assert_eq!(evidence.raw_offset, Some(absolute));
            assert_eq!(
                evidence.raw_hex,
                hex::encode(&stream[absolute as usize..absolute as usize + 6])
            );
            assert_eq!(evidence.record_id, 0x00bd);
        }
    }
}

#[test]
fn nonfinite_numbers_remain_explicit_binary_evidence() {
    let stream = workbook(
        true,
        &[],
        &[vec![
            number(true, 0, 0, f64::INFINITY),
            number(true, 1, 0, f64::NAN),
        ]],
    );
    let result = parse(&stream).unwrap();
    for cell in &result.sheets[0].cells {
        assert!(
            matches!(&cell.stored.value, Some(CellValue::Unsupported { storage_type: Some(kind), raw: Some(raw) }) if kind == "nonfinite_binary_f64" && raw.starts_with("0x"))
        );
        assert!(cell.binary_source.is_some());
    }
    assert!(serde_json::to_string(&result).is_ok());
}

#[test]
fn distinct_formula_cache_tags_and_unknown_tokens_do_not_invent_source_expressions() {
    for cell8 in [false, true] {
        let caches = [
            3.5f64.to_le_bytes(),
            [1, 0, 1, 0, 0, 0, 255, 255],
            [2, 0, 7, 0, 0, 0, 255, 255],
            [3, 0, 0, 0, 0, 0, 255, 255],
            [0, 0, 0, 0, 0, 0, 255, 255],
        ];
        let mut records: Vec<_> = caches
            .iter()
            .enumerate()
            .map(|(row, cache)| formula(cell8, row as u32, *cache, &[0xff]))
            .collect();
        records.push(rec(0x0207, &text("saved", cell8, false)));
        let result = parse(&workbook(cell8, &[], &[records])).unwrap();
        let cells = &result.sheets[0].cells;
        let expected = [
            CellValue::Number(3.5),
            CellValue::Boolean(true),
            CellValue::Error("#DIV/0!".into()),
            CellValue::String(String::new()),
            CellValue::String("saved".into()),
        ];
        for (cell, value) in cells.iter().zip(expected) {
            let formula = cell.formula.as_ref().unwrap();
            assert_eq!(formula.cache.value.as_ref(), Some(&value));
            assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
            assert!(formula.text.is_empty());
            assert!(formula.derived_expression.is_none());
            assert_eq!(formula.attributes.get("binary_tokens_hex").unwrap(), "ff");
        }
        assert_eq!(
            cells[3].formula.as_ref().unwrap().cache.raw,
            RawValue::Empty
        );
    }
}

#[test]
fn string_formula_cache_cannot_disappear_or_attach_to_another_formula() {
    let pending = [0, 0, 0, 0, 0, 0, 255, 255];
    for cell8 in [false, true] {
        malformed(&workbook(
            cell8,
            &[],
            &[vec![formula(cell8, 0, pending, &[0x1e, 1, 0])]],
        ));
        malformed(&workbook(
            cell8,
            &[],
            &[vec![rec(0x0207, &text("orphan", cell8, false))]],
        ));
        malformed(&workbook(
            cell8,
            &[],
            &[vec![
                formula(cell8, 0, pending, &[0x1e, 1, 0]),
                number(cell8, 1, 0, 2.0),
                rec(0x0207, &text("late", cell8, false)),
            ]],
        ));
    }
}

#[test]
fn duplicate_cells_grid_overflow_and_sheet_offsets_are_rejected() {
    for cell8 in [false, true] {
        let n = number(cell8, 0, 0, 1.0);
        malformed(&workbook(cell8, &[], &[vec![n.clone(), n]]));
        malformed(&workbook(
            cell8,
            &[],
            &[vec![number(
                cell8,
                0,
                if cell8 { 16_384 } else { 256 },
                1.0,
            )]],
        ));
        if cell8 {
            malformed(&workbook(
                true,
                &[],
                &[vec![number(true, 1_048_576, 0, 1.0)]],
            ));
        }
        let mut stream = workbook(cell8, &[], &[vec![]]);
        // First BOUNDSHEET follows the 20-byte globals BOF. Offset 1 cannot
        // identify a physical record, even though it is within the input.
        put32(&mut stream, 24, 1);
        malformed(&stream);
        let mut stream = workbook(cell8, &[], &[vec![], vec![]]);
        let first = u32::from_le_bytes(stream[24..28].try_into().unwrap());
        let second_record = 20 + 4 + 12;
        put32(&mut stream, second_record + 4, first);
        malformed(&stream);
    }
}

#[test]
fn overlapping_sheet_substreams_and_truncated_physical_records_are_rejected() {
    let mut stream = workbook(true, &[], &[vec![], vec![]]);
    let first = u32::from_le_bytes(stream[24..28].try_into().unwrap()) as usize;
    // Change the first EOF into an empty vendor record, so the first sheet
    // would need to consume the second sheet to find its own closing EOF.
    put16(&mut stream, first + 20, 0xa123);
    malformed(&stream);
    let stream = workbook(true, &[], &[vec![number(true, 0, 0, 7.0)]]);
    for remove in 1..=8 {
        malformed(&stream[..stream.len() - remove]);
    }
    let mut extended = workbook(true, &[], &[vec![]]);
    let position = extended.len() - 4;
    // Extended length (2^30 - 1), six-byte header, no corresponding payload.
    extended.splice(position..position, [0x23, 0xa1, 0xff, 0xff, 0xff, 0x7f]);
    assert!(parse(&extended).is_err());
}

#[test]
fn biff8_eof_records_require_empty_payloads() {
    let original = workbook(false, &[], &[vec![number(false, 0, 0, 7.0)]]);
    let sheet = u32::from_le_bytes(original[24..28].try_into().unwrap()) as usize;
    for eof in [sheet - 4, original.len() - 4] {
        let mut stream = original.clone();
        put16(&mut stream, eof + 2, 1);
        stream.insert(eof + 4, 0x55);
        if eof < sheet {
            put32(&mut stream, 24, (sheet + 1) as u32);
        }
        assert!(matches!(
            parse(&stream),
            Err(PackageError::MalformedPackage(message)) if message.contains("BIFF8 EOF record")
        ));
    }
}

#[test]
fn biff8_boundsheet_offsets_cannot_select_an_embedded_chart() {
    let cell = number(false, 0, 0, 7.0);
    let cell_bytes = cell.len();
    let mut stream = workbook(
        false,
        &[],
        &[vec![cell, bof(0x0600, 0x0020), rec(0x000a, &[])]],
    );
    let workbook = parse(&stream).unwrap();
    assert_eq!(
        workbook.sheets[0].cells[0].stored.value,
        Some(CellValue::Number(7.0))
    );

    let sheet = u32::from_le_bytes(stream[24..28].try_into().unwrap()) as usize;
    let embedded_chart = sheet + bof(0x0600, 0x0010).len() + cell_bytes;
    put32(&mut stream, 24, embedded_chart as u32);
    stream[29] = 2; // BOUNDSHEET chart sheet type.
    assert!(matches!(
        parse(&stream),
        Err(PackageError::MalformedPackage(message)) if message.contains("nested BOF")
    ));
}

#[test]
fn compressed_and_wide_biff_sst_continuations_preserve_character_boundaries() {
    let mut sst = Vec::new();
    sst.extend(1u32.to_le_bytes());
    sst.extend(1u32.to_le_bytes());
    sst.extend(4u16.to_le_bytes());
    sst.extend([0, b'A', b'B']);
    let continuation = [1, 0x00, 0xd5, 0x00, 0xd6]; // Two valid BMP code units.
    let mut label = vec![0; 6];
    label.extend(0u32.to_le_bytes());
    let result = parse(&workbook(
        false,
        &[rec(0x00fc, &sst), rec(0x003c, &continuation)],
        &[vec![rec(0x00fd, &label)]],
    ))
    .unwrap();
    assert_eq!(
        result.sheets[0].cells[0].stored.value,
        Some(CellValue::String("AB\u{d500}\u{d600}".into()))
    );
    // An encoding flag cannot legalize half of a UTF-16 code unit.
    let mut broken = Vec::new();
    broken.extend(1u32.to_le_bytes());
    broken.extend(1u32.to_le_bytes());
    broken.extend([1, 0, 1, 0x00]);
    malformed(&workbook(
        false,
        &[rec(0x00fc, &broken), rec(0x003c, &[1, 0xd5])],
        &[vec![rec(0x00fd, &label)]],
    ));
}

#[test]
fn cell8_sst_continuation_is_explicitly_unsupported() {
    let mut sst = Vec::new();
    sst.extend(1u32.to_le_bytes());
    sst.extend(1u32.to_le_bytes());
    sst.extend([1, 0, 0]);
    assert!(matches!(
        parse(&workbook(
            true,
            &[rec(0x00fc, &sst), rec(0x003c, &[65, 0])],
            &[vec![]]
        )),
        Err(PackageError::UnsupportedFormat { .. })
    ));
}

#[test]
fn external_workbook_references_are_not_relabelled_as_local_sheet_formulas() {
    // SUPBOOK 0: self-referencing book. SUPBOOK 1: a separate external book.
    let self_book = rec(0x01ae, &[1, 0, 1, 4]);
    let external_book = rec(0x01ae, &[1, 0, 1, 0, 0, b'x', 2, 0, 0, b'S', b'0']);
    let extern_sheet = rec(0x0017, &[1, 0, 1, 0, 0, 0, 0, 0]);
    let tokens = [0x3a, 0, 0, 0, 0, 0, 0];
    let result = parse(&workbook(
        false,
        &[self_book, external_book, extern_sheet],
        &[vec![formula(false, 0, 19f64.to_le_bytes(), &tokens)]],
    ))
    .unwrap();
    let formula = result.sheets[0].cells[0].formula.as_ref().unwrap();
    assert_eq!(formula.cache.value, Some(CellValue::Number(19.0)));
    assert_eq!(formula.derived_expression_text(), Some("'[x]S0'!$A$1"));
    assert_eq!(result.external_references[0].target.as_deref(), Some("x"));
}

#[test]
fn shared_and_array_groups_keep_saved_caches_and_cite_original_anchor() {
    use untack_core::model::FormulaKind;
    for cell8 in [false, true] {
        for shared in [false, true] {
            let mut variants = vec![vec![0x1e, 7, 0]];
            if cell8 {
                variants.extend(
                    [0x2e, 0x2f, 0x4e, 0x4f, 0x6e, 0x6f]
                        .map(|class| vec![class, 0xff, 0xff, 0x1e, 7, 0]),
                );
            }
            for tokens in variants {
                let mut pointer = vec![1];
                pointer.extend(vec![0; if cell8 { 6 } else { 4 }]);
                let mut first = formula(cell8, 0, 7f64.to_le_bytes(), &pointer);
                let mut second = formula(cell8, 1, 9f64.to_le_bytes(), &pointer);
                if shared {
                    let flags = 4 + if cell8 { 8 } else { 6 } + 8;
                    put16(&mut first, flags, 8);
                    put16(&mut second, flags, 8);
                }
                let mut group = Vec::new();
                if cell8 {
                    group.extend(0u32.to_le_bytes());
                    group.extend(1u32.to_le_bytes());
                    group.extend([0; 4]);
                } else {
                    group.extend(0u16.to_le_bytes());
                    group.extend(1u16.to_le_bytes());
                    group.extend([0; 2]);
                }
                group.extend(if shared { vec![0, 2] } else { vec![0; 6] });
                group.extend((tokens.len() as u16).to_le_bytes());
                group.extend(&tokens);
                let metadata = rec(if shared { 0x04bc } else { 0x0221 }, &group);
                let result =
                    parse(&workbook(cell8, &[], &[vec![first, metadata, second]])).unwrap();
                let cells = &result.sheets[0].cells;
                assert_eq!(cells.len(), 2);
                for (i, cell) in cells.iter().enumerate() {
                    let formula = cell.formula.as_ref().unwrap();
                    assert_eq!(
                        formula.kind,
                        if shared {
                            FormulaKind::Shared
                        } else {
                            FormulaKind::Array
                        }
                    );
                    assert_eq!(formula.reference.as_deref(), Some("A1:A2"));
                    assert_eq!(formula.derived_expression_text(), Some("7"));
                    assert_eq!(
                        formula.cache.value,
                        Some(CellValue::Number(if i == 0 { 7.0 } else { 9.0 }))
                    );
                    assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
                    assert_eq!(
                        formula.attributes["binary_tokens_hex"],
                        hex::encode(&pointer)
                    );
                    assert_eq!(formula.attributes["binary_group_anchor"], "A1");
                    assert!(formula.text.is_empty());
                }
                let provenance = &cells[1]
                    .formula
                    .as_ref()
                    .unwrap()
                    .derived_expression
                    .as_ref()
                    .unwrap()
                    .provenance;
                assert_eq!(provenance.sources.len(), 2);
                assert_eq!(provenance.sources[1].range.to_string(), "A1");
            }
        }
    }
}

#[test]
fn metadata_hex_and_many_physical_records_obey_model_work_budgets() {
    let stream = workbook(true, &[rec(0x00e0, &vec![0; 256])], &[vec![]]);
    for limits in [
        Limits {
            max_string_bytes: 128,
            ..Limits::default()
        },
        Limits {
            max_decoded_text_bytes: 128,
            ..Limits::default()
        },
    ] {
        assert!(matches!(
            extract_bytes(compound(&stream), &limits),
            Err(PackageError::Limit(_))
        ));
    }
    let records = vec![rec(0xa123, &[]); 40];
    let stream = workbook(true, &[], &[records]);
    let limits = Limits {
        max_binary_records: 20,
        ..Limits::default()
    };
    assert!(matches!(
        extract_bytes(compound(&stream), &limits),
        Err(PackageError::Limit(_))
    ));
}

#[test]
fn repeated_custom_format_codes_are_charged_before_they_are_copied_into_cells() {
    let mut format = 164u16.to_le_bytes().to_vec();
    format.extend(text(&"x".repeat(64), true, false));
    let xf = rec(0x00e0, &[0, 0, 164, 0]);
    let records = (0..8).map(|row| number(true, row, 0, 1.0)).collect();
    let stream = workbook(true, &[rec(0x041e, &format), xf], &[records]);
    let limits = Limits {
        max_decoded_text_bytes: 512,
        ..Limits::default()
    };
    assert!(matches!(
        extract_bytes(compound(&stream), &limits),
        Err(PackageError::Limit(_))
    ));
}

#[test]
fn sheet_bof_type_and_boundsheet_kind_must_agree() {
    for cell8 in [false, true] {
        let mut stream = workbook(cell8, &[], &[vec![]]);
        let sheet = u32::from_le_bytes(stream[24..28].try_into().unwrap()) as usize;
        put16(&mut stream, sheet + 6, 5); // Globals BOF in a declared worksheet.
        malformed(&stream);
    }
}

#[test]
fn cfb_rejects_shared_mini_sectors_and_out_of_range_chains_for_all_live_streams() {
    let stream = workbook(true, &[], &[vec![number(true, 0, 0, 1.0)]]);
    let original = compound(&stream);
    let mut bytes = original.clone();
    entry(&mut bytes, 1280, "Other", 2, 0, stream.len());
    put32(&mut bytes, 1152 + 72, 2);
    assert!(matches!(
        extract_bytes(bytes, &Limits::default()),
        Err(PackageError::MalformedPackage(_))
    ));
    let mut bytes = original.clone();
    put32(&mut bytes, 1536, 0); // The first mini sector points to itself.
    assert!(matches!(
        extract_bytes(bytes, &Limits::default()),
        Err(PackageError::MalformedPackage(_))
    ));
    let mut bytes = original.clone();
    put32(&mut bytes, 512 + 3 * 4, 1); // Root mini stream overlaps directory.
    assert!(matches!(
        extract_bytes(bytes, &Limits::default()),
        Err(PackageError::MalformedPackage(_))
    ));
    let mut bytes = original.clone();
    put32(&mut bytes, 1152 + 116, 0xffff_fff0);
    assert!(matches!(
        extract_bytes(bytes, &Limits::default()),
        Err(PackageError::MalformedPackage(_))
    ));
    let mut bytes = original;
    put32(&mut bytes, 44, u32::MAX);
    assert!(matches!(
        extract_bytes(bytes, &Limits::default()),
        Err(PackageError::MalformedPackage(_))
    ));
}

#[test]
fn encryption_unknown_versions_and_zero_time_are_explicit_errors() {
    let stream = workbook(true, &[rec(0x002f, &[0, 0])], &[vec![]]);
    assert!(matches!(
        parse(&stream),
        Err(PackageError::UnsupportedFormat { .. })
    ));
    let mut stream = workbook(true, &[], &[vec![]]);
    put16(&mut stream, 4, 0x1002);
    assert!(matches!(
        parse(&stream),
        Err(PackageError::UnsupportedFormat { .. })
    ));
    let stream = workbook(true, &[], &[vec![]]);
    let limits = Limits {
        max_processing_millis: 0,
        ..Limits::default()
    };
    assert!(matches!(
        extract_bytes(compound(&stream), &limits),
        Err(PackageError::Limit(_))
    ));
}

#[test]
fn continued_biff_formula_strings_preserve_encoding_transitions_and_bytes() {
    let cache = [0, 0, 0, 0, 0, 0, 0xff, 0xff];
    let string = rec(0x0207, &[3, 0, 0, b'A']);
    let continuation = rec(0x003c, &[1, 0x00, 0xac, b'B', 0]);
    let stream = workbook(
        false,
        &[],
        &[vec![
            formula(false, 0, cache, &[0x1e, 1, 0]),
            string,
            continuation,
        ]],
    );
    let result = parse(&stream).unwrap();
    let saved_formula = result.sheets[0].cells[0].formula.as_ref().unwrap();
    assert_eq!(
        saved_formula.cache.value,
        Some(CellValue::String("A가B".into()))
    );
    assert_eq!(saved_formula.cache.freshness, CacheFreshness::Unknown);
    assert_eq!(
        saved_formula.attributes["binary_string_record_hex"],
        "03000041"
    );
    assert!(
        saved_formula
            .attributes
            .iter()
            .any(|(key, value)| key.starts_with("binary_string_continue_at_")
                && value == "0100ac4200")
    );

    for tail in [vec![], vec![1, 0], vec![1, 0, 0xac, b'B', 0, 9]] {
        malformed(&workbook(
            false,
            &[],
            &[vec![
                formula(false, 0, cache, &[0x1e, 1, 0]),
                rec(0x0207, &[3, 0, 0, b'A']),
                rec(0x003c, &tail),
            ]],
        ));
    }
    let unverified = workbook(
        true,
        &[],
        &[vec![
            formula(true, 0, cache, &[0x1e, 1, 0]),
            rec(0x0207, &[2, 0, 0, b'A', 0]),
            rec(0x003c, &[b'B', 0]),
        ]],
    );
    assert!(matches!(
        parse(&unverified),
        Err(PackageError::UnsupportedFormat { .. })
    ));
}

#[test]
fn data_tables_preserve_saved_results_and_link_exact_source_metadata() {
    use untack_core::model::{CoverageStatus, FormulaKind};
    for cell8 in [false, true] {
        let width = if cell8 { 4 } else { 2 };
        let row = |value: u32| {
            if cell8 {
                value.to_le_bytes().to_vec()
            } else {
                (value as u16).to_le_bytes().to_vec()
            }
        };
        let mut pointer = vec![2];
        pointer.extend(row(1));
        pointer.extend(1u16.to_le_bytes());
        let cell = |r: u32, value: f64| {
            let mut record = formula(cell8, r, value.to_le_bytes(), &pointer);
            put16(&mut record, 4 + width, 1);
            record
        };
        let mut metadata = row(1);
        metadata.extend(row(2));
        if cell8 {
            metadata.extend([1, 0, 1, 0]);
        } else {
            metadata.extend([1, 1]);
        }
        metadata.extend(8u16.to_le_bytes());
        metadata.extend(row(0));
        metadata.extend(0u16.to_le_bytes());
        metadata.extend(row(4));
        metadata.extend(3u16.to_le_bytes());
        let result = parse(&workbook(
            cell8,
            &[],
            &[vec![cell(1, 7.0), rec(0x236, &metadata), cell(2, 9.0)]],
        ))
        .unwrap();
        assert_eq!(result.sheets[0].cells.len(), 2);
        for (cell, expected) in result.sheets[0].cells.iter().zip([7.0f64, 9.0]) {
            let formula = cell.formula.as_ref().unwrap();
            assert_eq!(formula.kind, FormulaKind::DataTable);
            assert_eq!(formula.range.unwrap().to_string(), "B2:B3");
            assert!(formula.text.is_empty());
            assert!(formula.derived_expression.is_none());
            assert_eq!(formula.cache.value, Some(CellValue::Number(expected)));
            assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
            assert_eq!(
                formula.attributes["binary_tokens_hex"],
                hex::encode(&pointer)
            );
            assert_eq!(
                formula.attributes["binary_cache_hex"],
                hex::encode(expected.to_le_bytes())
            );
            assert_eq!(formula.attributes["binary_table_anchor"], "B2");
        }
        let anchor = result.sheets[0].cells[0].formula.as_ref().unwrap();
        assert_eq!(anchor.attributes["binary_table_row_input"], "A1");
        assert_eq!(anchor.attributes["binary_table_column_input"], "D5");
        assert_eq!(
            anchor.attributes["binary_formula_metadata_0x0236_hex"],
            hex::encode(metadata)
        );
        assert!(
            !result.sheets[0].cells[1]
                .formula
                .as_ref()
                .unwrap()
                .attributes
                .contains_key("binary_formula_metadata_0x0236_hex")
        );
        for feature in ["data_tables", "formula_metadata"] {
            assert_eq!(
                result
                    .coverage
                    .iter()
                    .find(|c| c.feature == feature)
                    .unwrap()
                    .status,
                CoverageStatus::Extracted
            );
        }
    }
}

#[test]
fn hyperlinks_preserve_locations_and_empty_ranges_without_creating_cells() {
    use untack_core::{address::CellAddress, model::CoverageStatus};
    for cell8 in [false, true] {
        let (row, col) = if cell8 {
            (70_000u32, 300u16)
        } else {
            (10u32, 2u16)
        };
        let mut payload = if cell8 {
            [row.to_le_bytes(), (row + 1).to_le_bytes()].concat()
        } else {
            [(row as u16).to_le_bytes(), (row as u16 + 1).to_le_bytes()].concat()
        };
        payload.extend(col.to_le_bytes());
        payload.extend((col + 1).to_le_bytes());
        payload.extend([
            0xd0, 0xc9, 0xea, 0x79, 0xf9, 0xba, 0xce, 0x11, 0x8c, 0x82, 0, 0xaa, 0, 0x4b, 0xa9,
            0x0b,
        ]);
        payload.extend(2u32.to_le_bytes());
        payload.extend(8u32.to_le_bytes());
        let location = "'한글'!$A$1";
        let units: Vec<_> = location.encode_utf16().chain([0]).collect();
        payload.extend((units.len() as u32).to_le_bytes());
        for unit in units {
            payload.extend(unit.to_le_bytes());
        }
        let result = parse(&workbook(
            cell8,
            &[],
            &[vec![number(cell8, 0, 0, 42.0), rec(0x01b8, &payload)]],
        ))
        .unwrap();
        let sheet = &result.sheets[0];
        assert_eq!(sheet.cells.len(), 1);
        assert_eq!(sheet.observed_bounds.unwrap().to_string(), "A1");
        assert_eq!(sheet.hyperlinks.len(), 1);
        let link = &sheet.hyperlinks[0];
        assert_eq!(
            link.range.start(),
            CellAddress::from_zero_based(row, col as u32).unwrap()
        );
        assert_eq!(
            link.range.end(),
            CellAddress::from_zero_based(row + 1, col as u32 + 1).unwrap()
        );
        assert_eq!(link.location.as_deref(), Some(location));
        assert!(link.target.is_none());
        assert!(
            sheet
                .diagnostics
                .iter()
                .any(|d| d.code == "legacy_hyperlink_source"
                    && d.part.as_deref() == Some("Workbook"))
        );
        assert_eq!(
            result
                .coverage
                .iter()
                .find(|c| c.feature == "hyperlinks")
                .unwrap()
                .status,
            CoverageStatus::Extracted
        );
    }
}

#[test]
fn local_sheet_references_distinguish_ranges_deleted_sheets_and_unresolved_endpoints() {
    for cell8 in [false, true] {
        let mut tokens = vec![0x3a, 0, 0];
        tokens.extend(vec![0; if cell8 { 6 } else { 4 }]);
        for (first, last, expected) in [
            (0u16, 2u16, Some("'S0:S2'!$A$1")),
            (2, 0, Some("'S2:S0'!$A$1")),
            (0, 3, None),
            (3, 0, None),
            (0xffff, 0xffff, Some("#REF!$A$1")),
            (0xffff, 0xfffe, None),
            (0, 0xffff, None),
            (0xffff, 0, None),
        ] {
            let mut xti = vec![1, 0, 0, 0];
            xti.extend(first.to_le_bytes());
            xti.extend(last.to_le_bytes());
            let globals = [rec(0x01ae, &[3, 0, 1, 4]), rec(0x0017, &xti)];
            let result = parse(&workbook(
                cell8,
                &globals,
                &[
                    vec![formula(cell8, 0, 19.0f64.to_le_bytes(), &tokens)],
                    vec![],
                    vec![],
                ],
            ))
            .unwrap();
            let formula = result.sheets[0].cells[0].formula.as_ref().unwrap();
            assert_eq!(formula.derived_expression_text(), expected);
            assert_eq!(formula.cache.value, Some(CellValue::Number(19.0)));
            assert!(result.external_references.is_empty());
        }
    }
}

#[test]
fn simple_save_zero_padding_keeps_original_offsets_and_requires_all_sheet_eofs() {
    let original = workbook(false, &[], &[vec![number(false, 0, 0, 42.0)]]);
    let expected = parse(&original).unwrap();
    for extra in [1, 2, 3, 1622] {
        let mut padded = original.clone();
        padded.resize(padded.len() + extra, 0);
        let result = parse(&padded).unwrap();
        assert_eq!(result.sheets[0].cells, expected.sheets[0].cells);
        let mut missing_eof = original[..original.len() - 4].to_vec();
        missing_eof.resize(missing_eof.len() + extra, 0);
        assert!(parse(&missing_eof).is_err());
    }
    let mut missing_sheet = original.clone();
    // Point the only BOUNDSHEET into padding instead of a real sheet BOF.
    let boundsheet = 20usize;
    put32(&mut missing_sheet, boundsheet + 4, original.len() as u32);
    missing_sheet.resize(original.len() + 32, 0);
    assert!(parse(&missing_sheet).is_err());
    let mut unfinished_nested = workbook(false, &[], &[vec![bof(0x0600, 0x0020)]]);
    unfinished_nested.resize(unfinished_nested.len() + 3, 0);
    assert!(parse(&unfinished_nested).is_err());
}

#[test]
fn native_memory_formulas_keep_saved_results_raw_bytes_and_searchable_derivations() {
    use sha2::{Digest, Sha256};
    use untack_core::query::{FindRequest, QueryOptions, find};
    let tokens = hex::decode("26ffffffff0f002400000100000124ffff0f00ff3f11").unwrap();
    let extra = [1u32.to_le_bytes().to_vec(), vec![0xff; 16]].concat();
    let mut record = formula(true, 0, 123.0f64.to_le_bytes(), &tokens);
    record.extend(&extra);
    let size = (record.len() - 4) as u16;
    put16(&mut record, 2, size);
    let bytes = compound(&workbook(
        true,
        &[],
        &[vec![record, number(true, 1, 0, 7.0)]],
    ));
    let book = extract_bytes(bytes.clone(), &Limits::default()).unwrap();
    assert_eq!(
        book.source.sha256.to_string(),
        hex::encode(Sha256::digest(&bytes))
    );
    assert_eq!(book.sheets[0].cells.len(), 2);
    let formula = book.sheets[0].cells[0].formula.as_ref().unwrap();
    assert!(formula.text.is_empty());
    assert_eq!(
        formula.derived_expression_text(),
        Some("$IW$65537:$XFD$1048576")
    );
    assert_eq!(formula.cache.value, Some(CellValue::Number(123.0)));
    assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
    assert_eq!(formula.attributes["binary_tokens_hex"], hex::encode(tokens));
    assert_eq!(formula.attributes["binary_extra_hex"], hex::encode(extra));
    assert_eq!(formula.attributes["binary_formula_extra_bytes_used"], "20");
    assert!(!formula.attributes.contains_key("expression_decode_error"));
    let saved = untack_core::export::markdown(&book, None, &Limits::default()).unwrap();
    assert!(saved.contains("123"));
    assert!(!saved.contains("IW"));
    for include_formulas in [false, true] {
        let page = find(
            &book,
            &FindRequest {
                options: QueryOptions::default(),
                query: "$IW$65537".into(),
                sheet: None,
                case_sensitive: true,
                include_formulas,
                context_radius: 0,
            },
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(page.items.len(), usize::from(include_formulas));
    }
    for limits in [
        Limits {
            max_processing_millis: 0,
            ..Limits::default()
        },
        Limits {
            max_decoded_text_bytes: 50,
            ..Limits::default()
        },
    ] {
        assert!(matches!(
            extract_bytes(bytes.clone(), &limits),
            Err(PackageError::Limit(_))
        ));
    }
}

#[test]
fn malformed_native_memory_cache_retains_formula_and_saved_value_without_a_derivation() {
    let tokens = hex::decode("26000000000f00240000000000002401000000010011").unwrap();
    for extra in [vec![], vec![0; 3], vec![255; 4], vec![1, 0, 0, 0, 0, 0]] {
        let mut record = formula(true, 0, 42.0f64.to_le_bytes(), &tokens);
        record.extend(&extra);
        let size = (record.len() - 4) as u16;
        put16(&mut record, 2, size);
        let book = parse(&workbook(true, &[], &[vec![record]])).unwrap();
        let formula = book.sheets[0].cells[0].formula.as_ref().unwrap();
        assert!(formula.derived_expression.is_none());
        assert_eq!(formula.cache.value, Some(CellValue::Number(42.0)));
        assert_eq!(
            formula.attributes["binary_tokens_hex"],
            hex::encode(&tokens)
        );
        assert!(formula.attributes.contains_key("expression_decode_error"));
        if !extra.is_empty() {
            assert_eq!(formula.attributes["binary_extra_hex"], hex::encode(extra));
        }
    }
}

#[test]
fn legacy_function_names_are_searchable_without_changing_saved_results() {
    use sha2::{Digest, Sha256};
    use untack_core::query::{FindRequest, QueryOptions, find};
    for cell8 in [false, true] {
        let pivot = hex::decode("1e07001e090042026601").unwrap();
        let name_tokens = hex::decode("1e3f006201b900").unwrap();
        let invalid = hex::decode("1e010042016601").unwrap();
        let bytes = compound(&workbook(
            cell8,
            &[defined_name_record("CellInfo", &name_tokens, cell8)],
            &[vec![
                formula(cell8, 0, 123.0f64.to_le_bytes(), &pivot),
                formula(cell8, 1, 456.0f64.to_le_bytes(), &invalid),
            ]],
        ));
        let book = extract_bytes(bytes.clone(), &Limits::default()).unwrap();
        assert_eq!(
            book.source.sha256.to_string(),
            hex::encode(Sha256::digest(&bytes))
        );
        let first = book.sheets[0].cells[0].formula.as_ref().unwrap();
        assert!(first.text.is_empty());
        assert_eq!(first.derived_expression_text(), Some("GETPIVOTDATA(7,9)"));
        assert_eq!(first.cache.value, Some(CellValue::Number(123.0)));
        assert_eq!(first.cache.freshness, CacheFreshness::Unknown);
        assert_eq!(first.attributes["binary_tokens_hex"], hex::encode(&pivot));
        assert!(!first.attributes.contains_key("expression_decode_error"));
        let second = book.sheets[0].cells[1].formula.as_ref().unwrap();
        assert!(second.derived_expression.is_none());
        assert_eq!(second.cache.value, Some(CellValue::Number(456.0)));
        assert_eq!(
            second.attributes["binary_tokens_hex"],
            hex::encode(&invalid)
        );
        assert_eq!(
            second.attributes["expression_decode_error"],
            "invalid argument count for GETPIVOTDATA"
        );
        let name = &book.defined_names[0];
        assert!(name.definition.is_empty());
        assert!(name.resolved_ranges.is_empty());
        assert_eq!(
            name.attributes["binary_tokens_hex"],
            hex::encode(name_tokens)
        );
        assert_eq!(name.attributes["derived_expression"], "GET.CELL(63)");
        assert_eq!(
            name.attributes["expression_origin"],
            "legacy_postfix_token_decode"
        );
        let saved = untack_core::export::markdown(&book, None, &Limits::default()).unwrap();
        assert!(saved.contains("123") && saved.contains("456"));
        assert!(!saved.contains("GETPIVOTDATA"));
        for include_formulas in [false, true] {
            let page = find(
                &book,
                &FindRequest {
                    options: QueryOptions::default(),
                    query: "GETPIVOTDATA".into(),
                    sheet: None,
                    case_sensitive: true,
                    include_formulas,
                    context_radius: 0,
                },
                &Limits::default(),
            )
            .unwrap();
            assert_eq!(page.items.len(), usize::from(include_formulas));
        }
    }
}

#[test]
fn natural_language_ranges_keep_source_caches_and_become_searchable() {
    use sha2::{Digest, Sha256};
    use untack_core::query::{FindRequest, QueryOptions, find};
    let tokens = hex::decode("491500180a00000c8025010003000c000c002403000c000f").unwrap();
    let malformed = hex::decode("180a00000c802401000c00").unwrap();
    let bytes = compound(&workbook(
        false,
        &[],
        &[vec![
            formula(false, 0, 123.0f64.to_le_bytes(), &tokens),
            formula(false, 1, 456.0f64.to_le_bytes(), &malformed),
        ]],
    ));
    let book = extract_bytes(bytes.clone(), &Limits::default()).unwrap();
    assert_eq!(
        book.source.sha256.to_string(),
        hex::encode(Sha256::digest(&bytes))
    );
    let first = book.sheets[0].cells[0].formula.as_ref().unwrap();
    assert!(first.text.is_empty());
    assert_eq!(first.derived_expression_text(), Some("$M$2:$M$4 $M$4"));
    assert_eq!(first.cache.value, Some(CellValue::Number(123.0)));
    assert_eq!(first.cache.freshness, CacheFreshness::Unknown);
    assert_eq!(first.attributes["binary_tokens_hex"], hex::encode(&tokens));
    assert!(!first.attributes.contains_key("expression_decode_error"));
    let second = book.sheets[0].cells[1].formula.as_ref().unwrap();
    assert!(second.derived_expression.is_none());
    assert_eq!(second.cache.value, Some(CellValue::Number(456.0)));
    assert_eq!(
        second.attributes["binary_tokens_hex"],
        hex::encode(&malformed)
    );
    assert!(second.attributes.contains_key("expression_decode_error"));
    let saved = untack_core::export::markdown(&book, None, &Limits::default()).unwrap();
    assert!(saved.contains("123") && saved.contains("456"));
    assert!(!saved.contains("$M$"));
    for include_formulas in [false, true] {
        let page = find(
            &book,
            &FindRequest {
                query: "$M$2:$M$4".into(),
                context_radius: 0,
                options: QueryOptions::default(),
                include_formulas,
                sheet: None,
                case_sensitive: true,
            },
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(page.items.len(), usize::from(include_formulas));
    }
}

#[test]
fn encoded_network_roots_reconstruct_names_and_cells_without_changing_caches() {
    use sha2::{Digest, Sha256};
    use untack_core::query::{FindRequest, QueryOptions, find};
    for cell8 in [false, true] {
        for valid in [false, true] {
            let encoded = if valid {
                "\u{1}\u{3}\u{3}server\u{3}share\u{3}資料's.xls"
            } else {
                "\u{1}\u{3}\u{3}server\u{3}\u{3}資料's.xls"
            };
            let mut linked = 1u16.to_le_bytes().to_vec();
            linked.extend(text(encoded, cell8, false));
            linked.extend(text("O'Brien", cell8, false));
            let mut area = vec![0x3b, 0, 0]; // XTI 0, absolute A1:B2.
            if cell8 {
                area.extend(0u32.to_le_bytes());
                area.extend(1u32.to_le_bytes());
            } else {
                area.extend(0u16.to_le_bytes());
                area.extend(1u16.to_le_bytes());
            }
            area.extend([0, 0, 1, 0]);
            let bytes = compound(&workbook(
                cell8,
                &[
                    rec(0x1ae, &linked),
                    rec(0x17, &[1, 0, 0, 0, 0, 0, 0, 0]),
                    defined_name_record("LinkedRange", &area, cell8),
                ],
                &[vec![formula(cell8, 0, 123f64.to_le_bytes(), &area)]],
            ));
            let book = extract_bytes(bytes.clone(), &Limits::default()).unwrap();
            assert_eq!(
                book.source.sha256.to_string(),
                hex::encode(Sha256::digest(&bytes))
            );
            let expected = valid.then_some("'\\\\server\\share\\[資料''s.xls]O''Brien'!$A$1:$B$2");
            assert_eq!(
                book.external_references[0].target.as_deref(),
                valid.then_some("\\\\server\\share\\資料's.xls")
            );
            let formula = book.sheets[0].cells[0].formula.as_ref().unwrap();
            assert!(formula.text.is_empty());
            assert_eq!(formula.derived_expression_text(), expected);
            assert_eq!(formula.attributes["binary_tokens_hex"], hex::encode(&area));
            assert_eq!(formula.cache.value, Some(CellValue::Number(123.0)));
            assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
            let name = &book.defined_names[0];
            assert!(name.definition.is_empty() && name.resolved_ranges.is_empty());
            assert_eq!(
                name.attributes
                    .get("derived_expression")
                    .map(String::as_str),
                expected
            );
            assert_eq!(name.attributes["binary_tokens_hex"], hex::encode(&area));
            assert_eq!(
                name.attributes.contains_key("expression_decode_error"),
                !valid
            );
            for include_formulas in [false, true] {
                let page = find(
                    &book,
                    &FindRequest {
                        options: QueryOptions::default(),
                        query: "server".into(),
                        sheet: None,
                        case_sensitive: true,
                        include_formulas,
                        context_radius: 0,
                    },
                    &Limits::default(),
                )
                .unwrap();
                assert_eq!(page.items.len(), usize::from(valid && include_formulas));
            }
            let saved = untack_core::export::markdown(&book, None, &Limits::default()).unwrap();
            assert!(saved.contains("123") && !saved.contains("server"));
        }
    }
}

#[test]
fn virtual_workbooks_bind_names_and_sheet_ranges_without_inventing_directories() {
    use sha2::{Digest, Sha256};
    use untack_core::model::{ExternalPathBase, ExternalReference};
    use untack_core::query::{FindRequest, InspectRequest, QueryOptions, find, inspect};
    for (marker, base) in [
        ('\u{6}', ExternalPathBase::Startup),
        ('\u{7}', ExternalPathBase::AlternateStartup),
        ('\u{8}', ExternalPathBase::Library),
    ] {
        let mut linked = 2u16.to_le_bytes().to_vec();
        linked.extend(text(
            &format!("\u{1}{marker}Analyse\u{3}Addon.xla"),
            false,
            false,
        ));
        linked.extend(text("O'Brien", false, false));
        linked.extend(text("Other", false, false));
        let mut name = vec![0; 6];
        name.extend(text("Rate", false, true));
        name.extend([0, 0]);
        let global_name = rec(0x23, &name);
        name[2] = 1;
        let mut xti = 3u16.to_le_bytes().to_vec();
        for (first, last) in [(0xfffeu16, 0xfffeu16), (0, 0), (0, 1)] {
            xti.extend(3u16.to_le_bytes());
            xti.extend(first.to_le_bytes());
            xti.extend(last.to_le_bytes());
        }
        let cases = [
            ("390000010000001e02004202ff00", "[2]!Rate(2)"),
            ("39000002000000", "'[2]O''Brien'!Rate"),
            ("3a010000000000", "'[2]O''Brien'!$A$1"),
            ("3b02000000010000000100", "'[2]O''Brien:Other'!$A$1:$B$2"),
        ];
        let cells: Vec<_> = cases
            .iter()
            .enumerate()
            .map(|(i, (tokens, _))| {
                formula(
                    false,
                    i as u32,
                    123f64.to_le_bytes(),
                    &hex::decode(tokens).unwrap(),
                )
            })
            .collect();
        let bytes = compound(&workbook(
            false,
            &[
                rec(0x1ae, &[1, 0, 1, 4]),          // self: no exported link
                rec(0x1ae, &[0, 0, 1, 0x3a]),       // add-in: no exported link
                rec(0x1ae, &[0, 0, 1, 0, 0, b'x']), // exported link 1
                rec(0x1ae, &linked),
                global_name,
                rec(0x23, &name),
                rec(0x17, &xti),
            ],
            &[cells],
        ));
        let book = extract_bytes(bytes.clone(), &Limits::default()).unwrap();
        assert_eq!(
            book.source.sha256.to_string(),
            hex::encode(Sha256::digest(&bytes))
        );
        assert_eq!(book.external_references.len(), 2);
        let link = &book.external_references[1];
        assert!(link.target.is_none());
        assert_eq!(link.relationship_id.as_deref(), Some("legacy-supbook-3"));
        assert_eq!(link.formula_index, Some(2));
        let path = link.virtual_path.as_ref().unwrap();
        assert_eq!(path.base, base);
        assert_eq!(path.relative_path, "Analyse\\Addon.xla");
        for (cell, (tokens, expected)) in book.sheets[0].cells.iter().zip(cases) {
            let formula = cell.formula.as_ref().unwrap();
            assert_eq!(formula.derived_expression_text(), Some(expected));
            assert!(formula.text.is_empty());
            assert_eq!(formula.cache.value, Some(CellValue::Number(123.0)));
            assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
            assert_eq!(formula.attributes["binary_tokens_hex"], tokens);
        }
        let metadata = serde_json::to_value(
            inspect(&book, &InspectRequest::default(), &Limits::default()).unwrap(),
        )
        .unwrap();
        assert!(
            metadata["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["kind"] == "external_reference"
                    && item["data"]["formula_index"] == 2
                    && item["data"]["virtual_path"]["relative_path"] == "Analyse\\Addon.xla")
        );
        for include_formulas in [false, true] {
            let page = find(
                &book,
                &FindRequest {
                    query: "[2]!Rate".into(),
                    sheet: None,
                    include_formulas,
                    case_sensitive: true,
                    context_radius: 0,
                    options: QueryOptions::default(),
                },
                &Limits::default(),
            )
            .unwrap();
            assert_eq!(page.items.len(), usize::from(include_formulas));
        }
        // Older serialized evidence remains readable without inferring an identity.
        let old: ExternalReference = serde_json::from_value(serde_json::json!({
            "relationship_id": "legacy-supbook-3", "target": null, "part": "Workbook"
        }))
        .unwrap();
        assert!(old.formula_index.is_none() && old.virtual_path.is_none());
    }
}

#[test]
fn invalid_virtual_paths_and_external_name_indexes_keep_raw_tokens_and_caches() {
    for (path, scope, ordinal, flags) in [
        ("\u{1}\u{6}", 0, 1, 0),
        ("\u{1}\u{8}dir\u{3}\u{3}x.xla", 0, 1, 0),
        ("\u{1}\u{7}[x.xla]S", 0, 1, 0),
        ("\u{6}x.xla", 0, 1, 0),
        ("\u{1}\u{8}x.xla", 2, 1, 0),
        ("\u{1}\u{8}x.xla", 0, 0, 0),
        ("\u{1}\u{8}x.xla", 0, 2, 0),
        ("\u{1}\u{8}x.xla", 0, 1, 8),
    ] {
        let mut book = vec![1, 0];
        book.extend(text(path, false, false));
        book.extend(text("S", false, false));
        let mut name = vec![flags, 0, scope, 0, 0, 0];
        name.extend(text("Rate", false, true));
        name.extend([0, 0]);
        let tokens = [0x39, 0, 0, ordinal, 0, 0, 0];
        let result = parse(&workbook(
            false,
            &[
                rec(0x1ae, &book),
                rec(0x23, &name),
                rec(0x17, &[1, 0, 0, 0, 0xfe, 0xff, 0xfe, 0xff]),
            ],
            &[vec![formula(false, 0, 123f64.to_le_bytes(), &tokens)]],
        ))
        .unwrap();
        let formula = result.sheets[0].cells[0].formula.as_ref().unwrap();
        assert!(
            formula.derived_expression.is_none(),
            "{path:?}, {scope}, {ordinal}, {flags}"
        );
        assert_eq!(formula.cache.value, Some(CellValue::Number(123.0)));
        assert_eq!(formula.attributes["binary_tokens_hex"], hex::encode(tokens));
        assert!(formula.attributes.contains_key("expression_decode_error"));
        assert!(result.external_references[0].target.is_none());
    }
}

#[test]
fn memory_unions_of_broken_references_preserve_caches_and_are_searchable() {
    use sha2::{Digest, Sha256};
    use untack_core::query::{FindRequest, QueryOptions, find};
    for cell8 in [false, true] {
        let mut error = vec![0x2a];
        error.extend(vec![0xff; if cell8 { 6 } else { 4 }]);
        let body = [error.clone(), error.clone(), vec![0x10]].concat();
        let mut tokens = vec![0x29];
        tokens.extend((body.len() as u16).to_le_bytes());
        tokens.extend(body);
        let scalar_body = [error, vec![0x1c, 0x17, 0x10]].concat();
        let mut scalar = vec![0x29];
        scalar.extend((scalar_body.len() as u16).to_le_bytes());
        scalar.extend(scalar_body);
        let bytes = compound(&workbook(
            cell8,
            &[],
            &[vec![
                formula(cell8, 0, 123f64.to_le_bytes(), &tokens),
                formula(cell8, 1, 456f64.to_le_bytes(), &scalar),
            ]],
        ));
        let book = extract_bytes(bytes.clone(), &Limits::default()).unwrap();
        assert_eq!(
            book.source.sha256.to_string(),
            hex::encode(Sha256::digest(&bytes))
        );
        for (i, expected) in [Some("#REF!,#REF!"), None].into_iter().enumerate() {
            let formula = book.sheets[0].cells[i].formula.as_ref().unwrap();
            assert_eq!(formula.derived_expression_text(), expected);
            assert!(formula.text.is_empty());
            assert_eq!(
                formula.cache.value,
                Some(CellValue::Number(if i == 0 { 123.0 } else { 456.0 }))
            );
            assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
            assert_eq!(
                formula.attributes["binary_tokens_hex"],
                hex::encode(if i == 0 { &tokens } else { &scalar })
            );
        }
        let output = untack_core::export::markdown(&book, None, &Limits::default()).unwrap();
        assert!(output.contains("123") && output.contains("456") && !output.contains("#REF!"));
        for include_formulas in [false, true] {
            let page = find(
                &book,
                &FindRequest {
                    query: "#REF!".into(),
                    sheet: None,
                    context_radius: 0,
                    include_formulas,
                    case_sensitive: true,
                    options: QueryOptions::default(),
                },
                &Limits::default(),
            )
            .unwrap();
            assert_eq!(page.items.len(), usize::from(include_formulas));
        }
    }
}

#[test]
fn decorative_records_are_ignored_while_drawings_report_unsupported() {
    for cell8 in [false, true] {
        let globals = [
            rec(0x0031, &[]),
            rec(0x088d, &[]),
            rec(0x088e, &[]),
            rec(0x088f, &[]),
            rec(0xb00c, &[]),
        ];
        let sheet = [
            0x0890, 0x088d, 0x00ec, 0x01b0, 0x01b1, 0x0879, 0x087a, 0x087b,
        ]
        .map(|id| rec(id, &[]))
        .to_vec();
        let result = parse(&workbook(cell8, &globals, &[sheet])).unwrap();
        assert!(result.sheets[0].cells.is_empty());
        for feature in [
            "differential_formatting",
            "table_styles",
            "conditional_formatting",
        ] {
            assert!(!result.coverage.iter().any(|c| c.feature == feature));
        }
        let drawing = result
            .coverage
            .iter()
            .find(|c| c.feature == "drawings")
            .unwrap();
        assert_eq!(
            drawing.status,
            untack_core::model::CoverageStatus::PresentButUnsupported
        );
        assert_eq!(drawing.parts, ["Workbook"]);
    }
}
