use super::*;

fn context(cell8: bool) -> FormulaContext<'static> {
    FormulaContext {
        cell8,
        origin: CellAddress::new(900, 700).unwrap(),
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

fn reference(row: u32, column: u16, flags: u16, opcode: u8) -> Vec<u8> {
    [
        vec![opcode],
        row.to_le_bytes().to_vec(),
        (column | flags).to_le_bytes().to_vec(),
    ]
    .concat()
}

fn leaf(index: u32) -> Vec<u8> {
    reference(index, index as u16, 0xc000, 0x24)
}

fn binary(left: Vec<u8>, right: Vec<u8>, opcode: u8) -> Vec<u8> {
    [left, right, vec![opcode]].concat()
}

fn paren(mut tokens: Vec<u8>) -> Vec<u8> {
    tokens.push(0x15);
    tokens
}

fn call(arguments: &[Vec<u8>], opcode: u8, id: u16) -> Vec<u8> {
    let mut tokens = arguments.concat();
    tokens.push(opcode);
    if opcode & 0x1f == 2 {
        tokens.push(arguments.len() as u8);
    }
    tokens.extend(id.to_le_bytes());
    tokens
}

fn check(tokens: &[u8], expected: &str, eligible: bool) {
    let decoded = decode_with_context(tokens, &[], &context(true)).unwrap();
    assert_eq!(decoded.expression, expected);
    assert_eq!(decoded.ordinary_repeat_text, eligible, "{expected}");
    // The same saved-token operator composition applies to unbound table
    // sections. A failed gate rejects the whole table expression.
    let table = decode_native_table_tokens(tokens, &[]);
    if eligible {
        assert_eq!(table.unwrap(), expected);
    } else {
        assert!(table.is_err(), "{expected}");
    }
}

#[test]
fn repeated_reference_operators_check_every_mixed_precedence_edge() {
    // Literal expectations distinguish native composition from AST-inserted
    // parentheses, without evaluating reference operators or deriving an oracle
    // from the production precedence predicate.
    let cases = [
        (0x11, 0x11, true, "A1:B2:C3", true),
        (0x11, 0x0f, true, "(A1 B2):C3", false),
        (0x11, 0x10, true, "(A1,B2):C3", false),
        (0x11, 0x11, false, "A1:(B2:C3)", false),
        (0x11, 0x0f, false, "A1:(B2 C3)", false),
        (0x11, 0x10, false, "A1:(B2,C3)", false),
        (0x0f, 0x11, true, "A1:B2 C3", true),
        (0x0f, 0x0f, true, "A1 B2 C3", true),
        (0x0f, 0x10, true, "(A1,B2) C3", false),
        (0x0f, 0x11, false, "A1 B2:C3", true),
        (0x0f, 0x0f, false, "A1 (B2 C3)", false),
        (0x0f, 0x10, false, "A1 (B2,C3)", false),
        (0x10, 0x11, true, "A1:B2,C3", true),
        (0x10, 0x0f, true, "A1 B2,C3", true),
        (0x10, 0x10, true, "A1,B2,C3", true),
        (0x10, 0x11, false, "A1,B2:C3", true),
        (0x10, 0x0f, false, "A1,B2 C3", true),
        (0x10, 0x10, false, "A1,(B2,C3)", false),
    ];
    for (parent, child, left_child, expected, eligible) in cases {
        let tokens = if left_child {
            binary(binary(leaf(0), leaf(1), child), leaf(2), parent)
        } else {
            binary(leaf(0), binary(leaf(1), leaf(2), child), parent)
        };
        check(&tokens, expected, eligible);
        let symbol = |op| match op {
            0x11 => ":",
            0x0f => " ",
            0x10 => ",",
            _ => unreachable!(),
        };
        let (wrapped, text) = if left_child {
            (
                binary(paren(binary(leaf(0), leaf(1), child)), leaf(2), parent),
                format!("(A1{}B2){}C3", symbol(child), symbol(parent)),
            )
        } else {
            (
                binary(leaf(0), paren(binary(leaf(1), leaf(2), child)), parent),
                format!("A1{}(B2{}C3)", symbol(parent), symbol(child)),
            )
        };
        check(&wrapped, &text, true);
    }
}

#[test]
fn repeated_reference_operators_preserve_leaf_classes_dollars_and_area_atoms() {
    for (op, symbol) in [(0x0f, " "), (0x10, ",")] {
        for left_class in [0x24, 0x44, 0x64] {
            for right_class in [0x24, 0x44, 0x64] {
                for (flags, left, right) in [
                    (0, "$A$1", "$B$2"),
                    (0x4000, "A$1", "B$2"),
                    (0x8000, "$A1", "$B2"),
                    (0xc000, "A1", "B2"),
                ] {
                    check(
                        &binary(
                            reference(0, 0, flags, left_class),
                            reference(1, 1, flags, right_class),
                            op,
                        ),
                        &format!("{left}{symbol}{right}"),
                        true,
                    );
                }
            }
        }
        for area_class in [0x25, 0x45, 0x65] {
            let area = [
                vec![area_class],
                0u32.to_le_bytes().to_vec(),
                1u32.to_le_bytes().to_vec(),
                0xc000u16.to_le_bytes().to_vec(),
                0xc001u16.to_le_bytes().to_vec(),
            ]
            .concat();
            check(
                &binary(area.clone(), leaf(2), op),
                &format!("A1:B2{symbol}C3"),
                true,
            );
            check(
                &binary(leaf(2), area, op),
                &format!("C3{symbol}A1:B2"),
                true,
            );
        }
    }
}

#[test]
fn repeated_reference_operators_require_saved_union_parentheses_at_direct_call_arguments() {
    let union = binary(leaf(0), leaf(1), 0x10);
    for fixed in [0x21, 0x41, 0x61] {
        check(
            &call(std::slice::from_ref(&union), fixed, 24),
            "ABS((A1,B2))",
            false,
        );
        check(
            &call(&[paren(union.clone())], fixed, 24),
            "ABS((A1,B2))",
            true,
        );
    }
    for variable in [0x22, 0x42, 0x62] {
        check(
            &call(std::slice::from_ref(&union), variable, 4),
            "SUM((A1,B2))",
            false,
        );
        check(
            &call(&[paren(union.clone())], variable, 4),
            "SUM((A1,B2))",
            true,
        );
        check(
            &call(&[leaf(2), union.clone()], variable, 4),
            "SUM(C3,(A1,B2))",
            false,
        );
        check(
            &call(&[vec![0x16], paren(union.clone())], variable, 4),
            "SUM(,(A1,B2))",
            true,
        );
    }
    let mut optimized = union.clone();
    optimized.extend([0x19, 0x10, 0, 0]);
    check(&optimized, "SUM((A1,B2))", false);
    let mut saved = paren(union.clone());
    saved.extend([0x19, 0x10, 0, 0]);
    check(&saved, "SUM((A1,B2))", true);
    for (id, selector, name) in [
        (1, vec![0x1d, 1], "IF(TRUE"),
        (100, vec![0x1e, 1, 0], "CHOOSE(1"),
    ] {
        check(
            &call(&[selector.clone(), union.clone(), leaf(2)], 0x22, id),
            &format!("{name},(A1,B2),C3)"),
            false,
        );
        check(
            &call(&[selector, paren(union.clone()), leaf(2)], 0x22, id),
            &format!("{name},(A1,B2),C3)"),
            true,
        );
    }
}

#[test]
fn repeated_reference_operators_keep_matching_descendant_text_without_inferring_arity() {
    let union = binary(leaf(0), leaf(1), 0x10);
    let arithmetic = binary(union.clone(), vec![0x1e, 1, 0], 0x03);
    // These assert the existing canonical composed text only. A comma in that
    // text is not an assertion about reparsing or evaluated argument semantics.
    check(&call(&[arithmetic], 0x22, 4), "SUM(A1,B2+1)", true);
    let mut unary = union;
    unary.push(0x12);
    check(&call(&[unary], 0x22, 4), "SUM(+A1,B2)", true);
    let text = vec![0x17, 3, 0, 0, b'x', b',', b'y'];
    check(&call(&[text], 0x22, 4), "SUM(\"x,y\")", true);
    let invalid = binary(binary(leaf(0), leaf(1), 0x10), leaf(2), 0x0f);
    check(
        &call(&[paren(invalid.clone())], 0x22, 4),
        "SUM(((A1,B2) C3))",
        false,
    );
    check(
        &binary(invalid, vec![0x1e, 1, 0], 0x03),
        "(A1,B2) C3+1",
        false,
    );
    let invalid_call = call(&[binary(leaf(0), leaf(1), 0x10)], 0x22, 4);
    check(
        &call(&[paren(invalid_call)], 0x22, 4),
        "SUM((SUM((A1,B2))))",
        false,
    );
}

#[test]
fn repeated_reference_operators_never_promote_scalar_or_call_endpoints() {
    for op in [0x0f, 0x10, 0x11] {
        for endpoint in [
            vec![0x1e, 1, 0],
            call(&[leaf(0)], 0x22, 4),
            paren(call(&[leaf(0)], 0x22, 4)),
        ] {
            for (left, right) in [(endpoint.clone(), leaf(1)), (leaf(1), endpoint)] {
                let tokens = binary(left, right, op);
                let decoded = decode_with_context(&tokens, &[], &context(true)).unwrap();
                assert!(!decoded.ordinary_repeat_text);
                assert!(decode_native_table_tokens(&tokens, &[]).is_err());
            }
        }
    }
}

#[test]
fn repeated_reference_operators_preserve_missing_and_mode_errors() {
    for op in [0x0f, 0x10] {
        let tokens = binary(leaf(0), leaf(1), op);
        assert!(
            !decode_with_context(&tokens, &[0], &context(true))
                .unwrap()
                .ordinary_repeat_text
        );
        assert!(
            !decode_array_with_context(&tokens, &[], &context(true))
                .unwrap()
                .ordinary_repeat_text
        );
        assert!(decode_shared_with_context(&tokens, &[], &context(true)).is_err());
        assert!(
            decode_rule_with_context(
                &tokens,
                &[],
                &context(true),
                RuleFormulaKind::Validation {
                    list_formula1: false
                }
            )
            .is_err()
        );
        for bad in [
            vec![op],
            binary(vec![0x16], leaf(0), op),
            binary(leaf(0), vec![0x16], op),
        ] {
            assert!(decode_with_context(&bad, &[], &context(true)).is_err());
            assert!(decode_native_table_tokens(&bad, &[]).is_err());
        }
        // Correct five-byte BIFF8 Ref operands, not truncated Cell8 references.
        let biff = vec![0x24, 0, 0, 0, 0, 0x24, 1, 0, 1, 0, op];
        assert!(
            !decode_with_context(&biff, &[], &context(false))
                .unwrap()
                .ordinary_repeat_text
        );
    }
    for bad in [vec![0x16, 0x15], vec![0x16, 0x19, 0x10, 0, 0]] {
        assert!(decode_with_context(&bad, &[], &context(true)).is_err());
    }
}
