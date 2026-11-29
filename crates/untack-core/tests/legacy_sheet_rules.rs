//! Authored BIFF8 records exercise the public parser, sparse rule targets and
//! exact original record evidence. No office application executes the formulas.
use untack_core::{extract::extract_bytes, limits::Limits, model::Workbook, package::PackageError};

fn record(id: u16, data: &[u8]) -> Vec<u8> {
    let mut out = id.to_le_bytes().to_vec();
    out.extend((data.len() as u16).to_le_bytes());
    out.extend(data);
    out
}
fn bof(version: u16, kind: u16) -> Vec<u8> {
    let mut data = vec![0; 16];
    data[0..2].copy_from_slice(&version.to_le_bytes());
    data[2..4].copy_from_slice(&kind.to_le_bytes());
    record(0x0809, &data)
}
fn workbook(version: u16, records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = bof(version, 5);
    let pointer = out.len() + 4;
    let mut sheet_name = vec![0, 0, 0, 0, 0, 0, 1, 0, b'S'];
    if version == 0x1001 {
        sheet_name.push(0);
    }
    out.extend(record(0x0085, &sheet_name));
    out.extend(record(0x000a, &[]));
    let offset = out.len() as u32;
    out[pointer..pointer + 4].copy_from_slice(&offset.to_le_bytes());
    out.extend(bof(version, 0x10));
    for r in records {
        out.extend(r);
    }
    out.extend(record(0x000a, &[]));
    out
}
fn range(first_row: u16, last_row: u16, first_col: u16, last_col: u16) -> Vec<u8> {
    [first_row, last_row, first_col, last_col]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect()
}
fn dval(count: u32) -> Vec<u8> {
    let mut data = 1u16.to_le_bytes().to_vec();
    data.extend(12u32.to_le_bytes());
    data.extend(34u32.to_le_bytes());
    data.extend((-1i32).to_le_bytes());
    data.extend(count.to_le_bytes());
    record(0x01b2, &data)
}
fn text(value: &str) -> Vec<u8> {
    let units: Vec<_> = value.encode_utf16().collect();
    let mut out = (units.len() as u16).to_le_bytes().to_vec();
    out.push(1);
    for u in units {
        out.extend(u.to_le_bytes());
    }
    out
}
fn dv(kind: u32, first_formula: &[u8], second_formula: &[u8]) -> Vec<u8> {
    let flags = kind | 0x10 | 0x100 | 0x200 | (9 << 10) | 0x40000 | 0x80000 | (4 << 20);
    let mut data = flags.to_le_bytes().to_vec();
    for value in ["입력", "警告", "\0", ""] {
        data.extend(text(value));
    }
    for tokens in [first_formula, second_formula] {
        data.extend((tokens.len() as u16).to_le_bytes());
        data.extend(0xabcd_u16.to_le_bytes());
        data.extend(tokens);
    }
    data.extend(1u16.to_le_bytes());
    data.extend(range(99, 65535, 255, 255));
    record(0x01be, &data)
}
fn parse(records: &[Vec<u8>]) -> Result<Workbook, PackageError> {
    extract_bytes(workbook(0x0600, records), &Limits::default())
}

#[test]
fn validation_has_flags_unicode_empty_strings_and_sparse_full_grid_target() {
    let original = dv(1, &[0x1e, 5, 0], &[]);
    let document = parse(&[dval(1), original.clone()]).unwrap();
    let sheet = &document.sheets[0];
    assert!(sheet.cells.is_empty());
    let set = sheet.data_validations.as_ref().unwrap();
    assert_eq!(set.declared_count, Some(1));
    assert_eq!(set.x_window, Some(12));
    assert_eq!(set.y_window, Some(34));
    // fWnClosed is not OOXML disablePrompts.
    assert_eq!(set.disable_prompts, None);
    let rule = &set.rules[0];
    assert_eq!(rule.references.ranges[0].to_string(), "IV100:IV65536");
    assert_eq!(rule.validation_type.as_deref(), Some("whole"));
    assert_eq!(rule.operator.as_deref(), Some("greaterThan"));
    assert_eq!(rule.error_style.as_deref(), Some("warning"));
    assert_eq!(rule.ime_mode.as_deref(), Some("fullHangul"));
    assert_eq!(rule.allow_blank, Some(true));
    assert_eq!(rule.show_drop_down, None); // ignored for non-list types.
    assert_eq!(rule.show_input_message, Some(true));
    assert_eq!(rule.show_error_message, Some(true));
    assert_eq!(rule.prompt_title.as_deref(), Some("입력"));
    assert_eq!(rule.error_title.as_deref(), Some("警告"));
    assert_eq!(rule.prompt.as_deref(), Some("\0"));
    assert_eq!(rule.error.as_deref(), Some(""));
    assert_eq!(rule.formula1, None);
    assert_eq!(
        rule.binary_formula1.as_ref().unwrap().token_bytes_hex,
        "1e0500"
    );
    assert_eq!(rule.binary_formula2.as_ref().unwrap().token_bytes_hex, "");
    assert_eq!(
        rule.binary_source.as_ref().unwrap().raw_hex,
        hex::encode(original)
    );
}

#[test]
fn explicit_list_tokens_and_unknown_formula_are_preserved_without_execution() {
    let tokens = [0x17, 3, 0, b'a', 0, b'b']; // stored NUL-separated list string.
    let mut list = dv(3, &tokens, &[]);
    let mut flags = u32::from_le_bytes(list[4..8].try_into().unwrap());
    flags |= 0x80;
    list[4..8].copy_from_slice(&flags.to_le_bytes());
    let document = parse(&[dval(2), list, dv(7, &[0xff], &[])]).unwrap();
    let rules = &document.sheets[0].data_validations.as_ref().unwrap().rules;
    assert_eq!(rules[0].operator, None);
    assert_eq!(rules[0].attributes["biff_string_list_formula"], "true");
    assert_eq!(rules[0].show_drop_down, Some(true));
    assert_eq!(
        rules[0].binary_formula1.as_ref().unwrap().token_bytes_hex,
        hex::encode(tokens)
    );
    assert_eq!(
        rules[1].binary_formula1.as_ref().unwrap().token_bytes_hex,
        "ff"
    );
    assert_eq!(
        rules[1].binary_formula1.as_ref().unwrap().decoded_formula,
        None
    );
}

#[test]
fn truncated_mismatched_and_orphan_rule_records_fail_closed() {
    for records in [
        vec![dval(2), dv(1, &[], &[])],
        vec![dv(1, &[], &[])],
        vec![dval(0), dval(0)],
    ] {
        assert!(matches!(
            parse(&records),
            Err(PackageError::MalformedPackage(_))
        ));
    }
    let full = dv(1, &[0x1e, 1, 0], &[]);
    for cut in 0..full.len() - 4 {
        assert!(
            parse(&[dval(1), record(0x01be, &full[4..4 + cut])]).is_err(),
            "Dv cut {cut}"
        );
    }
}

#[test]
fn cell8_validation_rows_unicode_and_token_widths_are_distinct_from_biff8() {
    use std::io::{Cursor, Write};
    let native_range = |row: u32, col: u16| {
        let mut data = row.to_le_bytes().to_vec();
        data.extend(row.to_le_bytes());
        data.extend(col.to_le_bytes());
        data.extend(col.to_le_bytes());
        data
    };
    let mut validation = 0x004c0101u32.to_le_bytes().to_vec();
    for value in ["입력", "오류", "설명", ""] {
        let units: Vec<_> = value.encode_utf16().collect();
        validation.extend((units.len() as u16).to_le_bytes());
        validation.push(0);
        for unit in units {
            validation.extend(unit.to_le_bytes());
        }
    }
    validation.extend([3, 0, 0, 0, 0x1e, 5, 0, 0, 0, 0, 0]);
    validation.extend([1, 0]);
    validation.extend(native_range(90_000, 500));
    let stream = workbook(0x1001, &[dval(1), record(0x01be, &validation)]);
    let mut container = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    container
        .create_stream("/Workbook")
        .unwrap()
        .write_all(&stream)
        .unwrap();
    let document = extract_bytes(container.into_inner().into_inner(), &Limits::default()).unwrap();
    let sheet = &document.sheets[0];
    let rule = &sheet.data_validations.as_ref().unwrap().rules[0];
    assert_eq!(rule.prompt_title.as_deref(), Some("입력"));
    assert_eq!(rule.references.ranges[0].start().row(), 90_001);
    assert_eq!(rule.references.ranges[0].start().column(), 501);
    assert_eq!(
        rule.binary_formula1.as_ref().unwrap().token_bytes_hex,
        "1e0500"
    );
}
