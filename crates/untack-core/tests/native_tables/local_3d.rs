//! Initial local link spelling is independent of table attachment and origin.
use super::*;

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

fn links(tuples: &[[u16; 3]]) -> Vec<u8> {
    let mut payload = (tuples.len() as u16).to_le_bytes().to_vec();
    payload.extend(tuples.iter().flatten().flat_map(|v| v.to_le_bytes()));
    record(0x17, &payload)
}

fn reference(class: u8, index: u16, column: u16) -> Vec<u8> {
    [
        vec![class],
        index.to_le_bytes().to_vec(),
        4u32.to_le_bytes().to_vec(),
        column.to_le_bytes().to_vec(),
    ]
    .concat()
}

fn expression(book: &Workbook, index: usize) -> Option<&str> {
    book.native_table_records[index]
        .formula_evidence
        .as_ref()
        .unwrap()
        .sections[0]
        .token_expression
        .as_ref()
        .map(|e| e.value.as_str())
}

fn name(tokens: &[u8]) -> Vec<u8> {
    let mut payload = vec![0; 15];
    payload[3] = 4;
    payload[4..6].copy_from_slice(&(tokens.len() as u16).to_le_bytes());
    payload.extend("Rate".encode_utf16().flat_map(u16::to_le_bytes));
    payload.extend(tokens);
    record(0x18, &payload)
}

#[test]
fn table_sheet_labels_are_escaped_and_expanded_text_is_budgeted() {
    let label = "O'Brien 한글".to_string();
    let globals = [
        record(0x1ae, &[1, 0, 1, 4]),
        links(&[[0, 0, 0]]),
        table(&reference(0x3a, 0, 0xc002)),
    ];
    let book = parse(support::workbook_named_sheets(
        0x1001,
        &globals,
        &[&[]],
        &[label],
    ));
    assert_eq!(expression(&book, 0), Some("'O''Brien 한글'!C5"));

    let label = "LongSheet".repeat(25);
    let mut tokens = reference(0x3a, 0, 0);
    for _ in 1..400 {
        tokens.extend(reference(0x3a, 0, 0));
        tokens.push(0x03);
    }
    let limits = Limits {
        max_decoded_text_bytes: 60_000,
        ..Limits::default()
    };
    let make = |last| {
        support::workbook_named_sheets(
            0x1001,
            &[
                record(0x1ae, &[1, 0, 1, 4]),
                links(&[[0, 0, last]]),
                table(&tokens),
            ],
            &[&[]],
            std::slice::from_ref(&label),
        )
    };
    assert!(extract_bytes(make(1), &limits).is_ok());
    let error = extract_bytes(make(0), &limits).unwrap_err();
    assert!(error.to_string().contains("decoded model text bytes"));
    let book = parse(make(0));
    assert_eq!(
        expression(&book, 0).unwrap().len(),
        (label.len() + 7) * 400 + 399
    );
}

#[test]
fn table_local_references_keep_coordinates_classes_spans_and_physical_indexes() {
    for class in [0x3a, 0x5a, 0x7a] {
        for (column, address) in [
            (2, "$C$5"),
            (0x4002, "C$5"),
            (0x8002, "$C5"),
            (0xc002, "C5"),
        ] {
            for (index, prefix) in [(1, "'T'!"), (2, "'S:T'!")] {
                let tokens = reference(class, index, column);
                let col = table(&tokens);
                for reverse in [false, true] {
                    let mut globals = vec![
                        record(0x1ae, &[2, 0, 1, 4]),
                        links(&[[9, 0, 0], [0, 1, 1], [0, 0, 1]]),
                    ];
                    if reverse {
                        globals.reverse();
                    }
                    // Tables may precede links; only NAME imposes the prefix boundary.
                    globals.insert(0, col.clone());
                    let bytes = workbook_sheets(0x1001, &globals, &[&[], &[]]);
                    let hash = hex::encode(Sha256::digest(&bytes));
                    let book = parse(bytes);
                    assert_eq!(book.source.sha256.to_string(), hash);
                    assert_eq!(
                        book.native_table_records[0].source.raw_hex,
                        hex::encode(&col)
                    );
                    for section in &book.native_table_records[0]
                        .formula_evidence
                        .as_ref()
                        .unwrap()
                        .sections
                    {
                        assert_eq!(section.tokens_hex, hex::encode(&tokens));
                        assert_eq!(
                            section.token_expression.as_ref().unwrap().value,
                            format!("{prefix}{address}")
                        );
                        assert_eq!(
                            section.token_expression.as_ref().unwrap().method,
                            "cell8_unbound_a1_tokens_v18"
                        );
                    }
                    assert!(
                        book.sheets
                            .iter()
                            .all(|s| s.cells.is_empty() && s.native_table_associations.is_empty())
                    );
                }
            }
        }
    }
    for class in [0x3b, 0x5b, 0x7b] {
        let tokens = [
            vec![class, 0, 0],
            4u32.to_le_bytes().to_vec(),
            8u32.to_le_bytes().to_vec(),
            0x4002u16.to_le_bytes().to_vec(),
            0x8005u16.to_le_bytes().to_vec(),
        ]
        .concat();
        let book = parse(workbook_sheets(
            0x1001,
            &[
                record(0x1ae, &[2, 0, 1, 4]),
                links(&[[0, 0, 1]]),
                table(&tokens),
            ],
            &[&[], &[]],
        ));
        assert_eq!(expression(&book, 0), Some("'S:T'!C$5:$F9"));
    }
}

#[test]
fn table_local_references_require_valid_targets_and_complete_initial_catalogs() {
    let target = table(&reference(0x3a, 0, 0));
    for tuple in [
        [1, 0, 0],
        [0, 1, 0],
        [0, 0, 2],
        [0, 0xffff, 0xffff],
        [0, 0xfffe, 0xfffe],
    ] {
        let book = parse(workbook_sheets(
            0x1001,
            &[
                record(0x1ae, &[2, 0, 1, 4]),
                links(&[tuple]),
                target.clone(),
            ],
            &[&[], &[]],
        ));
        assert!(expression(&book, 0).is_none(), "{tuple:?}");
    }
    for index in [1, 32767, 32768, 65535] {
        let book = parse(workbook(
            0x1001,
            &[
                record(0x1ae, &[1, 0, 1, 4]),
                links(&[[0, 0, 0]]),
                table(&reference(0x3a, index, 0)),
            ],
            &[],
        ));
        assert!(expression(&book, 0).is_none());
    }
    for after in [false, true] {
        for unsafe_record in [
            name(&[0x1e, 1, 0, 0x19, 0x02, 0, 0]),
            table(&[0x1e, 1, 0, 0x19, 0x02, 0, 0]),
            table(&[0x23, 1, 0, 0, 0, 0x42, 1, 255, 0]),
        ] {
            let mut globals = vec![
                record(0x1ae, &[1, 0, 1, 4]),
                links(&[[0, 0, 0]]),
                target.clone(),
                table(&[0x1e, 42, 0]),
            ];
            globals.insert(if after { globals.len() } else { 2 }, unsafe_record);
            let book = parse(workbook(0x1001, &globals, &[]));
            let index = book
                .native_table_records
                .iter()
                .position(|r| r.source.raw_hex == hex::encode(&target))
                .unwrap();
            assert!(expression(&book, index).is_none());
            assert_eq!(
                expression(&book, if after { 1 } else { index + 1 }),
                Some("42")
            );
        }
    }
    // Even an empty NAME makes later SUPBOOK/XTI records ineligible.
    let book = parse(workbook(
        0x1001,
        &[
            name(&[]),
            record(0x1ae, &[1, 0, 1, 4]),
            links(&[[0, 0, 0]]),
            target,
        ],
        &[],
    ));
    assert!(expression(&book, 0).is_none());
}

#[test]
fn table_local_references_allow_arguments_and_names_but_not_reference_operators() {
    for (suffix, expected) in [
        (vec![0x42, 1, 4, 0], Some("SUM('S'!$A$5)")),
        (vec![0x23, 1, 0, 0, 0, 0x03], Some("'S'!$A$5+Rate")),
        (vec![0x24, 0, 0, 0, 0, 0, 0, 0x11], None),
        (vec![0x24, 0, 0, 0, 0, 0, 0, 0x0f], None),
        (vec![0x24, 0, 0, 0, 0, 0, 0, 0x10], None),
    ] {
        let tokens = [reference(0x3a, 0, 0), suffix].concat();
        let book = parse(workbook(
            0x1001,
            &[
                record(0x1ae, &[1, 0, 1, 4]),
                links(&[[0, 0, 0]]),
                name(&[]),
                table(&tokens),
            ],
            &[],
        ));
        assert_eq!(expression(&book, 0), expected);
    }
    for (tokens, expected) in [
        (vec![0x3c, 0, 0, 0, 0, 0, 0, 0, 0], "'S'!#REF!"),
        (vec![0x2c, 0, 0, 0, 0, 0, 0], "$A$1"),
    ] {
        let book = parse(workbook(
            0x1001,
            &[
                record(0x1ae, &[1, 0, 1, 4]),
                links(&[[0, 0, 0]]),
                name(&[]),
                table(&tokens),
            ],
            &[],
        ));
        assert_eq!(expression(&book, 0), Some(expected));
    }
}
