//! Literal self-book NameX spelling with per-column load-prefix validation.
use super::*;

fn name(label: &str, flags: u16, scope: u16, tokens: &[u8]) -> Vec<u8> {
    let units: Vec<_> = label.encode_utf16().collect();
    let mut bytes = vec![0; 15];
    bytes[..2].copy_from_slice(&flags.to_le_bytes());
    bytes[3] = units.len() as u8;
    bytes[4..6].copy_from_slice(&(tokens.len() as u16).to_le_bytes());
    bytes[8..10].copy_from_slice(&scope.to_le_bytes());
    bytes.extend(units.into_iter().flat_map(u16::to_le_bytes));
    bytes.extend(tokens);
    record(0x18, &bytes)
}

fn table(tokens: &[u8]) -> Vec<u8> {
    let mut payload = column();
    payload.truncate(payload.len() - 5);
    payload.push(3);
    for flags in [0xa5, 0] {
        payload.push(flags);
        payload.extend((tokens.len() as u16).to_le_bytes());
        payload.extend(tokens);
    }
    record(0xb00b, &payload)
}

fn operand(class: u8, xti: u16, ordinal: u16, upper: u16) -> Vec<u8> {
    [
        vec![class],
        xti.to_le_bytes().to_vec(),
        ordinal.to_le_bytes().to_vec(),
        upper.to_le_bytes().to_vec(),
    ]
    .concat()
}

fn catalogs() -> Vec<Vec<u8>> {
    // Unusable physical XTI 0 still counts. NameX selects NAME scope, so the
    // target XTI's missing/reversed sheet endpoints do not select its label.
    vec![
        record(0x1ae, &[1, 0, 1, 4]),
        record(
            0x17,
            &[2, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0xfe, 0xff],
        ),
    ]
}

fn expression(book: &Workbook, index: usize) -> Option<&str> {
    book.native_table_records[index]
        .formula_evidence
        .as_ref()
        .unwrap()
        .sections
        .first()?
        .token_expression
        .as_ref()
        .map(|e| e.value.as_str())
}

#[test]
fn table_namex_imports_account_for_prior_builtin_link_capacity() {
    for (count, prior, expected) in [
        (16383, true, Some("Rate")),
        (16384, true, None),
        (16384, false, Some("Rate")),
    ] {
        let mut globals = vec![record(0x1ae, &[1, 0, 1, 4])];
        let mut remaining = count;
        while remaining != 0 {
            let chunk = remaining.min(4000);
            let mut payload = (chunk as u16).to_le_bytes().to_vec();
            payload.resize(2 + chunk * 6, 0);
            globals.push(record(0x17, &payload));
            remaining -= chunk;
        }
        globals.push(name("Rate", 0, 0, &[]));
        let builtin = name("\u{6}", 32, u16::MAX, &[0x1e, 1, 0]);
        let import = table(&operand(0x39, 0, 1, 0));
        globals.extend(if prior {
            vec![builtin, import]
        } else {
            vec![import, builtin]
        });
        globals.push(table(&[0x23, 1, 0, 0, 0]));
        assert_eq!(
            expression(&parse(workbook(0x1001, &globals, &[])), 1),
            expected
        );
    }
}

#[test]
fn table_namex_preserves_low_word_identity_classes_raw_words_and_name_scope() {
    for class in [0x39, 0x59, 0x79] {
        for upper in [0, 1, 65535] {
            for (ordinal, expected) in [(2, "[0]!Rate"), (3, "'O''Brien 한글'!Rate")] {
                let tokens = operand(class, 1, ordinal, upper);
                let source = table(&tokens);
                for names_after in [false, true] {
                    let mut globals = catalogs();
                    let names = [
                        name("", 0, 0, &[]),
                        name("Rate", 0, 0, &[]),
                        name("Rate", 0, 1, &[]),
                    ];
                    if names_after {
                        globals.push(source.clone());
                    }
                    globals.extend(names);
                    if !names_after {
                        globals.push(source.clone());
                    }
                    let bytes = support::workbook_named_sheets(
                        0x1001,
                        &globals,
                        &[&[]],
                        &["O'Brien 한글".into()],
                    );
                    let hash = hex::encode(Sha256::digest(&bytes));
                    let book = parse(bytes);
                    assert_eq!(book.source.sha256.to_string(), hash);
                    assert_eq!(expression(&book, 0), Some(expected));
                    assert_eq!(
                        book.native_table_records[0].source.raw_hex,
                        hex::encode(&source)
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
                    assert!(book.sheets[0].native_table_associations.is_empty());
                }
            }
        }
    }
}

#[test]
fn table_namex_requires_both_links_loaded_at_every_column() {
    let [supporting_book, xti] = catalogs().try_into().unwrap();
    let target = table(&operand(0x39, 1, 1, 0));
    let label = name("Rate", 0, 0, &[]);
    for (globals, expected) in [
        (
            vec![
                supporting_book.clone(),
                xti.clone(),
                target.clone(),
                label.clone(),
            ],
            Some("[0]!Rate"),
        ),
        (
            vec![
                xti.clone(),
                supporting_book.clone(),
                target.clone(),
                label.clone(),
            ],
            Some("[0]!Rate"),
        ),
        (
            vec![
                xti.clone(),
                target.clone(),
                supporting_book.clone(),
                label.clone(),
            ],
            None,
        ),
        (
            vec![
                supporting_book.clone(),
                target.clone(),
                xti.clone(),
                label.clone(),
            ],
            None,
        ),
        (
            vec![
                target.clone(),
                supporting_book.clone(),
                xti.clone(),
                label.clone(),
            ],
            None,
        ),
        (
            vec![
                label.clone(),
                supporting_book.clone(),
                xti.clone(),
                target.clone(),
            ],
            None,
        ),
    ] {
        assert_eq!(
            expression(&parse(workbook(0x1001, &globals, &[])), 0),
            expected
        );
    }
    // A later valid wrapper does not hide an earlier lookup failure.
    let globals = [
        target.clone(),
        supporting_book,
        xti,
        label,
        target,
        table(&[0x23, 1, 0, 0, 0]),
        table(&[0x1e, 42, 0]),
    ];
    let book = parse(workbook(0x1001, &globals, &[]));
    for index in 0..3 {
        assert!(expression(&book, index).is_none());
    }
    assert_eq!(expression(&book, 3), Some("42"));
}

#[test]
fn table_namex_keeps_target_definition_and_grammar_gates() {
    for (label, flags, scope, expected) in [
        ("Rate", 8, 0, None),
        ("Rate", 12, 0, Some("[0]!Rate")),
        ("Rate", 0, 2, None),
        ("\u{1}", 0, 0, None),
        ("\u{6}", 32, 0, Some("[0]!_xlnm.Print_Area")),
        ("\u{8}", 32, 0, None),
        ("A1", 0, 0, None),
    ] {
        let mut globals = catalogs();
        globals.extend([
            name(label, flags, scope, &[]),
            table(&operand(0x39, 1, 1, 0)),
        ]);
        assert_eq!(
            expression(&parse(workbook(0x1001, &globals, &[])), 0),
            expected
        );
    }
    for (xti, ordinal) in [
        (0, 1),
        (2, 1),
        (32768, 1),
        (65535, 1),
        (1, 0),
        (1, 2),
        (1, 65535),
    ] {
        let mut globals = catalogs();
        globals.extend([
            name("Rate", 0, 0, &[]),
            table(&operand(0x39, xti, ordinal, 0)),
        ]);
        assert!(expression(&parse(workbook(0x1001, &globals, &[])), 0).is_none());
    }
    for definition in [
        vec![0x1e, 1, 0, 0x19, 0x02, 0, 0],
        operand(0x39, 0x8000, 1, 0),
    ] {
        let mut globals = catalogs();
        globals.extend([
            name("Rate", 0, 0, &[]),
            table(&operand(0x39, 1, 1, 0)),
            name("Other", 0, 0, &definition),
        ]);
        assert!(expression(&parse(workbook(0x1001, &globals, &[])), 0).is_none());
    }
    for (suffix, expected) in [
        (vec![0x42, 1, 4, 0], Some("SUM([0]!Rate)")),
        (vec![0x23, 1, 0, 0, 0, 0x03], Some("[0]!Rate+Rate")),
        (vec![0x42, 1, 255, 0], None),
        (vec![0x24, 0, 0, 0, 0, 0, 0, 0x11], None),
        (vec![0x24, 0, 0, 0, 0, 0, 0, 0x0f], None),
        (vec![0x24, 0, 0, 0, 0, 0, 0, 0x10], None),
    ] {
        let tokens = [operand(0x39, 1, 1, 0), suffix].concat();
        let mut globals = catalogs();
        globals.extend([name("Rate", 0, 0, &[]), table(&tokens)]);
        assert_eq!(
            expression(&parse(workbook(0x1001, &globals, &[])), 0),
            expected
        );
    }
}

#[test]
fn invalid_namex_name_ordinal_does_not_invent_import_side_effects() {
    let mut globals = catalogs();
    globals.extend([
        name("Rate", 0, 0, &[]),
        table(&operand(0x39, 1, 0, 0)),
        table(&[0x23, 1, 0, 0, 0]),
    ]);
    let book = parse(workbook(0x1001, &globals, &[]));
    assert!(expression(&book, 0).is_none());
    assert_eq!(expression(&book, 1), Some("Rate"));
}

#[test]
fn expanded_table_namex_labels_are_charged_to_the_text_budget() {
    let label = "LongName".repeat(31);
    let mut tokens = operand(0x39, 1, 1, 65535);
    for _ in 1..400 {
        tokens.extend(operand(0x39, 1, 1, 65535));
        tokens.push(0x03);
    }
    let make = |flags| {
        let mut globals = catalogs();
        globals.extend([name(&label, flags, 0, &[]), table(&tokens)]);
        workbook(0x1001, &globals, &[])
    };
    let limits = Limits {
        max_decoded_text_bytes: 60_000,
        ..Limits::default()
    };
    assert!(extract_bytes(make(8), &limits).is_ok());
    assert!(
        extract_bytes(make(0), &limits)
            .unwrap_err()
            .to_string()
            .contains("decoded model text bytes")
    );
    let book = parse(make(0));
    assert_eq!(
        expression(&book, 0).unwrap().len(),
        (label.len() + 4) * 400 + 399
    );
}

#[test]
fn saved_structured_errors_preserve_table_name_catalogs_without_resolving_table_ids() {
    for flags in [0x1000u16, 0x3000, 0xffff, 0] {
        for xti in [1u16, 0xffff] {
            let tokens = [
                vec![0x18, 25],
                xti.to_le_bytes().to_vec(),
                flags.to_le_bytes().to_vec(),
                vec![0xff; 8],
            ]
            .concat();
            let mut globals = catalogs();
            globals.extend([
                name("Rate", 0, 0, &[]),
                table(&tokens),
                table(&[0x23, 1, 0, 0, 0]),
                table(&operand(0x39, 1, 1, 0)),
            ]);
            let book = parse(workbook(0x1001, &globals, &[]));
            assert_eq!(
                expression(&book, 0),
                (flags & 0x1000 != 0 && xti == 1).then_some("#REF!")
            );
            assert_eq!(
                expression(&book, 1),
                (flags & 0x1000 != 0).then_some("Rate")
            );
            assert_eq!(
                expression(&book, 2),
                (flags & 0x1000 != 0).then_some("[0]!Rate")
            );
            if expression(&book, 0).is_some() {
                for section in &book.native_table_records[0]
                    .formula_evidence
                    .as_ref()
                    .unwrap()
                    .sections
                {
                    assert_eq!(
                        section.token_expression.as_ref().unwrap().method,
                        "cell8_unbound_structured_error_v1"
                    );
                    assert_eq!(section.tokens_hex, hex::encode(&tokens));
                }
            }
        }
    }
}

#[test]
fn structured_error_definitions_do_not_supply_an_initial_name_catalog() {
    let error = [vec![0x18, 25, 1, 0, 0, 0x10], vec![0; 8]].concat();
    let mut globals = catalogs();
    globals.extend([
        name("Rate", 0, 0, &error),
        table(&error),
        table(&[0x23, 1, 0, 0, 0]),
    ]);
    let book = parse(workbook(0x1001, &globals, &[]));
    assert!(expression(&book, 0).is_none());
    assert!(expression(&book, 1).is_none());
}
