//! Error literals and absolute offset-family operands never borrow a caller origin.
use super::*;

pub(super) fn absolute_ref(class: u8, row: u32, column: u16) -> Vec<u8> {
    [
        vec![class],
        row.to_le_bytes().to_vec(),
        column.to_le_bytes().to_vec(),
    ]
    .concat()
}
fn area(class: u8, first: u32, last: u32, left: u16, right: u16) -> Vec<u8> {
    [
        vec![class],
        first.to_le_bytes().to_vec(),
        last.to_le_bytes().to_vec(),
        left.to_le_bytes().to_vec(),
        right.to_le_bytes().to_vec(),
    ]
    .concat()
}
fn error(class: u8, area: bool, fill: u8) -> Vec<u8> {
    [vec![class], vec![fill; if area { 12 } else { 6 }]].concat()
}
pub(super) fn local_error(class: u8, index: u16, area: bool) -> Vec<u8> {
    [
        vec![class],
        index.to_le_bytes().to_vec(),
        vec![0xff; if area { 12 } else { 6 }],
    ]
    .concat()
}
fn withheld(globals: Vec<Vec<u8>>, tokens: &[u8], physical_too: bool) {
    let raw = native_formula(tokens, 0, &[]);
    let book = parse(&cell8_stream(
        globals,
        vec![raw.clone(), row_repeat(1, 2), row_repeat(2, 3)],
    ));
    let source = book.sheets[0].cells[0].formula.as_ref().unwrap();
    for cell in &book.sheets[0].cells[usize::from(!physical_too)..] {
        let formula = cell.formula.as_ref().unwrap();
        assert!(
            formula.derived_expression.is_none(),
            "{}",
            hex::encode(tokens)
        );
        assert_eq!(formula.cache, source.cache);
        assert_eq!(formula.attributes["binary_tokens_hex"], hex::encode(tokens));
        assert_eq!(
            cell.binary_source.as_ref().unwrap().raw_hex,
            hex::encode(&raw)
        );
    }
}

#[test]
fn repeated_error_and_absolute_offset_classes_keep_coordinates_payloads_and_chains() {
    for class in [0, 0x20, 0x40] {
        for (kind, is_area) in [(0x2a, false), (0x2b, true)] {
            for fill in [0, 0xa5, 0xff] {
                let tokens = error(kind + class, is_area, fill);
                check_repeated_range_chain(&tokens, "#REF!", true);
                check_repeated_range_chain(
                    &[tokens, vec![0x42, 1, 4, 0]].concat(),
                    "SUM(#REF!)",
                    true,
                );
            }
        }
        for (row, column, expected) in [
            (0, 0, "$A$1"),
            (4, 2, "$C$5"),
            (1_048_575, 16_383, "$XFD$1048576"),
        ] {
            check_repeated_range_chain(&absolute_ref(0x2c + class, row, column), expected, true);
        }
        for (first, last, expected) in [(4, 8, "$C$5:$F$9"), (8, 4, "$C$9:$F$5")] {
            check_repeated_range_chain(&area(0x2d + class, first, last, 2, 5), expected, true);
        }
    }
}

#[test]
fn repeated_offsets_reject_each_relative_axis_invalid_grid_and_truncated_payload() {
    for class in [0, 0x20, 0x40] {
        for flags in [0x4000, 0x8000, 0xc000] {
            for tokens in [
                absolute_ref(0x2c + class, 4, flags | 2),
                area(0x2d + class, 4, 8, flags | 2, 5),
                area(0x2d + class, 4, 8, 2, flags | 5),
            ] {
                withheld(vec![], &tokens, true);
                withheld(vec![], &[tokens, vec![0x42, 1, 4, 0]].concat(), true);
            }
        }
        for tokens in [
            absolute_ref(0x2c + class, 1_048_576, 0),
            area(0x2d + class, 4, 1_048_576, 0, 1),
        ] {
            withheld(vec![], &tokens, true);
        }
        for tokens in [
            error(0x2a + class, false, 255),
            error(0x2b + class, true, 255),
            absolute_ref(0x2c + class, 4, 2),
            area(0x2d + class, 4, 8, 2, 5),
        ] {
            for end in 1..tokens.len() {
                withheld(vec![], &tokens[..end], true);
            }
        }
    }
}

#[test]
fn repeated_local_errors_require_complete_initial_catalogs_and_saved_sheet_targets() {
    for class in [0, 0x20, 0x40] {
        for (kind, is_area) in [(0x3c, false), (0x3d, true)] {
            let tokens = local_error(kind + class, 1, is_area);
            check_repeated_range_chain_with_globals(
                native_local_links(&[(0, 0xffff, 0xffff), (0, 0, 0)]),
                &tokens,
                "'검증'!#REF!",
                true,
            );
            for globals in [
                vec![],
                native_local_links(&[(0, 0, 0)]),
                native_local_links(&[(0, 0, 0), (0, 1, 0)]),
                native_local_links(&[(0, 0, 0), (1, 0, 0)]),
            ] {
                withheld(globals, &tokens, false);
            }
            let mut globals = native_local_links(&[(0, 0, 0), (0, 0, 0)]);
            globals.push(native_defined_name("Unsafe", 0, 0, &[0x19, 0x02, 0, 0]));
            withheld(globals, &tokens, false);
            for end in 1..tokens.len() {
                withheld(
                    native_local_links(&[(0, 0, 0), (0, 0, 0)]),
                    &tokens[..end],
                    true,
                );
            }
        }
    }
}

#[test]
fn repeated_error_offset_controls_queries_and_reference_operator_exclusions() {
    let operand = absolute_ref(0x4c, 4, 2);
    let branch = error(0x4a, false, 0xff);
    let tokens = native_control_formula(1, &[0x1d, 1], &[operand.clone(), branch]);
    check_repeated_range_chain(&tokens, "IF(TRUE,$C$5,#REF!)", true);
    check_repeated_bounded_query(&tokens, "IF(TRUE,$C$5,#REF!)");
    check_repeated_query_evidence(&tokens, "IF(TRUE,$C$5,#REF!)");
    let mut bad = tokens;
    bad[4] += 1;
    check_repeated_range_chain(&bad, "IF(TRUE,$C$5,#REF!)", false);
    for left in [
        operand,
        error(0x2a, false, 0),
        error(0x2b, true, 0),
        area(0x2d, 4, 8, 2, 5),
    ] {
        for operator in [0x0f, 0x10, 0x11] {
            let tokens = [
                left.clone(),
                vec![0x15],
                native_reference(0, 0),
                vec![operator],
            ]
            .concat();
            withheld(vec![], &tokens, false);
        }
    }
}

#[test]
fn repeated_error_offset_text_still_requires_supported_source_flags_and_empty_tail() {
    for tokens in [
        error(0x2a, false, 0xff),
        absolute_ref(0x4c, 4, 2),
        area(0x4d, 4, 8, 2, 5),
    ] {
        for (flags, extra) in [(4, vec![]), (8, vec![]), (0x8000, vec![]), (0, vec![0])] {
            let book = parse(&cell8_stream(
                vec![],
                vec![
                    native_formula(&tokens, flags, &extra),
                    row_repeat(1, 2),
                    row_repeat(2, 3),
                ],
            ));
            let source = book.sheets[0].cells[0].formula.as_ref().unwrap();
            for cell in &book.sheets[0].cells[1..] {
                let formula = cell.formula.as_ref().unwrap();
                assert!(formula.derived_expression.is_none());
                assert_eq!(formula.cache, source.cache);
                assert_eq!(
                    formula.attributes["binary_tokens_hex"],
                    hex::encode(&tokens)
                );
            }
        }
    }
}
