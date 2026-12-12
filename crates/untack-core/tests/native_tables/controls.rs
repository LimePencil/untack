//! Inert attribute/control text, validated on saved boundaries and stack floors.
use super::*;

fn integer(value: u16) -> Vec<u8> {
    [vec![0x1e], value.to_le_bytes().to_vec()].concat()
}

fn table(tokens: &[u8], extra: &[u8]) -> Vec<u8> {
    let mut payload = column();
    payload.truncate(payload.len() - 5);
    payload.push(3);
    for flags in [0xa5, 0] {
        payload.push(flags);
        payload.extend((tokens.len() as u16).to_le_bytes());
        payload.extend(tokens);
        payload.extend(extra);
    }
    record(0xb00b, &payload)
}

fn expression(book: &Workbook) -> Option<&str> {
    book.native_table_records[0]
        .formula_evidence
        .as_ref()
        .unwrap()
        .sections
        .first()?
        .token_expression
        .as_ref()
        .map(|e| e.value.as_str())
}

fn region(id: u16, class: u8, selector: &[u8], branches: &[Vec<u8>]) -> Vec<u8> {
    let mut tokens = selector.to_vec();
    let start = tokens.len();
    let choose = id == 100;
    tokens.extend([0x19, if choose { 4 } else { 2 }, 0, 0]);
    if choose {
        tokens[start + 2..start + 4].copy_from_slice(&(branches.len() as u16).to_le_bytes());
        tokens.extend(((branches.len() + 1) as u16 * 2).to_le_bytes());
        tokens.resize(tokens.len() + branches.len() * 2, 0);
    }
    let mut skips = Vec::new();
    for branch in branches {
        tokens.extend(branch);
        skips.push(tokens.len());
        tokens.extend([0x19, 8, 0, 0]);
    }
    let terminal = tokens.len();
    tokens.extend([class, branches.len() as u8 + 1]);
    tokens.extend(id.to_le_bytes());
    for (index, skip) in skips.into_iter().enumerate() {
        tokens[skip + 2..skip + 4].copy_from_slice(&((terminal - skip - 1) as u16).to_le_bytes());
        if choose || index == 0 {
            let at = if choose {
                start + 6 + index * 2
            } else {
                start + 2
            };
            tokens[at..at + 2].copy_from_slice(&((skip - start) as u16).to_le_bytes());
        }
    }
    tokens
}

fn string(chars: usize, flags: u8, extension: usize) -> Vec<u8> {
    let mut token = vec![0x17];
    token.extend((chars as u16).to_le_bytes());
    token.push(flags);
    if flags & 8 != 0 {
        token.extend(1u16.to_le_bytes());
    }
    if flags & 4 != 0 {
        token.extend((extension as u32).to_le_bytes());
    }
    let unit: &[u8] = if flags & 1 != 0 { b"x\0" } else { b"x" };
    for _ in 0..chars {
        token.extend_from_slice(unit);
    }
    if flags & 8 != 0 {
        token.extend([0x19, 2, 0x19, 8]);
    }
    if flags & 4 != 0 {
        token.resize(token.len() + extension, 0x19);
    }
    token
}

#[test]
fn table_noncontrol_attributes_preserve_text_without_recreating_spacing() {
    for attr in [1, 0x10, 0x20, 0x21, 0x40, 0x41] {
        for data in [0u16, 1, 6, 0xff06, 0xffff] {
            let tokens = [integer(7), vec![0x19, attr], data.to_le_bytes().to_vec()].concat();
            let book = parse(workbook(0x1001, &[table(&tokens, &[])], &[]));
            let expected = if matches!(attr, 0x40 | 0x41) && data as u8 > 6 {
                None
            } else if attr == 0x10 {
                Some("SUM(7)")
            } else {
                Some("7")
            };
            assert_eq!(expression(&book), expected);
        }
    }
    for attr in [0, 3, 5, 6, 9, 0x12, 0x14, 0x18, 0x80, 0xff] {
        let tokens = [integer(7), vec![0x19, attr, 0, 0]].concat();
        assert!(expression(&parse(workbook(0x1001, &[table(&tokens, &[])], &[]))).is_none());
    }
}

#[test]
fn table_if_choose_controls_preserve_branches_missing_arguments_and_raw_evidence() {
    for class in [0x22, 0x42, 0x62] {
        for (id, branches) in [(1, 1), (1, 2), (100, 1), (100, 2), (100, 29)] {
            let operands: Vec<_> = (0..branches).map(|_| integer(2)).collect();
            let tokens = region(id, class, &integer(1), &operands);
            let source = table(&tokens, &[]);
            let bytes = workbook(0x1001, std::slice::from_ref(&source), &[]);
            let hash = hex::encode(Sha256::digest(&bytes));
            let book = parse(bytes);
            let expected = format!(
                "{}(1{})",
                if id == 1 { "IF" } else { "CHOOSE" },
                ",2".repeat(branches)
            );
            assert_eq!(expression(&book), Some(expected.as_str()));
            assert_eq!(book.source.sha256.to_string(), hash);
            assert_eq!(
                book.native_table_records[0].source.raw_hex,
                hex::encode(source)
            );
            for section in &book.native_table_records[0]
                .formula_evidence
                .as_ref()
                .unwrap()
                .sections
            {
                assert_eq!(section.tokens_hex, hex::encode(&tokens));
                assert_eq!(section.token_expression.as_ref().unwrap().value, expected);
                assert_eq!(
                    section.token_expression.as_ref().unwrap().method,
                    "cell8_unbound_a1_tokens_v18"
                );
            }
            assert!(book.sheets[0].cells.is_empty());
        }
    }
    let nested = region(
        100,
        0x42,
        &integer(1),
        &[vec![0x16], vec![0x2a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]],
    );
    let tokens = region(1, 0x42, &[0x1d, 1], &[nested, vec![0x2c, 4, 0, 0, 0, 2, 0]]);
    assert_eq!(
        expression(&parse(workbook(0x1001, &[table(&tokens, &[])], &[]))),
        Some("IF(TRUE,CHOOSE(1,,#REF!),$C$5)")
    );
    for flags in [0, 1, 8, 9, 4, 5, 12, 13] {
        let tokens = region(1, 0x42, &string(2, flags, 7), &[string(3, flags, 11)]);
        assert_eq!(
            expression(&parse(workbook(0x1001, &[table(&tokens, &[])], &[]))),
            Some("IF(\"xx\",\"xxx\")")
        );
    }
}

#[test]
fn malformed_table_controls_cannot_borrow_selectors_or_restore_eligibility() {
    let valid = region(1, 0x42, &integer(1), &[integer(2), integer(3)]);
    let mut cases = Vec::new();
    for offset in [0u16, 1, 6, 8, 65535] {
        let mut wrong = valid.clone();
        wrong[5..7].copy_from_slice(&offset.to_le_bytes());
        cases.push(wrong);
    }
    let mut wrong_terminal = valid.clone();
    let n = wrong_terminal.len();
    wrong_terminal[n - 2] = 4;
    cases.push(wrong_terminal);
    let mut wrong_count = valid.clone();
    wrong_count[n - 3] = 2;
    wrong_count.push(3);
    cases.push(wrong_count);
    let mut orphan = integer(1);
    orphan.extend([0x19, 8, 0, 0]);
    cases.push(orphan);
    let mut padded = region(1, 0x42, &integer(1), &[integer(2)]);
    padded[12..14].copy_from_slice(&7u16.to_le_bytes());
    padded.splice(14..14, [0x19, 1, 0, 0]);
    cases.push(padded);
    // First branch consumes the condition but restores the eventual stack depth.
    cases.push(region(
        1,
        0x42,
        &integer(1),
        &[[integer(2), vec![3], integer(3)].concat(), integer(4)],
    ));
    cases.push(region(
        1,
        0x42,
        &integer(1),
        &[[vec![0x19, 0x10, 0, 0], integer(3)].concat(), integer(4)],
    ));
    let mut choose = region(100, 0x42, &integer(1), &[integer(2)]);
    choose[7..9].copy_from_slice(&2u16.to_le_bytes());
    cases.push(choose);
    for tokens in cases {
        let book = parse(workbook(0x1001, &[table(&tokens, &[])], &[]));
        assert!(expression(&book).is_none(), "{}", hex::encode(tokens));
    }
}

#[test]
fn table_controls_enforce_converted_and_transient_bounds_including_arrays() {
    for (chars, expected) in [(6135, true), (6136, false)] {
        let tokens = region(1, 0x42, &string(0, 0, 0), &[string(chars, 0, 0)]);
        assert_eq!(
            expression(&parse(workbook(0x1001, &[table(&tokens, &[])], &[]))).is_some(),
            expected
        );
    }
    for (extension, expected) in [(65184, true), (65185, false), (20000, true)] {
        let tokens = region(1, 0x42, &string(100, 0, 0), &[string(1, 12, extension)]);
        assert_eq!(tokens.len(), 131 + extension);
        assert_eq!(
            expression(&parse(workbook(0x1001, &[table(&tokens, &[])], &[]))).is_some(),
            expected
        );
    }
    let array = vec![0x40, 0, 0, 0, 0, 0, 0, 0];
    let extra = [vec![0; 6], vec![1], 1f64.to_le_bytes().to_vec()].concat();
    // C=3+4+13+(3+2*6128)+1+4+4=12288. The array becomes 13 token
    // bytes; its auxiliary values are separate. A unary token makes C=12289.
    for (suffix, expected) in [(vec![], true), (vec![0x13], false)] {
        let branch = [array.clone(), string(6128, 0, 0), vec![3], suffix].concat();
        let tokens = region(1, 0x42, &integer(1), &[branch]);
        assert_eq!(
            expression(&parse(workbook(0x1001, &[table(&tokens, &extra)], &[]))).is_some(),
            expected
        );
    }
}

#[test]
fn table_controls_preserve_eligible_initial_catalog_names() {
    let mut label = vec![0; 15];
    label[3] = 4;
    label.extend("Rate".encode_utf16().flat_map(u16::to_le_bytes));
    let target = region(1, 0x42, &integer(1), &[vec![0x23, 1, 0, 0, 0]]);
    let plain = region(1, 0x42, &integer(1), &[integer(2)]);
    let book = parse(workbook(
        0x1001,
        &[
            record(0x18, &label),
            table(&target, &[]),
            table(&plain, &[]),
        ],
        &[],
    ));
    assert_eq!(expression(&book), Some("IF(1,Rate)"));
    assert_eq!(
        book.native_table_records[1]
            .formula_evidence
            .as_ref()
            .unwrap()
            .sections[0]
            .token_expression
            .as_ref()
            .unwrap()
            .value,
        "IF(1,2)"
    );
}

fn catalog() -> Vec<Vec<u8>> {
    let mut name = vec![0; 15];
    name[3] = 4;
    name.extend("Rate".encode_utf16().flat_map(u16::to_le_bytes));
    vec![
        record(0x1ae, &[1, 0, 1, 4]),
        record(0x17, &[1, 0, 0, 0, 0, 0, 0, 0]),
        record(0x18, &name),
    ]
}

#[test]
fn table_catalog_controls_preserve_namex_local_targets_and_nested_branches() {
    for class in [0, 0x20, 0x40] {
        for (operand, expected) in [
            (vec![0x23 + class, 1, 0, 0, 0], "Rate"),
            (vec![0x39 + class, 0, 0, 1, 0, 0xff, 0xff], "[0]!Rate"),
            (vec![0x3a + class, 0, 0, 4, 0, 0, 0, 2, 0], "'S'!$C$5"),
            (
                vec![0x3c + class, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
                "'S'!#REF!",
            ),
        ] {
            for (id, branches) in [(1, 1), (1, 2), (100, 1), (100, 2), (100, 29)] {
                let nested = region(1, 0x42, &[0x1d, 1], std::slice::from_ref(&operand));
                let tokens = region(id, 0x22 + class, &integer(1), &vec![nested; branches]);
                let source = table(&tokens, &[]);
                let mut globals = catalog();
                globals.push(source.clone());
                let bytes = workbook(0x1001, &globals, &[]);
                let book = parse(bytes.clone());
                let expected = format!(
                    "{}(1{})",
                    if id == 1 { "IF" } else { "CHOOSE" },
                    format!(",IF(TRUE,{expected})").repeat(branches)
                );
                assert_eq!(expression(&book), Some(expected.as_str()));
                assert_eq!(
                    book.source.sha256.to_string(),
                    hex::encode(Sha256::digest(bytes))
                );
                assert_eq!(
                    book.native_table_records[0].source.raw_hex,
                    hex::encode(source)
                );
                for section in &book.native_table_records[0]
                    .formula_evidence
                    .as_ref()
                    .unwrap()
                    .sections
                {
                    assert_eq!(section.tokens_hex, hex::encode(&tokens));
                    assert_eq!(section.token_expression.as_ref().unwrap().value, expected);
                }
                assert!(book.sheets[0].cells.is_empty());
                assert!(book.sheets[0].native_table_associations.is_empty());
            }
        }
    }
}

#[test]
fn malformed_global_control_import_withholds_catalog_text_even_in_other_columns() {
    let valid = region(1, 0x42, &integer(1), &[integer(2), integer(3)]);
    let mut cases = Vec::new();
    for offset in [0u16, 1, 6, 8, u16::MAX] {
        let mut wrong = valid.clone();
        wrong[5..7].copy_from_slice(&offset.to_le_bytes());
        cases.push(wrong);
    }
    cases.push(region(
        1,
        0x42,
        &integer(1),
        &[[integer(2), vec![3], integer(3)].concat(), integer(4)],
    ));
    cases.push([valid.clone(), integer(9)].concat());
    cases.push([integer(9), vec![3], valid.clone()].concat());
    cases.push(region(1, 0x42, &integer(1), &[vec![]]));
    cases.push(region(1, 0x42, &integer(1), &[vec![0x21, 1, 0]]));
    for tokens in cases {
        for after in [false, true] {
            let mut globals = catalog();
            let other = table(&tokens, &[]);
            if !after {
                globals.push(other.clone());
            }
            globals.push(table(&[0x23, 1, 0, 0, 0], &[]));
            if after {
                globals.push(other);
            }
            let book = parse(workbook(0x1001, &globals, &[]));
            let index = usize::from(!after);
            assert!(
                book.native_table_records[index]
                    .formula_evidence
                    .as_ref()
                    .unwrap()
                    .sections[0]
                    .token_expression
                    .is_none(),
                "{}",
                hex::encode(&tokens)
            );
        }
    }
}

#[test]
fn table_control_imports_accept_definition_controls_but_require_loaded_links() {
    let operand = vec![0x39, 0, 0, 1, 0, 0, 0];
    let tokens = region(1, 0x42, &integer(1), &[operand]);
    let mut globals = catalog();
    globals.insert(0, table(&tokens, &[]));
    assert!(expression(&parse(workbook(0x1001, &globals, &[]))).is_none());
    let definition = region(1, 0x42, &integer(1), &[integer(2)]);
    let mut invalid = definition.clone();
    invalid[5] += 1;
    for (definition, expected) in [(&definition, Some("IF(1,[0]!Rate)")), (&invalid, None)] {
        let mut globals = catalog();
        let mut name = vec![0; 15];
        name[3] = 5;
        name[4..6].copy_from_slice(&(definition.len() as u16).to_le_bytes());
        name.extend("Other".encode_utf16().flat_map(u16::to_le_bytes));
        name.extend(definition);
        globals.push(record(0x18, &name));
        globals.push(table(&tokens, &[]));
        assert_eq!(
            expression(&parse(workbook(0x1001, &globals, &[]))),
            expected
        );
    }
}
