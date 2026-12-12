//! Source-derived controls for literal native self-book names, not evaluation.
use super::*;

pub(super) fn operand(class: u8, xti: u16, ordinal: u16, upper: u16) -> Vec<u8> {
    [
        vec![class],
        xti.to_le_bytes().to_vec(),
        ordinal.to_le_bytes().to_vec(),
        upper.to_le_bytes().to_vec(),
    ]
    .concat()
}

pub(super) fn globals() -> Vec<Vec<u8>> {
    let mut globals = native_local_links(&[(0, 0, 0)]);
    globals.push(native_defined_name("Rate", 0, 0, &[]));
    globals
}

fn check_unresolved(globals: Vec<Vec<u8>>, tokens: &[u8]) {
    let physical = native_formula(tokens, 0, &[]);
    let workbook = parse(&cell8_stream(
        globals,
        vec![physical.clone(), row_repeat(1, 2), row_repeat(2, 3)],
    ));
    for cell in &workbook.sheets[0].cells {
        let formula = cell.formula.as_ref().unwrap();
        assert!(formula.derived_expression.is_none(), "{tokens:?}");
        assert!(formula.attributes.contains_key("expression_decode_error"));
        assert_eq!(formula.attributes["binary_tokens_hex"], hex::encode(tokens));
        assert_eq!(formula.cache.value, Some(CellValue::Number(7.0)));
        assert_eq!(
            cell.binary_source.as_ref().unwrap().raw_hex,
            hex::encode(&physical)
        );
    }
}

#[test]
fn definition_namex_uses_its_load_prefix_and_keeps_unresolved_ordinals_literal() {
    for class in [0x39, 0x59, 0x79] {
        for (label, flags, scope) in [("Other", 0, 0), ("\u{6}", 32, 1), ("\u{7}", 32, 9)] {
            let token = operand(class, 0, 0xffff, 0xffff);
            let controlled = native_control_formula(1, &[0x1d, 1], std::slice::from_ref(&token));
            for definition in [&token, &controlled] {
                for before_links in [false, true] {
                    let mut records = native_local_links(&[(0, 0, 0)]);
                    let record = native_defined_name(label, flags, scope, definition);
                    records.insert(if before_links { 0 } else { 2 }, record);
                    records.push(native_defined_name("Rate", 0, 0, &[]));
                    check_repeated_range_chain_with_globals(
                        records,
                        &native_name_operand(0x43, 2),
                        "Rate",
                        !before_links,
                    );
                }
            }
        }
    }
}

#[test]
fn definition_namex_counts_builtin_visitors_before_its_own_conversion() {
    for (count, prior, eligible) in [
        (16383, true, true),
        (16384, true, false),
        (16384, false, true),
    ] {
        let mut records = native_local_links(&vec![(0, 0, 0); count]);
        let builtin = native_defined_name("\u{6}", 32, u16::MAX, &[0x1e, 1, 0]);
        let target = native_defined_name("Rate", 0, 0, &operand(0x39, 0, 0xffff, 0xffff));
        records.extend(if prior {
            vec![builtin, target]
        } else {
            vec![target, builtin]
        });
        check_repeated_range_chain_with_globals(
            records,
            &native_name_operand(0x43, if prior { 2 } else { 1 }),
            "Rate",
            eligible,
        );
    }
}

#[test]
fn cell8_namex_classes_consume_upper_word_and_work_without_repeated_rows() {
    for class in [0x39, 0x59, 0x79] {
        for upper in [0, 1, u16::MAX] {
            let mut tokens = operand(class, 0, 1, upper);
            tokens.extend([0x1e, 2, 0, 0x03]);
            // This helper compares the chained workbook with a separate
            // ordinary workbook containing no B002 record at all.
            check_repeated_range_chain_with_globals(globals(), &tokens, "[0]!Rate+2", true);
            for ordinal in [0, 2, u16::MAX] {
                check_unresolved(globals(), &operand(class, 0, ordinal, upper));
            }
        }
    }
    let token = operand(0x59, 0, 1, 0xffff);
    for end in 1..token.len() {
        check_unresolved(globals(), &token[..end]);
    }
}

#[test]
fn cell8_namex_uses_physical_name_scope_and_preserves_unusable_slots() {
    let mut globals = native_local_links(&[(9, 0, 0), (0, 0xffff, 0xfffe), (0, 0, 0)]);
    globals.swap(0, 1); // Forward self SUPBOOK is resolved in the final prefix.
    globals.extend([
        native_defined_name("", 0, 0, &[]),
        native_defined_name("계수", 0, 0, &[]),
        native_defined_name("계수", 0, 1, &[]),
        native_defined_name("계수", 0, 2, &[]),
        native_defined_name("MissingScope", 0, 3, &[]),
    ]);
    for (ordinal, expected) in [
        (2, "[0]!계수"),
        (3, "'O''Brien 한글'!계수"),
        (4, "'Last'!계수"),
    ] {
        let tokens = operand(0x59, 1, ordinal, 17);
        let workbook = parse(&native_local_sheet_stream(
            globals.clone(),
            &[("O'Brien 한글", 0), ("Last", 0)],
            vec![native_formula(&tokens, 0, &[]), row_repeat(1, 2)],
        ));
        for cell in &workbook.sheets[0].cells {
            assert_eq!(
                cell.formula.as_ref().unwrap().derived_expression_text(),
                Some(expected)
            );
        }
    }
    for (xti, ordinal) in [(0, 2), (3, 2), (1, 1), (1, 5)] {
        check_unresolved(globals.clone(), &operand(0x59, xti, ordinal, 0));
    }
    // Ordinary Name remains collision-dependent; NameX always qualifies.
    check_repeated_range_chain_with_globals(
        self::globals(),
        &native_name_operand(0x43, 1),
        "Rate",
        true,
    );
}

#[test]
fn cell8_namex_checks_signed_xti_and_all_scope_visitor_capacity() {
    for (count, visitors, eligible) in [
        (16_383, true, true),
        (16_384, true, false),
        (16_385, false, true),
        (32_768, false, true),
        (32_769, false, false),
    ] {
        let mut globals = native_local_links(&vec![(0, 0xffff, 0xffff); count]);
        globals.push(native_defined_name("Rate", 0, 0, &[]));
        if visitors {
            globals.push(native_defined_name("\u{6}", 0x20, u16::MAX, &[0x1e, 1, 0]));
        }
        let tokens = operand(0x59, (count - 1) as u16, 1, 0);
        if eligible {
            check_repeated_range_chain_with_globals(globals, &tokens, "[0]!Rate", true);
        } else {
            check_unresolved(globals, &tokens);
        }
    }
}

#[test]
fn cell8_namex_target_flags_builtins_and_definition_expansion_are_distinct() {
    for (name, flags, scope, expected) in [
        ("Rate", 0, 0, Some("[0]!Rate")),
        ("Rate", 1, 0, Some("[0]!Rate")),
        ("Rate", 8, 0, None),
        ("Rate", 12, 0, Some("[0]!Rate")),
        ("Rate", 0, 2, None),
        ("\u{1}", 0, 0, None),
        ("\u{6}", 0x20, 0, Some("[0]!_xlnm.Print_Area")),
        ("\u{7}", 0x20, 0, Some("[0]!_xlnm.Print_Titles")),
        ("\u{d}", 0x20, 0, Some("[0]!_xlnm._FilterDatabase")),
        ("\u{8}", 0x20, 0, None),
        ("_xlnm.Print_Area", 0, 0, Some("[0]!_xlnm.Print_Area")),
    ] {
        for definition in [&[][..], &[0x1e, 7, 0][..]] {
            let mut globals = native_local_links(&[(0, 0, 0)]);
            globals.push(native_defined_name(name, flags, scope, definition));
            let tokens = operand(0x59, 0, 1, 0);
            if let Some(expected) = expected {
                check_repeated_range_chain_with_globals(globals, &tokens, expected, true);
            } else {
                check_unresolved(globals, &tokens);
            }
        }
    }
}

#[test]
fn cell8_namex_requires_safe_complete_globals_without_gating_plain_formulas() {
    let mut cases = Vec::new();
    let mut late = globals();
    late.swap(1, 2);
    cases.push(late);
    let mut late = globals();
    late.push(record(0x1ae, &[1, 0, 1, 4]));
    cases.push(late);
    for (id, payload) in [
        (0x59, vec![]),
        (0x5a, vec![]),
        (0xb005, vec![0; 16 * 4 + 6 * 4]),
        (0xb00d, vec![]),
        (0x1ae, vec![0, 0, 1, 0x3a]),
    ] {
        let mut globals = globals();
        globals.push(record(id, &payload));
        cases.push(globals);
    }
    for globals in cases {
        check_unresolved(globals.clone(), &operand(0x59, 0, 1, 0));
        check_repeated_range_chain_with_globals(
            globals.clone(),
            &native_name_operand(0x43, 1),
            "Rate",
            true,
        );
        check_repeated_range_chain_with_globals(globals, &native_reference(0, 0xc000), "A1", true);
    }
    for before in [false, true] {
        for definition in [vec![0x18], operand(0x59, 0x8000, 1, 0)] {
            let mut globals = globals();
            globals.insert(
                if before { 2 } else { 3 },
                native_defined_name("Other", 0, 0, &definition),
            );
            check_unresolved(globals, &operand(0x59, 0, if before { 2 } else { 1 }, 0));
        }
    }
    let workbook = parse(&native_local_sheet_stream(
        globals(),
        &[("Sheet", 0), ("Chart", 2)],
        vec![native_formula(&operand(0x59, 0, 1, 0), 0, &[])],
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

#[test]
fn cell8_namex_is_an_argument_but_never_a_named_function_callee() {
    for class in [0x39, 0x59, 0x79] {
        let namex = operand(class, 0, 1, 0);
        for paren in [false, true] {
            let mut tokens = namex.clone();
            if paren {
                tokens.push(0x15);
            }
            tokens.extend([0x1e, 1, 0, 0x22, 2, 255, 0]);
            check_unresolved(globals(), &tokens);
        }
        let tokens = [namex.clone(), vec![0x21, 24, 0]].concat();
        check_repeated_range_chain_with_globals(globals(), &tokens, "ABS([0]!Rate)", true);
        let tokens = [namex.clone(), vec![0x1e, 1, 0, 0x22, 2, 11, 0]].concat();
        check_repeated_range_chain_with_globals(globals(), &tokens, "NPV([0]!Rate,1)", false);
        let call = [
            native_name_operand(0x43, 1),
            namex.clone(),
            vec![0x22, 2, 255, 0],
        ]
        .concat();
        check_repeated_range_chain_with_globals(globals(), &call, "Rate([0]!Rate)", false);
        for left in [true, false] {
            let tokens = if left {
                [call.clone(), namex.clone(), vec![0x03]].concat()
            } else {
                [namex.clone(), call.clone(), vec![0x03]].concat()
            };
            let expected = if left {
                "Rate([0]!Rate)+[0]!Rate"
            } else {
                "[0]!Rate+Rate([0]!Rate)"
            };
            check_repeated_range_chain_with_globals(globals(), &tokens, expected, false);
        }
    }
}

#[test]
fn cell8_namex_repeat_controls_endpoints_and_source_guards_stay_independent() {
    let namex = operand(0x39, 0, 1, 0xffff);
    let choose = native_control_formula(
        100,
        &[0x1e, 1, 0],
        &[namex.clone(), native_name_operand(0x43, 1)],
    );
    let tokens = native_control_formula(1, &[0x1d, 1], &[choose, namex.clone()]);
    let expected = "IF(TRUE,CHOOSE(1,[0]!Rate,Rate),[0]!Rate)";
    check_repeated_range_chain_with_globals(globals(), &tokens, expected, true);
    let mut bad = tokens;
    bad[4] += 1;
    check_repeated_range_chain_with_globals(globals(), &bad, expected, false);
    for (operator, separator) in [(0x11, ":"), (0x10, ","), (0x0f, " ")] {
        for paren in [false, true] {
            let mut leaf = namex.clone();
            if paren {
                leaf.push(0x15);
            }
            let tokens = native_reference_operator(&leaf, &native_reference(0, 0), operator);
            let label = if paren { "([0]!Rate)" } else { "[0]!Rate" };
            let expected = format!("{label}{separator}$A$1");
            check_repeated_range_chain_with_globals(globals(), &tokens, &expected, false);
            let tokens = [tokens, vec![0x21, 24, 0]].concat();
            let expected = if operator == 0x10 {
                format!("({expected})")
            } else {
                expected
            };
            check_repeated_range_chain_with_globals(
                globals(),
                &tokens,
                &format!("ABS({expected})"),
                false,
            );
        }
    }
    for (flags, tail) in [(4, vec![]), (8, vec![]), (0x8000, vec![]), (0, vec![0])] {
        let workbook = parse(&cell8_stream(
            globals(),
            vec![native_formula(&namex, flags, &tail), row_repeat(1, 2)],
        ));
        let cells = &workbook.sheets[0].cells;
        assert_eq!(
            cells[0].formula.as_ref().unwrap().derived_expression_text(),
            Some("[0]!Rate")
        );
        assert!(
            cells[1]
                .formula
                .as_ref()
                .unwrap()
                .derived_expression
                .is_none()
        );
        assert_eq!(
            cells[0].formula.as_ref().unwrap().cache,
            cells[1].formula.as_ref().unwrap().cache
        );
    }
    check_repeated_group_exclusions(globals(), &namex);
}

#[test]
fn cell8_namex_mixed_names_and_local_references_reach_queries_and_exports() {
    let tokens = [
        operand(0x79, 0, 1, 0xffff),
        native_name_operand(0x43, 1),
        vec![0x03],
        native_local_reference(0x5a, 0, 0, 0xc000),
        vec![0x03],
    ]
    .concat();
    let expected = "[0]!Rate+Rate+'검증'!A1";
    check_repeated_range_chain_with_globals(globals(), &tokens, expected, true);
    check_repeated_bounded_query_with_globals(globals(), &tokens, expected);
    check_repeated_query_evidence_with_globals(globals(), &tokens, expected);
}
