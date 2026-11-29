use super::*;

fn context() -> FormulaContext<'static> {
    FormulaContext {
        cell8: true,
        origin: CellAddress::new(9, 7).unwrap(),
        sheet_names: &[],
        extern_sheets: &[],
        defined_names: &[],
        repeat_names: None,
        repeat_links: None,
        external_sheet_prefixes: &[],
        deleted_sheets: &[],
        external_names: None,
    }
}

fn reference(opcode: u8, row: u32, column: u16, flags: u16) -> Vec<u8> {
    let mut tokens = vec![opcode];
    tokens.extend(row.to_le_bytes());
    tokens.extend((column | flags).to_le_bytes());
    tokens
}

fn area(opcode: u8, first: u32, last: u32) -> Vec<u8> {
    let mut tokens = vec![opcode];
    tokens.extend(first.to_le_bytes());
    tokens.extend(last.to_le_bytes());
    tokens.extend((first as u16 | 0xc000).to_le_bytes());
    tokens.extend((last as u16 | 0xc000).to_le_bytes());
    tokens
}

fn range(mut left: Vec<u8>, right: Vec<u8>) -> Vec<u8> {
    left.extend(right);
    left.push(0x11);
    left
}

fn paren(mut tokens: Vec<u8>) -> Vec<u8> {
    tokens.push(0x15);
    tokens
}

fn sum(mut tokens: Vec<u8>, opcode: u8) -> Vec<u8> {
    tokens.extend([opcode, 1, 4, 0]);
    tokens
}

fn check(tokens: &[u8], expected: &str, eligible: bool) {
    for origin in [
        CellAddress::new(1, 1).unwrap(),
        CellAddress::new(900, 700).unwrap(),
    ] {
        let mut ctx = context();
        ctx.origin = origin;
        let decoded = decode_with_context(tokens, &[], &ctx).unwrap();
        assert_eq!(decoded.expression, expected);
        assert_eq!(decoded.ordinary_repeat_text, eligible, "{expected}");
    }
}

#[test]
fn repeated_ranges_preserve_operand_classes_and_each_endpoint_dollar_flags() {
    for left_class in [0x24, 0x44, 0x64] {
        for right_class in [0x24, 0x44, 0x64] {
            for (left_flags, left) in [
                (0, "$A$1"),
                (0x4000, "A$1"),
                (0x8000, "$A1"),
                (0xc000, "A1"),
            ] {
                for (right_flags, right) in [
                    (0, "$B$2"),
                    (0x4000, "B$2"),
                    (0x8000, "$B2"),
                    (0xc000, "B2"),
                ] {
                    check(
                        &range(
                            reference(left_class, 0, 0, left_flags),
                            reference(right_class, 1, 1, right_flags),
                        ),
                        &format!("{left}:{right}"),
                        true,
                    );
                }
            }
        }
    }
    for area_class in [0x25, 0x45, 0x65] {
        for reference_class in [0x24, 0x44, 0x64] {
            check(
                &range(
                    area(area_class, 0, 1),
                    reference(reference_class, 2, 2, 0xc000),
                ),
                "A1:B2:C3",
                true,
            );
            check(
                &range(
                    reference(reference_class, 0, 0, 0xc000),
                    area(area_class, 1, 2),
                ),
                "A1:B2:C3",
                true,
            );
        }
        check(
            &range(area(area_class, 0, 1), area(area_class, 2, 3)),
            "A1:B2:C3:D4",
            true,
        );
    }
}

#[test]
fn repeated_ranges_distinguish_saved_parentheses_from_added_right_nesting() {
    let a = reference(0x24, 0, 0, 0xc000);
    let b = reference(0x24, 1, 1, 0xc000);
    let c = reference(0x24, 2, 2, 0xc000);
    check(
        &range(range(a.clone(), b.clone()), c.clone()),
        "A1:B2:C3",
        true,
    );
    check(
        &range(a.clone(), paren(range(b.clone(), c.clone()))),
        "A1:(B2:C3)",
        true,
    );
    check(
        &range(paren(area(0x25, 0, 1)), c.clone()),
        "(A1:B2):C3",
        true,
    );
    let unmatched = range(a, range(b, c));
    check(&unmatched, "A1:(B2:C3)", false);
    check(&paren(unmatched.clone()), "(A1:(B2:C3))", false);
    check(&sum(unmatched.clone(), 0x22), "SUM(A1:(B2:C3))", false);
    let mut arithmetic = unmatched;
    arithmetic.extend([0x1e, 2, 0, 0x03]);
    check(&arithmetic, "A1:(B2:C3)+2", false);
}

#[test]
fn repeated_ranges_do_not_infer_endpoint_syntax_from_function_classes_or_values() {
    let a = reference(0x24, 0, 0, 0xc000);
    let b = reference(0x24, 1, 1, 0xc000);
    for function_class in [0x22, 0x42, 0x62] {
        check(
            &sum(range(a.clone(), b.clone()), function_class),
            "SUM(A1:B2)",
            true,
        );
        check(
            &range(sum(a.clone(), function_class), b.clone()),
            "SUM(A1):B2",
            false,
        );
    }
    let mut attr_sum = a.clone();
    attr_sum.extend([0x19, 0x10, 0, 0]);
    check(&range(attr_sum, b.clone()), "SUM(A1):B2", false);
    check(&range(vec![0x1e, 1, 0], b.clone()), "1:B2", false);
    check(&range(vec![0x1d, 1], b.clone()), "TRUE:B2", false);
    for (operator, expected) in [(0x12, "(+A1):B2"), (0x13, "(-A1):B2"), (0x14, "(A1%):B2")] {
        let mut endpoint = a.clone();
        endpoint.push(operator);
        check(&range(endpoint, b.clone()), expected, false);
    }
    let mut non_consuming = a;
    non_consuming.extend([0x19, 0x01, 0, 0]);
    check(&range(non_consuming, b), "A1:B2", true);
}

#[test]
fn repeated_ranges_keep_mode_tail_and_malformed_stack_boundaries() {
    let a = reference(0x24, 0, 0, 0);
    let b = reference(0x24, 1, 1, 0);
    let tokens = range(a.clone(), b);
    let ctx = context();
    assert!(
        !decode_with_context(&tokens, &[0], &ctx)
            .unwrap()
            .ordinary_repeat_text
    );
    assert!(
        !decode_array_with_context(&tokens, &[], &ctx)
            .unwrap()
            .ordinary_repeat_text
    );
    assert!(decode_shared_with_context(&tokens, &[], &ctx).is_err());
    for malformed in [
        vec![0x11],
        [a.as_slice(), &[0x11]].concat(),
        [vec![0x16], a.clone(), vec![0x11]].concat(),
        tokens[..tokens.len() - 1].to_vec(),
    ] {
        assert!(decode_with_context(&malformed, &[], &ctx).is_err());
    }
    for end in [1, 4, 6, 8, 11, 13] {
        assert!(decode_with_context(&tokens[..end], &[], &ctx).is_err());
    }
    for opcode in [0x0f, 0x10] {
        let mut reference_operator = tokens.clone();
        *reference_operator.last_mut().unwrap() = opcode;
        assert!(
            decode_with_context(&reference_operator, &[], &ctx)
                .unwrap()
                .ordinary_repeat_text
        );
    }
}

#[test]
fn repeated_left_range_chains_use_bounded_existing_node_storage() {
    let leaf = reference(0x24, 0, 0, 0xc000);
    let mut tokens = leaf.clone();
    for _ in 0..2048 {
        tokens.extend(&leaf);
        tokens.push(0x11);
    }
    let decoded = decode_with_context(&tokens, &[], &context()).unwrap();
    assert!(decoded.ordinary_repeat_text);
    assert_eq!(decoded.expression, format!("A1{}", ":A1".repeat(2048)));
}
