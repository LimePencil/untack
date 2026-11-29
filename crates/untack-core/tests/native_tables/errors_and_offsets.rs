//! Error text and absolute offset-family operands do not establish an origin.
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

fn reference(class: u8, row: u32, flags: u16) -> Vec<u8> {
    [
        vec![class],
        row.to_le_bytes().to_vec(),
        flags.to_le_bytes().to_vec(),
    ]
    .concat()
}

fn area(class: u8, row: u32, last: u32, flags: u16, end_flags: u16) -> Vec<u8> {
    [
        vec![class],
        row.to_le_bytes().to_vec(),
        last.to_le_bytes().to_vec(),
        flags.to_le_bytes().to_vec(),
        end_flags.to_le_bytes().to_vec(),
    ]
    .concat()
}

fn expression(book: &Workbook) -> Option<&str> {
    book.native_table_records[0]
        .formula_evidence
        .as_ref()
        .unwrap()
        .sections[0]
        .token_expression
        .as_ref()
        .map(|e| e.value.as_str())
}

fn globals(tokens: &[u8], first: u16, last: u16) -> Vec<Vec<u8>> {
    vec![
        record(0x1ae, &[2, 0, 1, 4]),
        record(
            0x17,
            &[
                vec![1, 0, 0, 0],
                first.to_le_bytes().to_vec(),
                last.to_le_bytes().to_vec(),
            ]
            .concat(),
        ),
        table(tokens),
    ]
}

#[test]
fn table_reference_errors_ignore_reserved_coordinates_and_preserve_raw_sections() {
    for class in [0, 0x20, 0x40] {
        for (kind, count) in [(0x2a, 6), (0x2b, 12)] {
            for fill in [0, 0xa5, 0xff] {
                let mut tokens = vec![kind + class];
                tokens.extend(vec![fill; count]);
                tokens.extend([0x42, 1, 4, 0]);
                let source = table(&tokens);
                let bytes = workbook(0x1001, std::slice::from_ref(&source), &[]);
                let hash = hex::encode(Sha256::digest(&bytes));
                let book = parse(bytes);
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
                    assert_eq!(
                        section.token_expression.as_ref().unwrap().value,
                        "SUM(#REF!)"
                    );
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

#[test]
fn table_local_reference_errors_require_saved_sheet_targets() {
    for class in [0, 0x20, 0x40] {
        for (kind, count) in [(0x3c, 6), (0x3d, 12)] {
            let tokens = [vec![kind + class, 0, 0], vec![0xff; count]].concat();
            for (first, last, expected) in [
                (0, 0, Some("'O''Brien'!#REF!")),
                (0, 1, Some("'O''Brien:한글'!#REF!")),
                (1, 0, None),
                (0, 2, None),
                (65535, 65535, None),
            ] {
                let book = parse(support::workbook_named_sheets(
                    0x1001,
                    &globals(&tokens, first, last),
                    &[&[], &[]],
                    &["O'Brien".into(), "한글".into()],
                ));
                assert_eq!(expression(&book), expected);
            }
            for index in [1u16, 32768, 65535] {
                let mut tokens = tokens.clone();
                tokens[1..3].copy_from_slice(&index.to_le_bytes());
                assert!(
                    expression(&parse(workbook(0x1001, &globals(&tokens, 0, 0), &[]))).is_none()
                );
            }
        }
    }
}

#[test]
fn table_offset_family_requires_absolute_coordinates_on_every_endpoint() {
    for class in [0, 0x20, 0x40] {
        for (row, column, expected) in [
            (0, 0, "$A$1"),
            (4, 2, "$C$5"),
            (1_048_575, 16_383, "$XFD$1048576"),
        ] {
            let tokens = reference(0x2c + class, row, column);
            assert_eq!(
                expression(&parse(workbook(0x1001, &[table(&tokens)], &[]))),
                Some(expected)
            );
        }
        let tokens = area(0x2d + class, 4, 8, 2, 5);
        assert_eq!(
            expression(&parse(workbook(0x1001, &[table(&tokens)], &[]))),
            Some("$C$5:$F$9")
        );
        let reversed = area(0x2d + class, 8, 4, 2, 5);
        assert_eq!(
            expression(&parse(workbook(0x1001, &[table(&reversed)], &[]))),
            Some("$C$9:$F$5")
        );
        for flag in [0x4000, 0x8000, 0xc000] {
            for tokens in [
                reference(0x2c + class, 4, flag | 2),
                area(0x2d + class, 4, 8, flag | 2, 5),
                area(0x2d + class, 4, 8, 2, flag | 5),
            ] {
                let book = parse(workbook(0x1001, &[table(&tokens)], &[]));
                assert!(expression(&book).is_none());
                assert!(
                    book.native_table_records[0]
                        .formula_evidence
                        .as_ref()
                        .unwrap()
                        .sections[0]
                        .token_expression_issue
                        .as_ref()
                        .unwrap()
                        .contains("origin")
                );
            }
        }
        for tokens in [
            reference(0x2c + class, 1_048_576, 0),
            area(0x2d + class, 4, 1_048_576, 2, 5),
        ] {
            assert!(expression(&parse(workbook(0x1001, &[table(&tokens)], &[]))).is_none());
        }
    }
}

#[test]
fn table_errors_and_offset_family_do_not_become_reference_operator_endpoints() {
    for operand in [
        reference(0x2a, u32::MAX, 0xffff),
        area(0x2b, 0, 0, 0, 0),
        reference(0x2c, 4, 2),
        area(0x2d, 4, 8, 2, 5),
        vec![0x3c, 0, 0, 0, 0, 0, 0, 0, 0],
    ] {
        for operator in [0x0f, 0x10, 0x11] {
            let tokens = [
                operand.clone(),
                vec![0x15],
                reference(0x24, 0, 0),
                vec![operator],
            ]
            .concat();
            let book = parse(workbook(0x1001, &globals(&tokens, 0, 0), &[]));
            assert!(expression(&book).is_none());
        }
        // Error operands and absolute offsets can still be function arguments.
        let tokens = [operand, vec![0x42, 1, 4, 0]].concat();
        assert!(
            expression(&parse(workbook(0x1001, &globals(&tokens, 0, 0), &[])))
                .unwrap()
                .starts_with("SUM(")
        );
    }
}

#[test]
fn expanded_error_sheet_prefixes_consume_the_text_budget() {
    let label = "LongSheet".repeat(25);
    let mut tokens = vec![0x3c, 0, 0, 0, 0, 0, 0, 0, 0];
    for _ in 1..200 {
        tokens.extend([0x3c, 0, 0, 0, 0, 0, 0, 0, 0, 0x03]);
    }
    let make = |last| {
        support::workbook_named_sheets(
            0x1001,
            &globals(&tokens, 0, last),
            &[&[]],
            std::slice::from_ref(&label),
        )
    };
    let limits = Limits {
        max_decoded_text_bytes: 60_000,
        ..Limits::default()
    };
    assert!(extract_bytes(make(1), &limits).is_ok());
    assert!(
        extract_bytes(make(0), &limits)
            .unwrap_err()
            .to_string()
            .contains("decoded model text bytes")
    );
    let book = parse(make(0));
    assert_eq!(
        expression(&book).unwrap().len(),
        (label.len() + 8) * 200 + 199
    );
}
