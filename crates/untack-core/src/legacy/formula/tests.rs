use super::*;

mod native_import;
mod structured_errors;

fn decoded(tokens: &[u8], cell8: bool) -> Result<String, String> {
    decode(
        tokens,
        cell8,
        CellAddress::new(10, 5).unwrap(),
        &[],
        &[],
        &[],
    )
}
fn from_hex(hex: &str) -> Vec<u8> {
    hex.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|bytes| u8::from_str_radix(std::str::from_utf8(bytes).unwrap(), 16).unwrap())
        .collect()
}
fn int(value: u16) -> Vec<u8> {
    let mut result = vec![0x1e];
    result.extend(value.to_le_bytes());
    result
}

#[test]
fn native_table_tokens_render_reference_free_expressions_without_evaluation() {
    for (hex, expected) in [
        ("1e01001e0200031e030005", "(1+2)*3"),
        ("1e01001e0200031314", "-(1+2)%"),
        ("1e010015", "(1)"),
        ("1e010019100000", "SUM(1)"),
        ("1e01001e020042020400", "SUM(1,2)"),
        ("1e0100411800", "ABS(1)"),
        ("1d011e02001642030100", "IF(TRUE,2,)"),
        ("1c07", "#DIV/0!"),
        ("1d00", "FALSE"),
        ("1e01001e000006", "1/0"),
    ] {
        assert_eq!(
            decode_native_table_tokens(&from_hex(hex), &[]).unwrap(),
            expected
        );
    }
    // Native strings have a u16 count; opcode-looking bytes inside them are data.
    let value = format!("{}가😀\"9", "x".repeat(256));
    let utf16: Vec<_> = value.encode_utf16().collect();
    let mut tokens = vec![0x17];
    tokens.extend((utf16.len() as u16).to_le_bytes());
    tokens.push(1);
    tokens.extend(utf16.into_iter().flat_map(u16::to_le_bytes));
    assert_eq!(
        decode_native_table_tokens(&tokens, &[]).unwrap(),
        format!("\"{}\"", value.replace('"', "\"\""))
    );
}

#[test]
fn native_table_arrays_use_native_widths_and_consume_exact_auxiliary_bytes() {
    let extra =
        from_hex("01000100000001000000000000f83f040100000000000000100700000000000000020200004122");
    for class in [0x40, 0x60] {
        let mut tokens = [0; 8];
        tokens[0] = class;
        assert_eq!(
            decode_native_table_tokens(&tokens, &extra).unwrap(),
            "{1.5,TRUE;#DIV/0!,\"A\"\"\"}"
        );
        for end in 0..extra.len() {
            assert!(decode_native_table_tokens(&tokens, &extra[..end]).is_err());
        }
        let mut trailing = extra.clone();
        trailing.push(0);
        assert!(
            decode_native_table_tokens(&tokens, &trailing)
                .unwrap_err()
                .contains("unconsumed")
        );
    }
    assert!(decode_native_table_tokens(&from_hex("2000000000000000"), &extra).is_err());
    for value in [
        "000000000000000000",
        "040200000000000000",
        "10ff00000000000000",
        "01000000000000f87f",
        "0201000100d8",
    ] {
        assert!(
            decode_native_table_tokens(
                &from_hex("6000000000000000"),
                &from_hex(&format!("000000000000{value}"))
            )
            .is_err()
        );
    }
}

#[test]
fn native_table_ordinary_references_preserve_flags_without_an_origin_or_sheet_catalog() {
    let reference = |opcode: u8, row: u32, flags: u16| {
        [
            vec![opcode],
            row.to_le_bytes().to_vec(),
            flags.to_le_bytes().to_vec(),
        ]
        .concat()
    };
    let area = |opcode: u8, first_flags: u16, last_flags: u16| {
        [
            vec![opcode],
            4u32.to_le_bytes().to_vec(),
            8u32.to_le_bytes().to_vec(),
            first_flags.to_le_bytes().to_vec(),
            last_flags.to_le_bytes().to_vec(),
        ]
        .concat()
    };
    for class in [0, 0x20, 0x40] {
        let cell = reference(0x24 + class, 1_048_575, 16_383);
        let range = area(0x25 + class, 1, 3);
        assert_eq!(
            decode_native_table_tokens(&cell, &[]).unwrap(),
            "$XFD$1048576"
        );
        assert_eq!(
            decode_native_table_tokens(&range, &[]).unwrap(),
            "$B$5:$D$9"
        );
        let formula = [
            range.clone(),
            from_hex("42010400"),
            cell.clone(),
            vec![0x03],
        ]
        .concat();
        assert_eq!(
            decode_native_table_tokens(&formula, &[]).unwrap(),
            "SUM($B$5:$D$9)+$XFD$1048576"
        );
        for origin in [
            CellAddress::new(1, 1).unwrap(),
            CellAddress::new(900, 700).unwrap(),
        ] {
            let sheets = vec!["Unrelated sheet".into()];
            let mut ctx = context(true);
            ctx.origin = origin;
            ctx.sheet_names = &sheets;
            assert_eq!(
                decode_mode(&formula, &[], &ctx, FormulaMode::TableTokens)
                    .unwrap()
                    .expression,
                "SUM($B$5:$D$9)+$XFD$1048576"
            );
        }
        for (flags, first_text) in [
            (0, "$B$5"),
            (0x4000, "B$5"),
            (0x8000, "$B5"),
            (0xc000, "B5"),
        ] {
            let reference = reference(0x24 + class, 4, 1 | flags);
            assert_eq!(
                decode_native_table_tokens(&reference, &[]).unwrap(),
                first_text
            );
            for (last_flags, last_text) in [
                (0, "$D$9"),
                (0x4000, "D$9"),
                (0x8000, "$D9"),
                (0xc000, "D9"),
            ] {
                let area = area(0x25 + class, 1 | flags, 3 | last_flags);
                let expected = format!("{first_text}:{last_text}");
                for origin in [
                    CellAddress::new(1, 1).unwrap(),
                    CellAddress::new(900, 700).unwrap(),
                    CellAddress::new(1_048_576, 16_384).unwrap(),
                ] {
                    let sheets = vec!["Unrelated sheet".into()];
                    let mut ctx = context(true);
                    ctx.origin = origin;
                    ctx.sheet_names = &sheets;
                    for (tokens, expected) in [(&reference, first_text), (&area, expected.as_str())]
                    {
                        assert_eq!(
                            decode_mode(tokens, &[], &ctx, FormulaMode::TableTokens)
                                .unwrap()
                                .expression,
                            expected
                        );
                        for end in 0..tokens.len() {
                            assert!(decode_native_table_tokens(&tokens[..end], &[]).is_err());
                        }
                    }
                }
            }
        }
        for tokens in [&cell, &range] {
            for end in 0..tokens.len() {
                assert!(decode_native_table_tokens(&tokens[..end], &[]).is_err());
            }
        }
        assert!(decode_native_table_tokens(&reference(0x24 + class, 1_048_576, 0), &[]).is_err());
        let mut bad_area = range;
        bad_area[5..9].copy_from_slice(&1_048_576u32.to_le_bytes());
        assert!(decode_native_table_tokens(&bad_area, &[]).is_err());
    }
}

#[test]
fn native_table_tokens_reject_context_dependencies_and_partial_expressions() {
    for kind in [0x23, 0x39, 0x3a, 0x3b, 0x3c, 0x3d] {
        for class in [0, 0x20, 0x40] {
            let mut tokens = int(42);
            tokens.push(kind + class);
            tokens.extend([0; 24]);
            assert!(
                decode_native_table_tokens(&tokens, &[])
                    .unwrap_err()
                    .contains("outside the unbound")
            );
        }
    }
    for hex in [
        "",
        "16",
        "03",
        "1e01001e0200", // Empty, missing or invalid RPN.
        "1d02",
        "1fff0000000000f87f",
        "1701000100d8", // Invalid literal.
        "0100000000",
        "0200000000",
        "1800", // Shared/group/structured tokens.
        "1e01001e02000f",
        "1e01001e020010",
        "1e01001e020011", // Reference operators.
        "1e010019030000",
        "1e010019180100", // Unsupported mixed attribute masks.
        "1e01004201ff00",
        "42000080",
        "4200fe7f", // Named, macro, unknown calls.
        "1e010042010100",
        "4200a900",
        "4200b700",
        "42004101", // Native arities.
    ] {
        assert!(
            decode_native_table_tokens(&from_hex(hex), &[]).is_err(),
            "{hex}"
        );
    }
    assert!(decode_native_table_tokens(&int(1), &[0]).is_err());
    assert!(decode_native_table_tokens(&int(1).repeat(1025), &[]).is_err());
}

#[test]
fn native_table_error_and_absolute_offset_payloads_require_complete_operands() {
    for class in [0, 0x20, 0x40] {
        for (kind, width) in [(0x2a, 6), (0x2b, 12), (0x2c, 6), (0x2d, 12)] {
            let tokens = [vec![kind + class], vec![0; width]].concat();
            assert!(decode_native_table_tokens(&tokens, &[]).is_ok());
            for end in 0..tokens.len() {
                assert!(decode_native_table_tokens(&tokens[..end], &[]).is_err());
            }
            assert!(decode_native_table_tokens(&[tokens, int(1)].concat(), &[]).is_err());
        }
    }
}

#[test]
fn arithmetic_preserves_precedence_and_right_association() {
    assert_eq!(
        decoded(&from_hex("1e01001e0200031e030005"), false).unwrap(),
        "(1+2)*3"
    );
    assert_eq!(
        decoded(&from_hex("1e01001e02001e03000404"), false).unwrap(),
        "1-(2-3)"
    );
    assert_eq!(
        decoded(&from_hex("1e01001e0200031314"), false).unwrap(),
        "-(1+2)%"
    );
    assert_eq!(decoded(&from_hex("1e01001e02000c"), false).unwrap(), "1>=2");
    assert_eq!(decoded(&from_hex("1e01001e02000d"), false).unwrap(), "1>2");
}

#[test]
fn biff_references_keep_independent_absolute_flags_and_class_bits() {
    for (token, flags, expected) in [
        (0x24, 0, "$B$5"),
        (0x44, 0x4000, "B$5"),
        (0x64, 0x8000, "$B5"),
        (0x44, 0xc000, "B5"),
    ] {
        let mut bytes = vec![token, 4, 0];
        bytes.extend((flags | 1_u16).to_le_bytes());
        assert_eq!(decoded(&bytes, false).unwrap(), expected);
    }
}

#[test]
fn biff_relative_offset_references_wrap_on_the_biff_grid() {
    assert_eq!(decoded(&from_hex("4cfffffec0"), false).unwrap(), "C9");
    assert!(
        decode(
            &from_hex("4cffffffffff"),
            false,
            CellAddress::new(1, 1).unwrap(),
            &[],
            &[],
            &[]
        )
        .is_err()
    );
    assert_eq!(
        decode(
            &from_hex("4cffffffc0"),
            false,
            CellAddress::new(1, 1).unwrap(),
            &[],
            &[],
            &[]
        )
        .unwrap(),
        "IV65536"
    );
    assert!(decoded(&from_hex("4c000000c0"), true).is_err());
}

#[test]
fn cell8_row_width_and_areas_are_distinct_from_biff8() {
    assert_eq!(decoded(&from_hex("440500000005c0"), true).unwrap(), "F6");
    assert_eq!(
        decoded(&from_hex("25040000000c0000000140078042010400"), true).unwrap(),
        "SUM(B$5:$H13)"
    );
    assert_eq!(
        decoded(&from_hex("2504000c000140078042010400"), false).unwrap(),
        "SUM(B$5:$H13)"
    );
    assert_eq!(
        decoded(&from_hex("44ffff0f00ff3f"), true).unwrap(),
        "$XFD$1048576"
    );
    assert!(decoded(&from_hex("44000010000000"), true).is_err());
    assert!(decoded(&from_hex("4400000001"), false).is_err());
}

#[test]
fn strings_use_dialect_counts_and_escape_embedded_quotes() {
    assert_eq!(
        decoded(&from_hex("1703000154d6a5c788d4"), true).unwrap(),
        "\"화장품\""
    );
    assert_eq!(
        decoded(&[0x17, 3, 0, b'a', b'"', b'b'], false).unwrap(),
        "\"a\"\"b\""
    );
    assert_eq!(decoded(&[0x17, 1, 0, 0, 0xe9], true).unwrap(), "\"é\"");
    // The vendor's incoming formula-token reader places rich/ext lengths
    // before characters and their payloads after characters, unlike SST.
    assert_eq!(
        decoded(
            &[
                0x17, 1, 0, 0x0d, 1, 0, 2, 0, 0, 0, b'A', 0, 0, 0, 0, 0, 0x12, 0x34
            ],
            true
        )
        .unwrap(),
        "\"A\""
    );
    assert!(decoded(&[0x17, 1, 1, 0x00, 0xd8], false).is_err());
    assert!(decoded(&[0x17, 1, 4, b'x'], false).is_err());
}

#[test]
fn fixed_and_variable_common_functions_use_known_arity() {
    for (index, count, expected) in [
        (0, 2, "COUNT(1,2)"),
        (4, 2, "SUM(1,2)"),
        (5, 2, "AVERAGE(1,2)"),
        (6, 2, "MIN(1,2)"),
        (7, 2, "MAX(1,2)"),
        (102, 4, "VLOOKUP(1,2,3,4)"),
        (344, 2, "SUBTOTAL(1,2)"),
    ] {
        let mut tokens = Vec::new();
        for value in 1..=count {
            tokens.extend(int(value));
        }
        tokens.extend([0x42, count as u8]);
        tokens.extend((index as u16).to_le_bytes());
        assert_eq!(decoded(&tokens, true).unwrap(), expected);
    }
    assert_eq!(
        decoded(&from_hex("1e01001e0200411b00"), false).unwrap(),
        "ROUND(1,2)"
    );
    assert_eq!(
        decoded(&from_hex("1e01001e0200415a01"), false).unwrap(),
        "COUNTIF(1,2)"
    );
    assert!(decoded(&from_hex("1e010042016600"), false).is_err());
    assert!(decoded(&from_hex("1e0100410400"), false).is_err());
}

#[test]
fn pivot_and_cell_functions_preserve_arguments_and_validate_wire_arity() {
    assert_eq!(
        decoded(
            &from_hex("2404000100170c004d656d6265725b416e6e615d42026601"),
            false
        )
        .unwrap(),
        "GETPIVOTDATA($B$5,\"Member[Anna]\")"
    );
    for cell8 in [false, true] {
        for (index, name) in [(185u16, "GET.CELL"), (358, "GETPIVOTDATA")] {
            for count in 0..=31 {
                let mut tokens = Vec::new();
                for n in 1..=count {
                    tokens.extend(int(n));
                }
                tokens.extend([0x42, count as u8]);
                tokens.extend(index.to_le_bytes());
                let valid = if index == 185 {
                    (1..=2).contains(&count)
                } else {
                    matches!(
                        count,
                        2 | 3 | 4 | 6 | 8 | 10 | 12 | 14 | 16 | 18 | 20 | 22 | 24 | 26 | 28 | 30
                    )
                };
                if valid {
                    let args = (1..=count)
                        .map(|n| n.to_string())
                        .collect::<Vec<_>>()
                        .join(",");
                    assert_eq!(decoded(&tokens, cell8).unwrap(), format!("{name}({args})"));
                } else {
                    assert!(
                        decoded(&tokens, cell8)
                            .unwrap_err()
                            .contains("argument count")
                    );
                }
            }
            let mut fixed = int(1);
            fixed.extend([0x41]);
            fixed.extend(index.to_le_bytes());
            assert!(
                decoded(&fixed, cell8)
                    .unwrap_err()
                    .contains("fixed-function token")
            );
            assert!(
                decoded(&[0x42, 2, index as u8, (index >> 8) as u8], cell8)
                    .unwrap_err()
                    .contains("underflow")
            );
            assert!(decoded(&[0x42, 2, index as u8], cell8).is_err());
            // Setting the command-table bit must not reuse the Ftab name.
            let mut command = int(1).repeat(2);
            command.extend([0x42, 2, index as u8, ((index >> 8) as u8) | 0x80]);
            assert!(decoded(&command, cell8).is_err());
        }
        assert_eq!(
            decode_defined_name(&from_hex("1e3f006201b900"), cell8, &[], &[]).unwrap(),
            "GET.CELL(63)"
        );
    }
}

#[test]
fn genuine_biff4_functions_keep_original_ids_arity_strings_and_areas() {
    // Unchanged Apache OpenOffice formula_import_biff4.xlw, Functions
    // K32, K37, K43, K77, K88, K103. Names/arities: primary §§3.11.2–3.
    for (tokens, expected) in [
        ("19010000170673797374656d41f400", "INFO(\"system\")"),
        ("1e02001e01001e01001e01004204f700", "DB(2,1,1,1)"),
        ("1f000000000000e03f1e01001e010042031001", "BETAINV(0.5,1,1)"),
        (
            "6506000700050565060007000505413201",
            "CHITEST($F$7:$F$8,$F$7:$F$8)",
        ),
        ("1e01001e01001e010042033d01", "PROB(1,1,1)"),
        ("1e01001e0200414c01", "TINV(1,2)"),
    ] {
        assert_eq!(
            decode_older(
                &from_hex(tokens),
                &[],
                &context(false),
                4,
                false,
                &mut |bytes| String::from_utf8(bytes.to_vec()).map_err(|error| error.to_string())
            )
            .unwrap()
            .expression,
            expected
        );
    }
    // DB requires at least four arguments; BETAINV permits three to five.
    for tokens in ["1e01004201f700", "1e01001e010042021001"] {
        assert!(
            decode_older(
                &from_hex(tokens),
                &[],
                &context(false),
                4,
                false,
                &mut |_| unreachable!()
            )
            .err()
            .unwrap()
            .contains("argument count")
        );
    }
}

#[test]
fn observed_biff_functions_keep_documented_ids_and_argument_counts() {
    // Apache POI FormulaEvalTestData.xls original EverythingTests cells
    // D264, D476, D488, D1096, D1376 and D1384, respectively.
    for (tokens, expected) in [
        ("44080001c044070001c0411401", "COMBIN(B9,B8)"),
        ("4406001ac0410501", "ERROR.TYPE(AA7)"),
        ("44060001c0411701", "EVEN(B7)"),
        (
            "1e0200194000011e0500194000011d01412c01",
            "POISSON(2,5,TRUE)",
        ),
        (
            "650600090001c002c06507000a0002c003c0413001",
            "SUMX2MY2(B7:C10,C8:D11)",
        ),
        (
            "650600090001c001c0650600090002c002c0412f01",
            "SUMXMY2(B7:B10,C7:C10)",
        ),
    ] {
        assert_eq!(decoded(&from_hex(tokens), false).unwrap(), expected);
    }
    for (index, minimum, maximum) in [
        (204, 1, 2),
        (252, 2, 2),
        (261, 1, 1),
        (269, 1, 30),
        (276, 2, 2),
        (279, 1, 1),
        (285, 2, 2),
        (288, 2, 2),
        (298, 1, 1),
        (300, 3, 3),
        (303, 2, 2),
        (304, 2, 2),
        (305, 2, 2),
        (311, 2, 2),
        (315, 2, 2),
    ] {
        let (_, observed_minimum, observed_maximum) = function(index).unwrap();
        assert_eq!((observed_minimum, observed_maximum), (minimum, maximum));
        for count in [minimum - 1, maximum + 1] {
            let mut tokens = int(1).repeat(count);
            tokens.extend([0x42, count as u8]);
            tokens.extend(index.to_le_bytes());
            assert!(
                decoded(&tokens, false)
                    .unwrap_err()
                    .contains("argument count")
            );
        }
    }
    assert!(decoded(&from_hex("1e0100410d01"), false).is_err());
    assert!(decoded(&from_hex("1e01004201fe7f"), false).is_err());
    // Original 60405.xls Macro1 A4/B3: Cetab PATTERNS must not be
    // confused with Ftab ERROR, which shares the low function number.
    assert_eq!(
        decoded(&from_hex("1e01001e00001e02001d0142045480"), false).unwrap(),
        "PATTERNS(1,0,2,TRUE)"
    );
    assert_eq!(
        decoded(&from_hex("1704004d79574242012381"), false).unwrap(),
        "WORKBOOK.SELECT(\"MyWB\")"
    );
    assert_eq!(
        decoded(&from_hex("170800525b315d435b305d21ee00214f00413500"), false).unwrap(),
        "GOTO(ABSREF(\"R[1]C[0]\",LAST.ERROR()))"
    );
}

#[test]
fn natural_language_range_pairs_preserve_area_flags_and_operand_order() {
    let mut names = vec!["Unused".into(); 23];
    names[22] = "Profit".into();
    let ctx = FormulaContext {
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(false)
    };
    assert_eq!(
        decode_with_context(
            &from_hex("491500180a00000c8025010003000c000c0023170000000f"),
            &[],
            &ctx
        )
        .unwrap()
        .expression,
        "$M$2:$M$4 Profit"
    );
    for class in [0x25, 0x45, 0x65] {
        for flags in [0u16, 0x4000, 0x8000, 0xc000] {
            let mut tokens = from_hex("180a00000c0025010003000c000c00");
            tokens[4..6].copy_from_slice(&(12 | flags).to_le_bytes());
            tokens[6] = class;
            for mode in [FormulaMode::Cell, FormulaMode::Array] {
                assert_eq!(
                    decode_mode(&tokens, &[], &context(false), mode)
                        .unwrap()
                        .expression,
                    "$M$2:$M$4"
                );
            }
            tokens[11..13].copy_from_slice(&(12 | flags).to_le_bytes());
            tokens[13..15].copy_from_slice(&(12 | flags).to_le_bytes());
            let first = reference(1, 12 | flags, false, false, context(false).origin).unwrap();
            let last = reference(3, 12 | flags, false, false, context(false).origin).unwrap();
            assert_eq!(decoded(&tokens, false).unwrap(), format!("{first}:{last}"));
        }
    }
    // Labels on either side, including the final BIFF8 row and column.
    for (tokens, expected) in [
        ("180a04000c0025010003000c000c00", "$M$2:$M$4"),
        ("180a01000000250100010001000300", "$B$2:$D$2"),
        ("180a01000400250100010001000300", "$B$2:$D$2"),
        ("180afeffff0025ffffffffff00ff00", "$IV$65536:$IV$65536"),
    ] {
        assert_eq!(decoded(&from_hex(tokens), false).unwrap(), expected);
    }
    for class in [0x2b, 0x4b, 0x6b] {
        let mut tokens = from_hex("180a00000c002bffffffffffffffff");
        tokens[6] = class;
        assert_eq!(decoded(&tokens, false).unwrap(), "#REF!");
    }
}

#[test]
fn natural_language_pairs_reject_malformed_contexts_and_scope_crossings() {
    let valid = from_hex("180a00000c8025010003000c000c00");
    for end in 0..valid.len() {
        assert!(decoded(&valid[..end], false).is_err());
    }
    for (index, value) in [
        (1, 0x0b),
        (5, 0x01),
        (6, 0x24),
        (6, 0x2d),
        (6, 0xa5),
        (7, 5),
        (9, 0),
        (11, 11),
        (13, 13),
    ] {
        let mut bad = valid.clone();
        bad[index] = value;
        assert!(decoded(&bad, false).is_err(), "{index} {value}");
    }
    // The same bytes have a distinct Cell8 import conversion: its compact
    // label sets column-relative flags on the resulting ordinary area.
    assert_eq!(decoded(&valid, true).unwrap(), "M$2:M$4");
    for mode in [
        FormulaMode::Name,
        FormulaMode::Shared,
        FormulaMode::RuleConstants,
        FormulaMode::Rule(RuleFormulaKind::Validation {
            list_formula1: true,
        }),
        FormulaMode::Rule(RuleFormulaKind::Validation {
            list_formula1: false,
        }),
    ] {
        assert!(decode_mode(&valid, &[], &context(false), mode).is_err());
    }
    for end in 1..valid.len() {
        let mut tokens = vec![0x29, end as u8, 0];
        tokens.extend(&valid);
        tokens.extend(from_hex("2401000c0011"));
        assert!(decoded(&tokens, false).is_err());
    }
    // The pair produces one operand, never a separate label operand.
    let mut bad = valid.clone();
    bad.push(0x0f);
    assert!(decoded(&bad, false).unwrap_err().contains("underflow"));
}

#[test]
fn original_biff_memory_annotations_preserve_reference_expressions() {
    // FormulaEvalTestData.xls EverythingTests D47/E47/G47/D75/E75.
    for (tokens, extra, expected) in [
        (
            "46101a05131300250800080006c00ac02506000b0008c008c00f",
            "01000800080008000800",
            "G9:K9 I7:I12",
        ),
        (
            "26701a05131300250000ffff07400740250700070007c008c00f19100000",
            "01000700070007000700",
            "SUM(H$1:H$65536 H8:I8)",
        ),
        (
            "4700000000190024070003c024060004c0151124090004c01524080005c0110f",
            "",
            "D8:(E7) (E10):F9",
        ),
        (
            "46701c05130c0024470001c015244d0001c011",
            "010047004d0001000100",
            "(B72):B78",
        ),
        (
            "26901c05130c0024060009c024070008c0151119100000",
            "01000600070008000900",
            "SUM(J7:(I8))",
        ),
    ] {
        let extra = from_hex(extra);
        let result = decode_with_context(&from_hex(tokens), &extra, &context(false)).unwrap();
        assert_eq!(result.expression, expected);
        assert_eq!(result.extra_bytes_used, extra.len());
    }
    // RangePtg.xls Sheet1!B4: variable memory expression containing a name.
    let names = ["NamedRange".into()];
    let ctx = FormulaContext {
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(false)
    };
    assert_eq!(
        decode_with_context(&from_hex("290b00230100000024010001c01119100000"), &[], &ctx)
            .unwrap()
            .expression,
        "SUM(NamedRange:B2)"
    );
}

#[test]
fn memory_expressions_validate_spans_operands_caches_and_modes() {
    let body = from_hex("2400000000240100010011");
    for kind in [0x26, 0x27, 0x28, 0x29] {
        for class in [0x20, 0x40, 0x60] {
            let mut tokens = vec![(kind & 0x1f) | class];
            if kind != 0x29 {
                tokens.extend([0, 0, 0, 0]);
            }
            let count_at = tokens.len();
            tokens.extend((body.len() as u16).to_le_bytes());
            tokens.extend(&body);
            let extra = if kind == 0x26 { vec![0, 0] } else { vec![] };
            for mode in [FormulaMode::Cell, FormulaMode::Array] {
                assert_eq!(
                    decode_mode(&tokens, &extra, &context(false), mode)
                        .unwrap()
                        .expression,
                    "$A$1:$B$2"
                );
            }
            assert!(decode_mode(&tokens, &extra, &context(false), FormulaMode::Name).is_err());
            assert!(decode_mode(&tokens, &extra, &context(false), FormulaMode::Shared).is_err());
            // BIFF8 references/cache bytes cannot masquerade as native widths.
            assert!(decode_with_context(&tokens, &extra, &context(true)).is_err());
            for size in [0, body.len() - 1, body.len() + 1] {
                let mut malformed = tokens.clone();
                malformed[count_at..count_at + 2].copy_from_slice(&(size as u16).to_le_bytes());
                assert!(decode_with_context(&malformed, &extra, &context(false)).is_err());
            }
            // cce may end at a token boundary yet omit its reference operator.
            let mut malformed = tokens.clone();
            malformed[count_at] -= 1;
            assert!(decode_with_context(&malformed, &extra, &context(false)).is_err());
        }
    }
    // A memory span cannot borrow a reference from its enclosing expression.
    assert!(decoded(&from_hex("2400000000290600240100010011"), false).is_err());
    // Scalar values cannot replace either reference operand.
    assert!(decoded(&from_hex("2907001e01001e020011"), false).is_err());
    // The declared end falls inside a reference token.
    assert!(decoded(&from_hex("2904002400000000240100010011"), false).is_err());
    let tokens = from_hex("26000000000b002400000000240100010011");
    for extra in [
        "",
        "01",
        "0100000000000000",
        "ffff",
        "01000100000000000000",
        "01000000000000010001",
    ] {
        assert!(
            decode_with_context(&tokens, &from_hex(extra), &context(false)).is_err(),
            "{extra}"
        );
    }
    let mut invalid_error = tokens.clone();
    invalid_error[0] = 0x27;
    invalid_error[1] = 0xff;
    assert!(decode_with_context(&invalid_error, &[], &context(false)).is_err());
}

#[test]
fn variable_memory_supports_nested_reference_scopes_and_name_mode() {
    // Two absolute 3-D references are allowed in a NAME's MemFunc, while
    // ordinary 2-D refs remain forbidden by NameParsedFormula.
    let body = from_hex("3a0000000000003a00000100010011");
    let sheets = ["Sheet1".into()];
    let ctx = FormulaContext {
        sheet_names: &sheets,
        extern_sheets: &[Some(0)],
        ..context(false)
    };
    let mut tokens = vec![0x29, body.len() as u8, 0];
    tokens.extend(&body);
    assert_eq!(
        decode_defined_name_with_context(&tokens, &[], &ctx)
            .unwrap()
            .expression,
        "'Sheet1'!$A$1:'Sheet1'!$B$2"
    );

    let nested = from_hex("291400290b002400000000240100010011240200020011");
    assert_eq!(decoded(&nested, false).unwrap(), "$A$1:$B$2:$C$3");
    // A redundant wrapper is not itself a binary-reference-expression.
    assert!(decoded(&from_hex("290e00290b002400000000240100010011"), false).is_err());
    // A nonvariable mem token cannot contain a nested mem expression.
    assert!(
        decoded(
            &from_hex("28000000001300290b002400000000240100010011240200020011"),
            false
        )
        .is_err()
    );
    // cce must end at the reference operator, not a later annotation.
    assert!(decoded(&from_hex("290f00240000000024010001001119400001"), false).is_err());
    // A nested expression cannot overrun its enclosing cce.
    assert!(decoded(&from_hex("290d00290b002400000000240100010011"), false).is_err());
}

#[test]
fn memory_and_array_ancillary_data_follow_token_order() {
    let memory = from_hex("26000000000b002400000000240100010011");
    let memory_extra = from_hex("01000000010000000100");
    let array = from_hex("6000000000000000");
    let array_extra = from_hex("00000001000000000000f03f");
    for reverse in [false, true] {
        let (first, second, first_extra, second_extra, expected) = if reverse {
            (
                &array,
                &memory,
                &array_extra,
                &memory_extra,
                "SUM({1},$A$1:$B$2)",
            )
        } else {
            (
                &memory,
                &array,
                &memory_extra,
                &array_extra,
                "SUM($A$1:$B$2,{1})",
            )
        };
        let mut tokens = first.clone();
        tokens.extend(second);
        tokens.extend([0x42, 2, 4, 0]);
        let mut extra = first_extra.clone();
        extra.extend(second_extra);
        let result = decode_with_context(&tokens, &extra, &context(false)).unwrap();
        assert_eq!(result.expression, expected);
        assert_eq!(result.extra_bytes_used, extra.len());
    }
}

fn native_reference(row: u32, column: u16) -> Vec<u8> {
    [
        vec![0x24],
        row.to_le_bytes().to_vec(),
        column.to_le_bytes().to_vec(),
    ]
    .concat()
}

fn native_memory(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut tokens = vec![kind];
    if kind & 0x1f != 9 {
        tokens.extend([0xff; 4]); // Cached prefix, never a formula operand.
    }
    tokens.extend((body.len() as u16).to_le_bytes());
    tokens.extend(body);
    tokens
}

#[test]
fn broken_references_keep_their_class_inside_memory_expressions() {
    let sheets = ["Sheet1".into()];
    for cell8 in [false, true] {
        for deleted in [false, true] {
            let ctx = FormulaContext {
                sheet_names: &sheets,
                extern_sheets: &[Some(0)],
                deleted_sheets: &[deleted],
                ..context(cell8)
            };
            for kind in [0x2a, 0x2b, 0x3a, 0x3b, 0x3c, 0x3d] {
                let three_d = kind >= 0x3a;
                let area = kind & 1 != 0;
                let error = matches!(kind, 0x2a | 0x2b | 0x3c | 0x3d);
                let width = if cell8 { 6 } else { 4 } * if area { 2 } else { 1 };
                for class in [0, 0x20, 0x40] {
                    let mut operand = vec![kind + class];
                    if three_d {
                        operand.extend([0, 0]);
                    }
                    operand.extend(vec![if error { 0xff } else { 0 }; width]);
                    for (op, separator) in [(0x0f, " "), (0x10, ","), (0x11, ":")] {
                        let body = [operand.clone(), operand.clone(), vec![op]].concat();
                        let tokens = native_memory(0x29, &body);
                        let result = decode_with_context(&tokens, &[], &ctx);
                        if class != 0 {
                            assert!(
                                result
                                    .err()
                                    .unwrap()
                                    .contains("requires reference operands")
                            );
                            continue;
                        }
                        let prefix = if !three_d {
                            ""
                        } else if deleted {
                            "#REF!"
                        } else {
                            "'Sheet1'!"
                        };
                        let local = if error {
                            "#REF!"
                        } else if area {
                            "$A$1:$A$1"
                        } else {
                            "$A$1"
                        };
                        let text = if error && deleted {
                            local.into()
                        } else {
                            format!("{prefix}{local}")
                        };
                        assert_eq!(
                            result.unwrap().expression,
                            format!("{text}{separator}{text}")
                        );
                        if three_d {
                            assert!(decode_defined_name_with_context(&tokens, &[], &ctx).is_ok());
                        } else {
                            assert!(decode_defined_name_with_context(&tokens, &[], &ctx).is_err());
                        }
                        for end in 0..tokens.len() {
                            assert!(decode_with_context(&tokens[..end], &[], &ctx).is_err());
                        }
                        // A scalar #REF! error cannot substitute for a reference operand.
                        let scalar =
                            native_memory(0x29, &[operand.clone(), vec![0x1c, 0x17, op]].concat());
                        assert!(
                            decode_with_context(&scalar, &[], &ctx)
                                .err()
                                .unwrap()
                                .contains("requires reference operands")
                        );
                        let short =
                            native_memory(0x29, &[operand.clone(), operand.clone()].concat());
                        assert!(decode_with_context(&short, &[], &ctx).is_err());
                    }
                }
            }
        }
    }
}

#[test]
fn older_reference_errors_preserve_classes_and_dialect_widths() {
    let sheets = ["Sheet1".into()];
    let ctx = FormulaContext {
        sheet_names: &sheets,
        ..context(false)
    };
    for version in 2..=5 {
        for kind in [0x2a, 0x2b, 0x3c, 0x3d] {
            if version != 5 && kind >= 0x3c {
                continue;
            }
            for class in [0, 0x20, 0x40] {
                let mut operand = vec![kind + class];
                if kind >= 0x3c {
                    operand.extend([0xff, 0xff]); // local EXTERNSHEET -1
                    operand.extend([0; 12]); // unused eight bytes and first/last sheet 0
                }
                operand.extend(vec![0xff; if kind & 1 != 0 { 6 } else { 3 }]);
                let body = [operand.clone(), operand, vec![0x10]].concat();
                let mut tokens = vec![0x29, body.len() as u8];
                if version != 2 {
                    tokens.push(0);
                }
                tokens.extend(body);
                let result =
                    decode_older(&tokens, &[], &ctx, version, false, &mut |_| unreachable!());
                if class == 0 {
                    assert_eq!(
                        result.unwrap().expression,
                        if kind >= 0x3c {
                            "'Sheet1'!#REF!,'Sheet1'!#REF!"
                        } else {
                            "#REF!,#REF!"
                        }
                    );
                    for end in 0..tokens.len() {
                        assert!(
                            decode_older(
                                &tokens[..end],
                                &[],
                                &ctx,
                                version,
                                false,
                                &mut |_| unreachable!()
                            )
                            .is_err()
                        );
                    }
                } else {
                    assert!(
                        result
                            .err()
                            .unwrap()
                            .contains("requires reference operands")
                    );
                }
            }
        }
    }
}

#[test]
fn natural_language_error_areas_keep_the_following_operand_class() {
    for class in [0, 0x20, 0x40] {
        let mut error = vec![0x18, 0x0a, 0, 0, 0, 0, 0x2b + class];
        error.extend([0xff; 8]);
        let body = [error.clone(), error, vec![0x10]].concat();
        let result = decoded(&native_memory(0x29, &body), false);
        if class == 0 {
            assert_eq!(result.unwrap(), "#REF!,#REF!");
        } else {
            assert!(
                result
                    .err()
                    .unwrap()
                    .contains("requires reference operands")
            );
        }
    }
}

#[test]
fn native_memory_uses_wire_spans_and_never_substitutes_cache_coordinates() {
    let body = [
        native_reference(65536, 256),
        native_reference(1048575, 16383),
        vec![0x11],
    ]
    .concat();
    for kind in [0x26, 0x27, 0x28, 0x29] {
        for class in [0, 0x20, 0x40] {
            let tokens = native_memory(kind + class, &body);
            // Deliberately unrelated cache words, including unverified flag bits.
            let extra = if kind == 0x26 {
                [1u32.to_le_bytes().to_vec(), vec![0xff; 16]].concat()
            } else {
                vec![]
            };
            for mode in [FormulaMode::Cell, FormulaMode::Array] {
                let decoded = decode_mode(&tokens, &extra, &context(true), mode).unwrap();
                assert_eq!(decoded.expression, "$IW$65537:$XFD$1048576");
                assert_eq!(decoded.extra_bytes_used, extra.len());
            }
            assert!(decode_shared_with_context(&tokens, &extra, &context(true)).is_err());
            assert!(decode_defined_name_with_context(&tokens, &extra, &context(true)).is_err());
            for cut in 0..tokens.len() {
                assert!(decode_with_context(&tokens[..cut], &extra, &context(true)).is_err());
            }
            for count in [0, body.len() - 1, body.len() + 1] {
                let mut bad = tokens.clone();
                let at = if kind == 0x29 { 1 } else { 5 };
                bad[at..at + 2].copy_from_slice(&(count as u16).to_le_bytes());
                assert!(decode_with_context(&bad, &extra, &context(true)).is_err());
            }
        }
    }
}

#[test]
fn native_memory_and_array_auxiliaries_are_bounded_in_token_order() {
    let body = [native_reference(0, 0), native_reference(1, 1), vec![0x11]].concat();
    let memory = native_memory(0x26, &body);
    let extra = [1u32.to_le_bytes().to_vec(), vec![0; 16]].concat();
    for cut in 0..extra.len() {
        assert!(decode_with_context(&memory, &extra[..cut], &context(true)).is_err());
    }
    assert!(decode_with_context(&memory, &[255; 4], &context(true)).is_err());
    let empty = decode_with_context(&memory, &[0; 4], &context(true)).unwrap();
    assert_eq!(empty.expression, "$A$1:$B$2");
    assert_eq!(empty.extra_bytes_used, 4);
    let array = vec![0x60, 0, 0, 0, 0, 0, 0, 0];
    let array_extra = from_hex("00000000000001000000000000f03f");
    for reverse in [false, true] {
        let (first, second, first_extra, second_extra, expected) = if reverse {
            (&array, &memory, &array_extra, &extra, "SUM({1},$A$1:$B$2)")
        } else {
            (&memory, &array, &extra, &array_extra, "SUM($A$1:$B$2,{1})")
        };
        let tokens = [first.clone(), second.clone(), vec![0x42, 2, 4, 0]].concat();
        let mut ancillary = [first_extra.clone(), second_extra.clone()].concat();
        // NAME descriptions and other trailing metadata are not auxiliary cache bytes.
        ancillary.extend([0xaa, 0xbb]);
        let decoded = decode_with_context(&tokens, &ancillary, &context(true)).unwrap();
        assert_eq!(decoded.expression, expected);
        assert_eq!(decoded.extra_bytes_used, 35);
    }
}

#[test]
fn native_memory_nesting_names_and_operand_boundaries_remain_explicit() {
    let body = [native_reference(0, 0), native_reference(1, 1), vec![0x11]].concat();
    let nested = native_memory(
        0x29,
        &[
            native_memory(0x29, &body),
            native_reference(2, 2),
            vec![0x11],
        ]
        .concat(),
    );
    assert_eq!(decoded(&nested, true).unwrap(), "$A$1:$B$2:$C$3");
    let mut nonvariable = nested.clone();
    nonvariable[0] = 0x28;
    nonvariable.splice(1..1, [0; 4]);
    assert!(decoded(&nonvariable, true).is_err());
    assert!(decoded(&native_memory(0x29, &native_memory(0x29, &body)), true).is_err());
    assert!(decoded(&native_memory(0x29, &[0x1e, 1, 0, 0x1e, 2, 0, 0x11]), true).is_err());
    // A scope cannot borrow an existing reference from the outer stack.
    let borrowed = [
        native_reference(0, 0),
        native_memory(0x29, &[native_reference(1, 1), vec![0x11]].concat()),
    ]
    .concat();
    assert!(decoded(&borrowed, true).is_err());
    let three_d = |row, col| [vec![0x3a, 0, 0], native_reference(row, col)[1..].to_vec()].concat();
    let tokens = native_memory(0x29, &[three_d(0, 0), three_d(1, 1), vec![0x11]].concat());
    let sheets = ["Sheet1".into()];
    let ctx = FormulaContext {
        sheet_names: &sheets,
        extern_sheets: &[Some(0)],
        ..context(true)
    };
    let decoded = decode_defined_name_with_context(&tokens, &[], &ctx).unwrap();
    assert_eq!(decoded.expression, "'Sheet1'!$A$1:'Sheet1'!$B$2");
}

#[test]
fn sample_cell8_if_annotations_reconstruct_without_execution() {
    let tokens = from_hex(
        "440500000005c0440500000006c003440500000007c0440500000002c01703000154d6a5c788d40b19020b0024030000000200190810001f0ad7a3703d0aef3f19080300420301000503",
    );
    assert_eq!(
        decoded(&tokens, true).unwrap(),
        "F6+G6+H6*IF(C6=\"화장품\",$C$4,0.97)"
    );
    assert_eq!(
        decoded(
            &from_hex("1edc07440500000001c01e0200420274001e0a00414100"),
            true
        )
        .unwrap(),
        "DATE(2012,RIGHT(B6,2),10)"
    );
    assert!(decoded(&from_hex("1e01001902ffff"), true).is_err());
}

#[test]
fn nxl_zero_flag_if_skips_reconstruct_without_execution() {
    // Korea Post original, VXXXXXXX!A21, Workbook record offset 17307.
    // Both subtype-0 jumps end immediately after the encoded IF call.
    let tokens = from_hex(
        "44020000c06201a600170600426f6f6b312e0b190207001e000019000a001e63001900030042030100",
    );
    assert_eq!(
        decoded(&tokens, false).unwrap(),
        "IF(FILES(A3)=\"Book1.\",0,99)"
    );
    let mut ordinary_skips = tokens.clone();
    ordinary_skips[27] = 0x08;
    ordinary_skips[34] = 0x08;
    assert_eq!(
        decoded(&ordinary_skips, false).unwrap(),
        decoded(&tokens, false).unwrap()
    );
}

#[test]
fn zero_flag_skips_keep_bounds_truncation_and_dialect_checks() {
    let tokens = from_hex(
        "44020000c06201a600170600426f6f6b312e0b190207001e000019000a001e63001900030042030100",
    );
    for offset in [28, 35] {
        let mut outside = tokens.clone();
        outside[offset] += 1;
        assert_eq!(
            decoded(&outside, false).unwrap_err(),
            "formula jump annotation points outside tokens"
        );
    }
    for truncated in ["1e01001900", "1e0100190001"] {
        assert!(
            decoded(&from_hex(truncated), false)
                .unwrap_err()
                .contains("truncated formula field")
        );
    }
    assert_eq!(
        decoded(&from_hex("1e010019000000"), false).unwrap_err(),
        "formula jump annotation points outside tokens"
    );
    assert_eq!(
        decoded(&from_hex("1e0100190000001500"), true).unwrap_err(),
        "unsupported formula attribute 0x00"
    );
    assert!(decoded(&from_hex("1e0100198000001500"), false).is_err());
}

#[test]
fn defined_names_reconstruct_single_absolute_local_references() {
    let sheets = ["O'Brien".into()];
    for (hex, cell8, expected) in [
        ("3a000004000100", false, "'O''Brien'!$B$5"),
        ("3a0000000001000100", true, "'O''Brien'!$B$65537"),
        ("3b000005000c0004000400", false, "'O''Brien'!$E$6:$E$13"),
        // ITQ original NAME 광고종류; its rows use the Cell8 u32 width.
        (
            "3b0000050000000c00000004000400",
            true,
            "'O''Brien'!$E$6:$E$13",
        ),
    ] {
        let tokens = from_hex(hex);
        for class in [0x20, 0x40, 0x60] {
            let mut classified = tokens.clone();
            classified[0] = (classified[0] & 0x1f) | class;
            assert_eq!(
                decode_defined_name(&classified, cell8, &sheets, &[Some(0)]).unwrap(),
                expected
            );
        }
    }
}

#[test]
fn defined_names_reject_every_relative_flag_and_external_reference() {
    let sheets = ["Sheet1".into()];
    for (hex, cell8, columns) in [
        ("3a000004000100", false, vec![5]),
        ("3a0000040000000100", true, vec![7]),
        ("3b000005000c0004000400", false, vec![7, 9]),
        ("3b0000050000000c00000004000400", true, vec![11, 13]),
    ] {
        let tokens = from_hex(hex);
        for offset in columns {
            for flag in [0x40, 0x80] {
                let mut relative = tokens.clone();
                relative[offset + 1] |= flag;
                assert_eq!(
                    decode_defined_name(&relative, cell8, &sheets, &[Some(0)]).unwrap_err(),
                    "defined-name relative-coordinate references are unsupported"
                );
            }
        }
        for extern_sheets in [vec![], vec![None], vec![Some(1)]] {
            assert!(decode_defined_name(&tokens, cell8, &sheets, &extern_sheets).is_err());
        }
    }
}

#[test]
fn defined_names_reconstruct_verified_scalar_constants() {
    for cell8 in [false, true] {
        for (hex, expected) in [
            ("1eb503", "949"),
            ("1e0000", "0"),
            ("1d00", "FALSE"),
            ("1d01", "TRUE"),
            ("1c17", "#REF!"),
            ("1f000000000000f83f", "1.5"),
        ] {
            assert_eq!(
                decode_defined_name(&from_hex(hex), cell8, &[], &[]).unwrap(),
                expected
            );
        }
        let hex = if cell8 {
            "1708000030312d30332d3131"
        } else {
            "17080030312d30332d3131"
        };
        assert_eq!(
            decode_defined_name(&from_hex(hex), cell8, &[], &[]).unwrap(),
            "\"01-03-11\""
        );
        let empty = if cell8 { "17000000" } else { "170000" };
        assert_eq!(
            decode_defined_name(&from_hex(empty), cell8, &[], &[]).unwrap(),
            "\"\""
        );
    }
    for hex in ["170100090100410000000000", "170100050200000041000102"] {
        assert_eq!(
            decode_defined_name(&from_hex(hex), true, &[], &[]).unwrap(),
            "\"A\""
        );
    }
}

#[test]
fn defined_names_reject_malformed_tokens_and_forbidden_two_dimensional_refs() {
    for cell8 in [false, true] {
        for hex in [
            "",
            "1e01",
            "1d02",
            "1cff",
            "1f000000000000f87f",
            "2301000000",
            "6000000000000000",
            "2400000000",
            "3a0000",
        ] {
            assert!(
                decode_defined_name(&from_hex(hex), cell8, &[], &[]).is_err(),
                "{hex}"
            );
        }
    }
    for (hex, cell8) in [
        ("17010100d8", false),
        ("1701000100d8", true),
        ("17020041", false),
        ("1702000041", true),
        ("1701004100", false),
        ("170100004100", true),
        ("1701000901004100000000", true),
        ("1701000502000000410001", true),
    ] {
        assert!(
            decode_defined_name(&from_hex(hex), cell8, &[], &[]).is_err(),
            "{hex}"
        );
    }
}

#[test]
fn repeated_named_iferror_requires_a_direct_saved_callee_and_two_operands() {
    let marker = from_hex(
        "0b00000d00000000000000000000005f0078006c0066006e002e00490046004500520052004f005200",
    );
    let canonical = ["_xlfn.IFERROR".to_owned(), "_xlfn.IFERROR".to_owned()];
    let expected = "_xlfn.IFERROR(1,2)";
    let good = from_hex("23010000001e01001e02004203ff00");
    for (tokens, expression, qualified) in [
        (good.clone(), expected, true),
        (from_hex("2301000000"), "_xlfn.IFERROR", false),
        (
            from_hex("23010000001e01004202ff00"),
            "_xlfn.IFERROR(1)",
            false,
        ),
        (from_hex("23010000001e01001e02002203ff00"), expected, false),
        (from_hex("43010000001e01001e02004203ff00"), expected, false),
        (from_hex("23020000001e01001e02004203ff00"), expected, false),
        (
            [good.clone(), from_hex("230100000003")].concat(),
            "_xlfn.IFERROR(1,2)+_xlfn.IFERROR",
            false,
        ),
    ] {
        let records = [super::super::record::Record {
            id: 0x0018,
            offset: 0,
            header_size: 4,
            data: &marker,
        }];
        let mut context = context(true);
        context.defined_names = &canonical;
        context.repeat_names = Some(repeat_names::Catalog::new(
            &records,
            1,
            repeat_names::definition_allowed(&marker),
        ));
        let decoded = decode_with_context(&tokens, &[], &context).unwrap();
        assert_eq!(decoded.expression, expression);
        assert_eq!(decoded.ordinary_repeat_text, qualified, "{tokens:02x?}");
    }
    let mut changed_marker = marker;
    changed_marker[0] = 3;
    let records = [super::super::record::Record {
        id: 0x0018,
        offset: 0,
        header_size: 4,
        data: &changed_marker,
    }];
    let mut context = context(true);
    context.defined_names = &canonical;
    context.repeat_names = Some(repeat_names::Catalog::new(&records, 1, true));
    let decoded = decode_with_context(&good, &[], &context).unwrap();
    assert_eq!(decoded.expression, expected);
    assert!(!decoded.ordinary_repeat_text);
}

fn context(cell8: bool) -> FormulaContext<'static> {
    FormulaContext {
        cell8,
        origin: CellAddress::new(5, 3).unwrap(),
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

#[test]
fn hancell_iferror_token_is_bounded_to_ordinary_binary_cells() {
    let tokens = from_hex("1e01001e000006170700007265636f76657241e001");
    let ctx = context(true);
    let decoded = decode_with_context(&tokens, &[], &ctx).unwrap();
    assert_eq!(decoded.expression, "IFERROR(1/0,\"recover\")");
    assert!(decoded.ordinary_repeat_text);
    assert!(
        !decode_with_context(&tokens, &[0], &ctx)
            .unwrap()
            .ordinary_repeat_text
    );

    let biff8 = from_hex("1e01001e0000061707007265636f76657241e001");
    let decoded = decode_with_context(&biff8, &[], &context(false)).unwrap();
    assert_eq!(decoded.expression, "IFERROR(1/0,\"recover\")");
    assert!(!decoded.ordinary_repeat_text);

    let named = from_hex("23010000001e01001e02004203ff00");
    let names = ["_xlfn.IFERROR".into()];
    let named_context = FormulaContext {
        defined_names: &names,
        ..ctx
    };
    let decoded = decode_with_context(&named, &[], &named_context).unwrap();
    assert_eq!(decoded.expression, "_xlfn.IFERROR(1,2)");
    assert!(!decoded.ordinary_repeat_text);

    for mode in [
        FormulaMode::Array,
        FormulaMode::Shared,
        FormulaMode::Name,
        FormulaMode::TableTokens,
        FormulaMode::RuleConstants,
        FormulaMode::Rule(RuleFormulaKind::Validation {
            list_formula1: false,
        }),
    ] {
        assert_eq!(
            decode_mode(&tokens, &[], &ctx, mode).err().as_deref(),
            Some("unsupported formula function 0x01e0")
        );
    }

    let arguments = &tokens[..tokens.len() - 3];
    for spelling in [
        &[0x21, 0xe0, 0x01][..],
        &[0x61, 0xe0, 0x01],
        &[0x42, 2, 0xe0, 0x01],
    ] {
        assert_eq!(
            decode_with_context(&[arguments, spelling].concat(), &[], &ctx)
                .err()
                .as_deref(),
            Some("unsupported formula function 0x01e0")
        );
    }
    assert_eq!(
        decode_with_context(&[0x41, 0xe0, 0x01], &[], &ctx)
            .err()
            .as_deref(),
        Some("formula operand stack underflow")
    );
    assert_eq!(
        decode_older(
            &from_hex("1e01001e020041e001"),
            &[],
            &context(false),
            5,
            false,
            &mut |_| unreachable!()
        )
        .err()
        .as_deref(),
        Some("unsupported formula function 0x01e0")
    );
}

#[test]
fn repeated_cell8_iferror_uses_the_same_reference_and_control_grammar() {
    for (tokens, expected) in [
        (
            "4405000000008044050000000180064200080041e001",
            "IFERROR($A6/$B6,ROW())",
        ),
        ("440100000001c04200080041e001", "IFERROR(B2,ROW())"),
        (
            "440500000000c01e00000d19020b001e01001e00000619080a001e02001908030042030100170400007761697441e001",
            "IFERROR(IF(A6>0,1/0,2),\"wait\")",
        ),
        (
            "25010000000200000001c001c0191000001e000041e001",
            "IFERROR(SUM(B2:B3),0)",
        ),
        ("410a001d0041e001", "IFERROR(NA(),FALSE)"),
    ] {
        let tokens = from_hex(tokens);
        let origin = CellAddress::new(9, 4).unwrap();
        let ctx = FormulaContext {
            origin,
            ..context(true)
        };
        let decoded = decode_with_context(&tokens, &[], &ctx).unwrap();
        assert_eq!(decoded.expression, expected);
        assert!(decoded.ordinary_repeat_text, "{expected}");
    }

    let with_rand = from_hex("413f001e020041e001");
    let decoded = decode_with_context(&with_rand, &[], &context(true)).unwrap();
    assert_eq!(decoded.expression, "IFERROR(RAND(),2)");
    assert!(!decoded.ordinary_repeat_text);
}

#[test]
fn ordinary_repeat_text_eligibility_follows_the_successful_token_walk() {
    let ctx = context(true);
    for token in [0x24, 0x44, 0x64] {
        let mut tokens = vec![token, 0, 0, 0, 0, 0, 0xc0];
        tokens.extend([0x1e, 2, 0, 0x03]);
        let decoded = decode_with_context(&tokens, &[], &ctx).unwrap();
        assert_eq!(decoded.expression, "A1+2");
        assert!(decoded.ordinary_repeat_text);
        assert!(
            !decode_with_context(&tokens, &[0], &ctx)
                .unwrap()
                .ordinary_repeat_text
        );
    }
    // RAND is reader-supported but has no descriptor proof in this finite subset.
    let with_function = from_hex("213f00");
    assert!(
        !decode_with_context(&with_function, &[], &ctx)
            .unwrap()
            .ordinary_repeat_text
    );
    assert!(decode_with_context(&[0x16], &[], &ctx).is_err());
    assert!(decode_with_context(&[0x44, 0], &[], &ctx).is_err());
    assert!(decode_with_context(&from_hex("4c0000000000c0"), &[], &ctx).is_err());
    assert!(
        !decode_with_context(&int(1), &[], &context(false))
            .unwrap()
            .ordinary_repeat_text
    );
    assert!(
        !decode_array_with_context(&int(1), &[], &ctx)
            .unwrap()
            .ordinary_repeat_text
    );
    assert!(
        !decode_shared_with_context(&int(1), &[], &ctx)
            .unwrap()
            .ordinary_repeat_text
    );
    let string = [0x17, 4, 0, 1, 0x4c, 0, 0x23, 0, 0x16, 0, 0x19, 0];
    assert!(
        decode_with_context(&string, &[], &ctx)
            .unwrap()
            .ordinary_repeat_text
    );
}

#[test]
fn ordinary_repeat_functions_accept_operand_classes_and_zero_argument_text() {
    let ctx = context(true);
    for class in [0x21, 0x41, 0x61] {
        let mut abs = int(7);
        abs.extend([class, 24, 0]);
        let result = decode_with_context(&abs, &[], &ctx).unwrap();
        assert_eq!(result.expression, "ABS(7)");
        assert!(result.ordinary_repeat_text);

        let pi = [class, 19, 0];
        let result = decode_with_context(&pi, &[], &ctx).unwrap();
        assert_eq!(result.expression, "PI()");
        assert!(result.ordinary_repeat_text);
    }
    for class in [0x22, 0x42, 0x62] {
        let mut sum = int(2);
        sum.extend(int(3));
        sum.extend([class, 2, 4, 0]);
        let result = decode_with_context(&sum, &[], &ctx).unwrap();
        assert_eq!(result.expression, "SUM(2,3)");
        assert!(result.ordinary_repeat_text);

        for (index, expected) in [(8, "ROW()"), (9, "COLUMN()"), (19, "PI()")] {
            let tokens = [class, 0, index, 0];
            let result = decode_with_context(&tokens, &[], &ctx).unwrap();
            assert_eq!(result.expression, expected);
            assert!(result.ordinary_repeat_text);
        }
    }
}

#[test]
fn ordinary_repeat_nested_functions_preserve_reference_text_across_origins() {
    // Mixed-dollar Ref and Area operands retain their saved A1 spelling.
    let tokens = from_hex("4405000000054041180065040000000c000000014007806201040061130042030400");
    for origin in [
        CellAddress::new(1, 1).unwrap(),
        CellAddress::new(500, 20).unwrap(),
    ] {
        let ctx = FormulaContext {
            origin,
            ..context(true)
        };
        let result = decode_with_context(&tokens, &[], &ctx).unwrap();
        assert_eq!(result.expression, "SUM(ABS(F$6),SUM(B$5:$H13),PI())");
        assert!(result.ordinary_repeat_text);
        let with_tail = decode_with_context(&tokens, &[0], &ctx).unwrap();
        assert_eq!(with_tail.expression, result.expression);
        assert!(!with_tail.ordinary_repeat_text);
    }
    // Admitting a function does not extend the projection to other formula modes.
    let abs = from_hex("1e0700411800");
    for result in [
        decode_with_context(&abs, &[], &context(false)).unwrap(),
        decode_array_with_context(&abs, &[], &context(true)).unwrap(),
        decode_shared_with_context(&abs, &[], &context(true)).unwrap(),
    ] {
        assert_eq!(result.expression, "ABS(7)");
        assert!(!result.ordinary_repeat_text);
    }
}

#[test]
fn ordinary_repeat_function_minima_withhold_only_the_repeat_projection() {
    for (index, minimum, below, admitted) in [
        (1u16, 2u8, "IF(1)", "IF(1,1)"),
        (169, 1, "COUNTA()", "COUNTA(1)"),
        (183, 1, "PRODUCT()", "PRODUCT(1)"),
        (321, 1, "SUMSQ()", "SUMSQ(1)"),
    ] {
        for class in [0x22, 0x42, 0x62] {
            for (count, expected, eligible) in
                [(minimum - 1, below, false), (minimum, admitted, true)]
            {
                let mut tokens = int(1).repeat(usize::from(count));
                tokens.extend([class, count]);
                tokens.extend(index.to_le_bytes());
                let result = decode_with_context(&tokens, &[], &context(true)).unwrap();
                assert_eq!(result.expression, expected);
                assert_eq!(decoded(&tokens, true).unwrap(), expected);
                assert_eq!(result.ordinary_repeat_text, eligible);
            }
        }
    }
}

#[test]
fn ordinary_repeat_functions_do_not_admit_untraced_commands_or_excluded_operands() {
    let names = ["_xlfn.AVERAGEIF".into()];
    let ctx = FormulaContext {
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(true)
    };
    for (hex, expected) in [
        ("213f00", "RAND()"),
        ("1e01001e020042020b00", "NPV(1,2)"),
        ("1e01001e020042021c00", "LOOKUP(1,2)"),
        ("41e100", "END.IF()"),
        ("42009e81", "WORKBOOK.PREV()"),
        ("23010000001e01004202ff00", "_xlfn.AVERAGEIF(1)"),
        ("1e010019020000", "1"),
        ("1e0100190400000000", "1"),
        ("1e0100190800001e020003", "1+2"),
    ] {
        let mut tokens = from_hex(hex);
        let result = decode_with_context(&tokens, &[], &ctx).unwrap();
        assert_eq!(result.expression, expected);
        assert!(!result.ordinary_repeat_text);
        // A later admitted function cannot restore eligibility lost by a child.
        tokens.extend([0x41, 24, 0]);
        let wrapped = decode_with_context(&tokens, &[], &ctx).unwrap();
        assert_eq!(wrapped.expression, format!("ABS({expected})"));
        assert!(!wrapped.ordinary_repeat_text);
    }
}

#[test]
fn ordinary_repeat_attributes_admit_exact_masks_and_keep_data_as_raw_annotations() {
    let ctx = context(true);
    for mask in [0x01, 0x10, 0x20, 0x21] {
        for data in [0u16, 1, 255, 256, u16::MAX] {
            let mut tokens = int(1);
            tokens.extend([0x19, mask]);
            tokens.extend(data.to_le_bytes());
            let result = decode_with_context(&tokens, &[], &ctx).unwrap();
            assert_eq!(result.expression, if mask == 0x10 { "SUM(1)" } else { "1" });
            assert!(result.ordinary_repeat_text);
            assert!(
                !decode_with_context(&tokens, &[0], &ctx)
                    .unwrap()
                    .ordinary_repeat_text
            );
        }
    }
    for mask in [0x40, 0x41] {
        for kind in [0u8, 6, 7, 255] {
            for count in [0, 1, 255] {
                let mut tokens = int(1);
                tokens.extend([0x19, mask, kind, count]);
                let result = decode_with_context(&tokens, &[], &ctx);
                if kind <= 6 {
                    let result = result.unwrap();
                    assert_eq!(result.expression, "1");
                    assert!(result.ordinary_repeat_text);
                } else {
                    assert!(result.is_err());
                }
            }
        }
    }
    // SUM combined with another flag must not be admitted by a bit test.
    // This also covers native00 and every currently unsupported attribute byte.
    for mask in 0u8..=255 {
        if matches!(
            mask,
            0x01 | 0x02 | 0x04 | 0x08 | 0x10 | 0x20 | 0x21 | 0x40 | 0x41
        ) {
            continue;
        }
        let mut tokens = int(1);
        tokens.extend([0x19, mask, 0, 0]);
        assert!(
            decode_with_context(&tokens, &[], &ctx).is_err(),
            "mask {mask:02x}"
        );
    }
}

#[test]
fn ordinary_repeat_attribute_sum_keeps_reference_text_and_ineligible_children() {
    let tokens = from_hex("4405000000054019100000");
    for origin in [
        CellAddress::new(1, 1).unwrap(),
        CellAddress::new(500, 20).unwrap(),
    ] {
        let ctx = FormulaContext {
            origin,
            ..context(true)
        };
        let result = decode_with_context(&tokens, &[], &ctx).unwrap();
        assert_eq!(result.expression, "SUM(F$6)");
        assert!(result.ordinary_repeat_text);
    }
    let area = from_hex("65040000000c000000014007801910ffff19100000");
    let result = decode_with_context(&area, &[], &context(true)).unwrap();
    assert_eq!(result.expression, "SUM(SUM(B$5:$H13))");
    assert!(result.ordinary_repeat_text);

    let names = ["_xlfn.AVERAGEIF".into()];
    let ctx = FormulaContext {
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(true)
    };
    for (hex, expected) in [
        ("213f00", "RAND()"),
        ("1e010042010100", "IF(1)"),
        ("4200a900", "COUNTA()"),
        ("42009e81", "WORKBOOK.PREV()"),
        ("2301000000164202ff00", "_xlfn.AVERAGEIF()"),
        ("1e010019020000", "1"),
    ] {
        let mut tokens = from_hex(hex);
        tokens.extend([0x19, 0x01, 0, 0, 0x19, 0x10, 0, 0]);
        let result = decode_with_context(&tokens, &[], &ctx).unwrap();
        assert_eq!(result.expression, format!("SUM({expected})"));
        assert!(!result.ordinary_repeat_text);
    }
}

#[test]
fn ordinary_repeat_missing_arguments_keep_positions_and_encoded_counts() {
    for (hex, expected) in [
        ("161e020042020100", "IF(,2)"),
        ("1d01161e020042030100", "IF(TRUE,,2)"),
        ("1e01001642020100", "IF(1,)"),
        ("16161642030100", "IF(,,)"),
        ("16411800", "ABS()"),
        ("1642010800", "ROW()"),
        ("42000800", "ROW()"),
        ("16190100001e0200194106ff42020100", "IF(,2)"),
    ] {
        let result = decode_with_context(&from_hex(hex), &[], &context(true)).unwrap();
        assert_eq!(result.expression, expected);
        assert!(result.ordinary_repeat_text, "{hex}");
    }
    for (index, minimum, below, admitted) in [
        (1u16, 2u8, "IF()", "IF(,)"),
        (169, 1, "COUNTA()", "COUNTA()"),
        (183, 1, "PRODUCT()", "PRODUCT()"),
        (321, 1, "SUMSQ()", "SUMSQ()"),
    ] {
        for class in [0x22, 0x42, 0x62] {
            for (count, expected, eligible) in
                [(minimum - 1, below, false), (minimum, admitted, true)]
            {
                let mut tokens = vec![0x16; usize::from(count)];
                tokens.extend([class, count]);
                tokens.extend(index.to_le_bytes());
                let result = decode_with_context(&tokens, &[], &context(true)).unwrap();
                assert_eq!(result.expression, expected);
                assert_eq!(result.ordinary_repeat_text, eligible);
            }
        }
    }
}

#[test]
fn ordinary_repeat_missing_arguments_do_not_admit_names_commands_or_other_modes() {
    let names = ["MyFunction".into()];
    let ctx = FormulaContext {
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(true)
    };
    for (hex, expected) in [
        ("1642017d00", "CELL()"),
        ("1642013700", "RETURN()"),
        ("1642017f81", "WORKBOOK.HIDE()"),
        ("2301000000164202ff00", "MyFunction()"),
    ] {
        let mut tokens = from_hex(hex);
        tokens.extend([0x19, 0x41, 6, 255]);
        let result = decode_with_context(&tokens, &[], &ctx).unwrap();
        assert_eq!(result.expression, expected);
        assert!(!result.ordinary_repeat_text);
    }
    for hex in ["16411800", "1e010019100000"] {
        let tokens = from_hex(hex);
        for result in [
            decode_with_context(&tokens, &[], &context(false)).unwrap(),
            decode_array_with_context(&tokens, &[], &context(true)).unwrap(),
            decode_shared_with_context(&tokens, &[], &context(true)).unwrap(),
        ] {
            assert!(!result.ordinary_repeat_text);
        }
    }
}

#[test]
fn ordinary_repeat_attributes_and_missing_preserve_control_and_malformed_boundaries() {
    // A complete IF region has exact owned Skip and terminal boundaries.
    let tokens = from_hex("1d01190207001e010019080a001e02001908030042030100");
    let result = decode_with_context(&tokens, &[], &context(true)).unwrap();
    assert_eq!(result.expression, "IF(TRUE,1,2)");
    assert!(result.ordinary_repeat_text);

    for hex in [
        "16",
        "1616",
        "1615",
        "1612",
        "1613",
        "1614",
        "1e01001603",
        "1619100000",
        "19100000",
        "19010000",
        "1642021800",
        "1642001300",
        "1e010019",
        "1e01001910",
        "1e0100191000",
        "1e0100190200",
        "1e01001902ffff",
        "1e01001908ffff",
        "1e0100190401000000",
        "1e01001904ffff",
        "1642",
        "164201",
        "16420118",
    ] {
        assert!(
            decode_with_context(&from_hex(hex), &[], &context(true)).is_err(),
            "{hex}"
        );
    }
}

#[test]
fn ordinary_repeat_functions_preserve_arity_stack_and_truncation_errors() {
    for (hex, error) in [
        ("211800", "operand stack underflow"),
        ("1e010042020400", "operand stack underflow"),
        ("1e010042011300", "invalid argument count for PI"),
        (
            "210800",
            "variable function ROW uses a fixed-function token",
        ),
        ("42000100", "invalid argument count for IF"),
        ("1e01001e0200411800", "formula ended with 2 operands"),
        ("419e81", "unsupported formula function 0x819e"),
        ("42007207", "unsupported formula function 0x0772"),
        ("4200ff00", "invalid named-function argument count"),
        ("1e01004201ff00", "named function requires a resolved name"),
    ] {
        assert!(
            decode_with_context(&from_hex(hex), &[], &context(true))
                .err()
                .unwrap()
                .contains(error),
            "{hex}: {error}"
        );
    }
    for hex in ["21", "2118", "22", "2201", "220118"] {
        assert!(
            decode_with_context(&from_hex(hex), &[], &context(true))
                .err()
                .unwrap()
                .contains("truncated formula field"),
            "{hex}"
        );
    }
    let mut too_many = int(1).repeat(31);
    too_many.extend([0x42, 31, 4, 0]);
    assert!(
        decode_with_context(&too_many, &[], &context(true))
            .err()
            .unwrap()
            .contains("invalid argument count for SUM")
    );
}

#[test]
fn older_sheet_wrappers_reject_unresolved_scope_and_detect_truncation() {
    let names = ["LocalName".into()];
    let ctx = FormulaContext {
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(false)
    };
    for version in [3, 4] {
        for (token, name, width) in [
            (0x1a, "tSheet", if version == 2 { 8 } else { 11 }),
            (0x1b, "tEndSheet", if version == 2 { 4 } else { 5 }),
        ] {
            let mut wrapper = vec![0; width];
            wrapper[0] = token;
            for named in [false, true] {
                for end in 1..width {
                    let error = decode_older(
                        &wrapper[..end],
                        &[],
                        &ctx,
                        version,
                        named,
                        &mut |_| unreachable!(),
                    )
                    .err()
                    .unwrap();
                    assert_eq!(
                        error,
                        format!("truncated BIFF{version} {name} wrapper at byte 0")
                    );
                }
                // A valid stack prefix must not become a partial expression.
                let mut tokens = vec![0x1e, 1, 0];
                tokens.extend_from_slice(&wrapper);
                // Skipping the wrapper could incorrectly bind this local NAME.
                tokens.extend_from_slice(if version == 2 {
                    &[0x43, 1, 0, 0, 0, 0, 0, 0][..]
                } else {
                    &[0x43, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0][..]
                });
                let error =
                    decode_older(&tokens, &[], &ctx, version, named, &mut |_| unreachable!())
                        .err()
                        .unwrap();
                assert_eq!(
                    error,
                    if token == 0x1a {
                        format!("zero BIFF{version} tSheet EXTERNSHEET index")
                    } else {
                        format!("unmatched BIFF{version} tEndSheet wrapper")
                    }
                );
            }
        }
        // The same bytes in a string are data, not wrapper tokens.
        let decoded = decode_older(
            &[0x17, 2, 0x1a, 0x1b],
            &[],
            &ctx,
            version,
            false,
            &mut |bytes| Ok(bytes.iter().map(|b| char::from(*b)).collect()),
        )
        .unwrap();
        assert_eq!(decoded.expression, "\"\u{1a}\u{1b}\"");
    }
    for version in [5, 8] {
        let error = decode_older(
            &[0x1a; 11],
            &[],
            &ctx,
            version,
            false,
            &mut |_| unreachable!(),
        )
        .err()
        .unwrap();
        assert!(!error.contains("BIFF2-4"));
    }
}

fn biff2_sheet(index: u16) -> Vec<u8> {
    let mut bytes = vec![0x1a, 0x12, 0x34, 0x56, 0x78];
    bytes.extend(index.to_le_bytes());
    bytes.push(0);
    bytes
}

#[test]
fn biff2_sheet_context_qualifies_references_and_restores_nested_scope() {
    let prefixes = [Some("'Book.xls'!".into()), Some("!".into())];
    let ctx = FormulaContext {
        external_sheet_prefixes: &prefixes,
        ..context(false)
    };
    for class in [0, 0x20, 0x40] {
        let tokens = [
            biff2_sheet(1),
            vec![0x24 + class, 0, 0, 0],
            biff2_sheet(2),
            vec![0x25 + class, 1, 0, 2, 0, 1, 2],
            // End bytes are reserved, not an index or offset.
            vec![0x1b, 0xfe, 0xdc, 0xba, 0x03],
            vec![0x24 + class, 3, 0xc0, 3, 0x03],
            vec![0x1b, 0, 0, 0],
            vec![0x24 + class, 4, 0, 4, 0x03],
        ]
        .concat();
        let result = decode_older(&tokens, &[], &ctx, 2, false, &mut |_| unreachable!()).unwrap();
        assert_eq!(
            result.expression,
            "'Book.xls'!$A$1+!$B$2:$C$3+'Book.xls'!D4+$E$5"
        );
    }
    // Absolute defined-name and array references use the same context.
    let tokens = [biff2_sheet(1), vec![0x24, 0, 0, 0, 0x1b, 0, 0, 0]].concat();
    assert_eq!(
        decode_older(&tokens, &[], &ctx, 2, true, &mut |_| unreachable!())
            .unwrap()
            .expression,
        "'Book.xls'!$A$1"
    );
    assert_eq!(
        decode_older_mode(
            &tokens,
            &[],
            &ctx,
            2,
            OlderFormulaMode::Array,
            &mut |_| unreachable!()
        )
        .unwrap()
        .expression,
        "'Book.xls'!$A$1"
    );
}

#[test]
fn biff2_sheet_context_names_use_external_order_even_for_self_links() {
    let prefixes = [Some("'Self'!".into()), None];
    let names = ["LocalCollision".into()];
    let external = ExternalNames {
        older: None,
        xti_books: vec![Some(0), Some(1)],
        local_books: vec![true, false],
        names: vec![
            vec![Some("'Self'!ExternalName".into())],
            vec![Some("ADDIN".into())],
        ],
    };
    let ctx = FormulaContext {
        external_sheet_prefixes: &prefixes,
        external_names: Some(&external),
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(false)
    };
    for (index, expected) in [(1, "'Self'!ExternalName"), (2, "ADDIN")] {
        let tokens = [
            biff2_sheet(index),
            vec![0x43, 1, 0, 0, 0, 0, 0, 0, 0x1b, 0, 0, 0],
            vec![0x43, 1, 0, 0, 0, 0, 0, 0, 0x03],
        ]
        .concat();
        assert_eq!(
            decode_older(&tokens, &[], &ctx, 2, false, &mut |_| unreachable!())
                .unwrap()
                .expression,
            format!("{expected}+LocalCollision")
        );
    }
    let tokens = [
        biff2_sheet(1),
        vec![0x43, 2, 0, 0, 0, 0, 0, 0, 0x1b, 0, 0, 0],
    ]
    .concat();
    assert!(
        decode_older(&tokens, &[], &ctx, 2, false, &mut |_| unreachable!())
            .err()
            .unwrap()
            .contains("external name")
    );
    let no_links = FormulaContext {
        external_names: None,
        ..ctx
    };
    let tokens = [
        biff2_sheet(1),
        vec![0x43, 1, 0, 0, 0, 0, 0, 0, 0x1b, 0, 0, 0],
    ]
    .concat();
    assert!(
        decode_older(&tokens, &[], &no_links, 2, false, &mut |_| unreachable!())
            .err()
            .unwrap()
            .contains("external name")
    );
}

#[test]
fn biff2_sheet_context_rejects_unbalanced_unresolved_and_truncated_wrappers() {
    let prefixes = [Some("'Book.xls'!".into()), None];
    let ctx = FormulaContext {
        external_sheet_prefixes: &prefixes,
        ..context(false)
    };
    let decode = |tokens: &[u8]| decode_older(tokens, &[], &ctx, 2, false, &mut |_| unreachable!());
    for (wrapper, name) in [
        (biff2_sheet(1), "tSheet"),
        (vec![0x1b, 0, 0, 0], "tEndSheet"),
    ] {
        for end in 1..wrapper.len() {
            assert_eq!(
                decode(&wrapper[..end]).err().unwrap(),
                format!("truncated BIFF2 {name} wrapper at byte 0")
            );
        }
    }
    for (tokens, reason) in [
        (biff2_sheet(0), "zero BIFF2"),
        (biff2_sheet(3), "unresolved BIFF2"),
        (vec![0x1a, 0, 0, 0, 0, 1, 0, 1], "nonzero reserved"),
        (vec![0x1e, 1, 0, 0x1b, 0, 0, 0], "unmatched"),
        ([biff2_sheet(1), vec![0x1e, 1, 0]].concat(), "unclosed"),
        (
            [biff2_sheet(2), vec![0x24, 0, 0, 0, 0x1b, 0, 0, 0]].concat(),
            "unresolved BIFF2 sheet-context reference",
        ),
        (biff2_sheet(1).repeat(MAX_STACK + 1), "nesting limit"),
    ] {
        assert!(decode(&tokens).err().unwrap().contains(reason), "{reason}");
    }
    let result = decode_older(&[0x17, 2, 0x1a, 0x1b], &[], &ctx, 2, false, &mut |bytes| {
        Ok(bytes.iter().map(|b| char::from(*b)).collect())
    })
    .unwrap();
    assert_eq!(result.expression, "\"\u{1a}\u{1b}\"");
}

fn biff34_sheet(index: u16) -> Vec<u8> {
    // Reserved six-byte prefix deliberately differs from the index.
    let mut tokens = vec![0x1a, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc];
    tokens.extend(index.to_le_bytes());
    tokens.extend([0, 0]);
    tokens
}

#[test]
fn biff34_context_selects_sheet_and_external_name_and_restores_nested_scope() {
    let prefixes = [Some("'Other'!".into()), Some("'Self'!".into())];
    let names = ["LocalCollision".into()];
    let external = ExternalNames {
        older: None,
        xti_books: vec![Some(0), Some(1)],
        local_books: vec![false, true],
        names: vec![
            vec![Some("'Other'!Rate".into())],
            vec![Some("'Self'!Rate".into())],
        ],
    };
    let ctx = FormulaContext {
        external_sheet_prefixes: &prefixes,
        external_names: Some(&external),
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(false)
    };
    for version in [3, 4] {
        for class in [0, 0x20, 0x40] {
            let tokens = [
                biff34_sheet(1),
                vec![0x24 + class, 0, 0, 0],
                biff34_sheet(2),
                vec![0x23 + class, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                vec![0x1b, 0xfe, 0xdc, 0xba, 0x98, 0x03],
                vec![0x25 + class, 1, 0, 2, 0, 1, 2, 0x03],
                vec![0x1b, 0, 0, 0, 0],
                vec![0x23 + class, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x03],
            ]
            .concat();
            for named in [false, true] {
                assert_eq!(
                    decode_older(&tokens, &[], &ctx, version, named, &mut |_| unreachable!())
                        .unwrap()
                        .expression,
                    "'Other'!$A$1+'Self'!Rate+'Other'!$B$2:$C$3+LocalCollision"
                );
            }
        }
        let tokens = [biff34_sheet(1), vec![0x24, 3, 0xc0, 3, 0x1b, 0, 0, 0, 0]].concat();
        assert_eq!(
            decode_older(&tokens, &[], &ctx, version, false, &mut |_| unreachable!())
                .unwrap()
                .expression,
            "'Other'!D4"
        );
        // A defined name has no proven origin for relative references.
        assert!(decode_older(&tokens, &[], &ctx, version, true, &mut |_| unreachable!()).is_err());
    }
}

#[test]
fn biff34_context_rejects_invalid_indices_reserved_bytes_missing_names_and_unclosed_scopes() {
    let prefixes = [Some("'Book.xls'!".into()), None];
    let ctx = FormulaContext {
        external_sheet_prefixes: &prefixes,
        ..context(false)
    };
    for version in [3, 4] {
        let mut bad_reserved = biff34_sheet(1);
        bad_reserved[10] = 1;
        for (tokens, reason) in [
            (biff34_sheet(0), "zero"),
            (biff34_sheet(3), "unresolved"),
            (bad_reserved, "nonzero reserved"),
            ([biff34_sheet(1), vec![0x1e, 1, 0]].concat(), "unclosed"),
            (
                [biff34_sheet(2), vec![0x24, 0, 0, 0, 0x1b, 0, 0, 0, 0]].concat(),
                "reference",
            ),
            (
                [
                    biff34_sheet(1),
                    vec![0x23, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x1b, 0, 0, 0, 0],
                ]
                .concat(),
                "external name",
            ),
            (biff34_sheet(1).repeat(MAX_STACK + 1), "nesting limit"),
        ] {
            let error = decode_older(&tokens, &[], &ctx, version, false, &mut |_| unreachable!())
                .err()
                .unwrap();
            assert!(error.contains(reason), "{error}");
        }
    }
}

#[test]
fn defined_names_reconstruct_complete_postfix_expressions_with_names() {
    for cell8 in [false, true] {
        for (hex, expected) in [
            ("1e010013", "-1"),
            ("1e01001e020003", "1+2"),
            ("1e01001e02000322010400", "SUM(1+2)"),
        ] {
            assert_eq!(
                decode_defined_name(&from_hex(hex), cell8, &[], &[]).unwrap(),
                expected
            );
        }
        let names = ["Rate".into()];
        let ctx = FormulaContext {
            defined_names: &names,
            repeat_names: None,
            repeat_links: None,
            ..context(cell8)
        };
        assert_eq!(
            decode_defined_name_with_context(&from_hex("23010000001e020005"), &[], &ctx)
                .unwrap()
                .expression,
            "Rate*2"
        );
        assert!(decode_defined_name(&from_hex("1e01001e0200"), cell8, &[], &[]).is_err());
        assert!(decode_defined_name(&from_hex("1e010003"), cell8, &[], &[]).is_err());
    }
}

#[test]
fn external_name_ranges_use_explicit_external_prefix_and_keep_name_relative_boundary() {
    let prefixes = [Some("'[01회 연습기출문제.cell]필터'!".into())];
    let ctx = FormulaContext {
        external_sheet_prefixes: &prefixes,
        deleted_sheets: &[],
        external_names: None,
        ..context(true)
    };
    let original = from_hex("3b0000010000000b00000000000500");
    assert_eq!(
        decode_defined_name_with_context(&original, &[], &ctx)
            .unwrap()
            .expression,
        "'[01회 연습기출문제.cell]필터'!$A$2:$F$12"
    );
    let mut relative = original;
    relative[12] |= 0x80;
    assert!(decode_defined_name_with_context(&relative, &[], &ctx).is_err());
    for prefix in ["book!", "'[book]sheet'", ""] {
        let prefixes = [Some(prefix.into())];
        let ctx = FormulaContext {
            external_sheet_prefixes: &prefixes,
            deleted_sheets: &[],
            external_names: None,
            ..context(true)
        };
        assert!(
            decode_defined_name_with_context(&from_hex("3a0000000000000000"), &[], &ctx).is_err()
        );
    }
}

#[test]
fn name_indices_keep_sheet_scope_quotes_and_empty_placeholders() {
    let names = [
        name_reference("Rate", Some("O'Brien")).unwrap(),
        String::new(),
        name_reference("Rate", Some("Other")).unwrap(),
        name_reference("Rate", None).unwrap(),
    ];
    let ctx = FormulaContext {
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(true)
    };
    assert_eq!(
        decode_with_context(&from_hex("2301000000230300000003"), &[], &ctx)
            .unwrap()
            .expression,
        "'O''Brien'!Rate+'Other'!Rate"
    );
    assert_eq!(
        decode_defined_name_with_context(&from_hex("2303000000230400000005"), &[], &ctx)
            .unwrap()
            .expression,
        "'Other'!Rate*Rate"
    );
    assert!(decode_with_context(&from_hex("2302000000"), &[], &ctx).is_err());
    for (name, sheet) in [("", None), ("Bad!Name", None), ("Rate", Some(""))] {
        assert!(name_reference(name, sheet).is_none());
    }
    for name in [
        "''!Rate",
        "'Sheet'Rate",
        "'Sheet'!",
        "'Unclosed!Rate",
        "'O'Brien'!Rate",
        "'Sheet'!Bad!Name",
    ] {
        let names = [name.into()];
        let ctx = FormulaContext {
            defined_names: &names,
            repeat_names: None,
            repeat_links: None,
            ..context(true)
        };
        assert!(
            decode_with_context(&from_hex("2301000000"), &[], &ctx).is_err(),
            "{name}"
        );
    }
    let keys = |names: &[&str]| names.iter().map(|name| name_case_key(name)).collect();
    for (global, local) in [("Rate", "rATE"), ("Δόση", "δόση"), ("Straße", "STRASSE")] {
        assert_eq!(
            workbook_name_reference(global, &keys(&[local])).as_deref(),
            Some(format!("[0]!{global}").as_str())
        );
    }
    assert_eq!(
        workbook_name_reference("Rate", &keys(&["Tax"])).unwrap(),
        "Rate"
    );
    assert!(workbook_name_reference("", &keys(&["Tax"])).is_none());
    assert!(workbook_name_reference("Bad!Name", &keys(&[])).is_none());
    let names = [
        workbook_name_reference("Rate", &keys(&["RATE"])).unwrap_or_default(),
        name_reference("RATE", Some("Local")).unwrap(),
    ];
    let ctx = FormulaContext {
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(false)
    };
    let decoded = decode_with_context(&from_hex("2301000000"), &[], &ctx).unwrap();
    assert_eq!(decoded.expression, "[0]!Rate");
    assert!(decoded.qualified_self_names);
    assert_eq!(
        decode_with_context(&from_hex("2302000000"), &[], &ctx)
            .unwrap()
            .expression,
        "'Local'!RATE"
    );
}

#[test]
fn original_cell8_name_array_uses_ancillary_bytes_and_reports_consumption() {
    // 8394de55/c50c7b4c NAME HTML_Control, physical NAME offsets7105/7216.
    let extra = from_hex(
        "0000000000000219000127002cd3dcc210c8200010d3e4b904d669d62800f5b2290027002100240042002400310031003a0024004900240031003900",
    );
    let result =
        decode_defined_name_with_context(&from_hex("6000000000000000"), &extra, &context(true))
            .unwrap();
    assert_eq!(result.expression, "{\"'팬시점 판매현황(답)'!$B$11:$I$19\"}");
    assert_eq!(result.extra_bytes_used, extra.len());
    let mut with_ui = extra.clone();
    with_ui.extend_from_slice(b"menu");
    assert_eq!(
        decode_defined_name_with_context(&from_hex("6000000000000000"), &with_ui, &context(true))
            .unwrap()
            .extra_bytes_used,
        extra.len()
    );
    for end in 0..extra.len() {
        assert!(
            decode_defined_name_with_context(
                &from_hex("6000000000000000"),
                &extra[..end],
                &context(true)
            )
            .is_err()
        );
    }
}

#[test]
fn array_constants_preserve_rows_columns_types_and_token_order() {
    for cell8 in [false, true] {
        let mut extra = if cell8 {
            from_hex("010001000000")
        } else {
            from_hex("010100")
        };
        extra.extend_from_slice(&from_hex(
            "01000000000000f83f040100000000000000100700000000000000020200004122",
        ));
        let result =
            decode_with_context(&from_hex("6000000000000000"), &extra, &context(cell8)).unwrap();
        assert_eq!(result.expression, "{1.5,TRUE;#DIV/0!,\"A\"\"\"}");
        assert_eq!(result.extra_bytes_used, extra.len());
        let single = if cell8 { "000000000000" } else { "000000" };
        let mut extra = from_hex(single);
        extra.extend_from_slice(&from_hex("01000000000000f03f"));
        extra.extend_from_slice(&from_hex(single));
        extra.extend_from_slice(&from_hex("010000000000000040"));
        assert_eq!(
            decode_with_context(
                &from_hex("6000000000000000600000000000000003"),
                &extra,
                &context(cell8)
            )
            .unwrap()
            .expression,
            "{1}+{2}"
        );
    }
}

#[test]
fn array_constants_reject_ambiguous_nulls_invalid_values_and_oversized_dimensions() {
    assert!(
        decode_with_context(
            &from_hex("2000000000000000"),
            &from_hex("00000001000000000000f03f"),
            &context(false)
        )
        .is_err()
    );
    for value in [
        "000000000000000000", // SerNil has no faithful literal spelling.
        "040200000000000000", // Invalid Boolean.
        "10ff00000000000000", // Unknown error.
        "01000000000000f87f", // Non-finite number.
        "0201000100d8",       // Invalid UTF-16.
        "030000000000000000", // Unknown type.
    ] {
        let extra = from_hex(&format!("000000{value}"));
        assert!(
            decode_with_context(&from_hex("6000000000000000"), &extra, &context(false)).is_err()
        );
    }
    assert!(
        decode_with_context(
            &from_hex("6000000000000000"),
            &from_hex("ffffffffffff"),
            &context(true)
        )
        .is_err()
    );
}

#[test]
fn shared_mode_requires_verified_origins_and_shared_token_grammar() {
    let ctx = context(false);
    assert_eq!(
        decode_shared_with_context(&from_hex("2cfffffec0"), &[], &ctx)
            .unwrap()
            .expression,
        "A4"
    );
    assert_eq!(
        decode_shared_with_context(&from_hex("2400000000"), &[], &ctx)
            .unwrap()
            .expression,
        "$A$1"
    );
    for hex in [
        "24000000c0",
        "250000010000400000",
        "3a000000000000",
        "6000000000000000",
        "1e01001e020010",
    ] {
        assert!(
            decode_shared_with_context(&from_hex(hex), &[], &ctx).is_err(),
            "{hex}"
        );
    }
    assert!(decode_array_with_context(&from_hex("2cfffffec0"), &[], &ctx).is_err());
    assert!(decode_array_with_context(&from_hex("2d0000010000c000c0"), &[], &ctx).is_err());
    assert_eq!(
        decode_array_with_context(&from_hex("24000000c0"), &[], &ctx)
            .unwrap()
            .expression,
        "A1"
    );
}

#[test]
fn cell8_shared_offsets_follow_low20_and_low14_modulo_arithmetic() {
    let ctx = context(true); // Explicit follower C5.
    for (hex, expected) in [
        ("2cfffffffffeff", "A4"),
        // Raw rows are masked before addition, including upper12 bits.
        ("2cffff0f00feff", "A4"),
        ("2c0200000001c0", "D7"),
        ("2cffffffff0100", "INVALID"),
        ("2cffffffff010080", "INVALID"),
        ("2c020000000100", "$B$3"),
        ("2cffffffff0180", "$B4"),
        ("2c02000000fe7f", "A$3"),
    ] {
        let result = decode_shared_with_context(&from_hex(hex), &[], &ctx);
        if expected == "INVALID" {
            assert!(result.is_err(), "{hex}");
        } else {
            assert_eq!(result.unwrap().expression, expected, "{hex}");
        }
    }
    assert_eq!(
        decode_shared_with_context(&from_hex("2dffffffff01000000feff01c0"), &[], &ctx)
            .unwrap()
            .expression,
        "A4:D6"
    );
    let first = FormulaContext {
        origin: CellAddress::new(1, 1).unwrap(),
        ..context(true)
    };
    assert_eq!(
        decode_shared_with_context(&from_hex("2cffffffffffff"), &[], &first)
            .unwrap()
            .expression,
        "XFD1048576"
    );
    let last = FormulaContext {
        origin: CellAddress::new(1_048_576, 16_384).unwrap(),
        ..context(true)
    };
    assert_eq!(
        decode_shared_with_context(&from_hex("2c0100000001c0"), &[], &last)
            .unwrap()
            .expression,
        "A1"
    );
    // Cell and ARRAY modes never inherit shared-offset interpretation.
    assert!(decode_with_context(&from_hex("2cfffffffffeff"), &[], &ctx).is_err());
    assert!(decode_array_with_context(&from_hex("2cfffffffffeff"), &[], &ctx).is_err());
    assert!(decode_shared_with_context(&from_hex("2c000010000000"), &[], &ctx).is_err());
}

#[test]
fn known_names_sheets_and_quote_escaping_require_resolved_context() {
    assert_eq!(
        decode(
            &from_hex("23010000001703000128c67cb778c7415a011701000174ac08"),
            true,
            CellAddress::new(15, 5).unwrap(),
            &[],
            &[],
            &["구분".into()]
        )
        .unwrap(),
        "COUNTIF(구분,\"온라인\")&\"건\""
    );
    assert_eq!(
        decode(
            &from_hex("3a000004000140"),
            false,
            CellAddress::new(1, 1).unwrap(),
            &["O'Brien".into()],
            &[Some(0)],
            &[]
        )
        .unwrap(),
        "'O''Brien'!B$5"
    );
    assert!(
        decode(
            &from_hex("3a000004000140"),
            false,
            CellAddress::new(1, 1).unwrap(),
            &["Sheet1".into()],
            &[None],
            &[]
        )
        .is_err()
    );
    assert!(decoded(&from_hex("2301000000"), false).is_err());
}

#[test]
fn missing_arguments_and_unions_keep_function_boundaries() {
    assert_eq!(
        decoded(&from_hex("1d01161e020042030100"), false).unwrap(),
        "IF(TRUE,,2)"
    );
    assert_eq!(
        decoded(&from_hex("240000000024010000001042010400"), false).unwrap(),
        "SUM(($A$1,$A$2))"
    );
    assert!(decoded(&[0x16], false).is_err());
    assert!(decoded(&[0x16, 0x13], false).is_err());
    assert_eq!(
        decoded(&from_hex("1e010019100000"), false).unwrap(),
        "SUM(1)"
    );
}

#[test]
fn macro_command_names_are_inert_derived_text_with_distinct_tables() {
    assert_eq!(
        decoded(&from_hex("1701005342017f81"), false).unwrap(),
        "WORKBOOK.HIDE(\"S\")"
    );
    assert_eq!(
        decoded(&from_hex("42009e81"), false).unwrap(),
        "WORKBOOK.PREV()"
    );
    assert_eq!(decoded(&from_hex("42003700"), false).unwrap(), "RETURN()");
    assert_eq!(decoded(&from_hex("41e100"), false).unwrap(), "END.IF()");
    // A fixed-function token cannot select Cetab; excess command arguments
    // and stack underflow must not become plausible-looking expressions.
    assert!(decoded(&from_hex("419e81"), false).is_err());
    assert!(decoded(&from_hex("1e010042019e81"), false).is_err());
    assert!(decoded(&from_hex("42017f81"), false).is_err());
    assert!(decoded(&from_hex("4200ffff"), false).is_err());
}

#[test]
fn named_future_functions_preserve_names_and_argument_boundaries() {
    let decode_name = |tokens: &[u8], cell8| {
        decode(
            tokens,
            cell8,
            CellAddress::new(15, 5).unwrap(),
            &[],
            &[],
            &["_xlfn.AVERAGEIF".into()],
        )
    };
    // Genuine Cell8 discovery: local name, two areas, Korean condition.
    let tokens = from_hex(
        "230100000025020000000b00000000c000c017040001c9b0d9b3b4c558b925020000000b00000004c004c04204ff00",
    );
    assert_eq!(
        decode_name(&tokens, true).unwrap(),
        "_xlfn.AVERAGEIF(A3:A12,\"냉동어류\",E3:E12)"
    );
    for class in [0x23, 0x43, 0x63] {
        let mut tokens = vec![class, 1, 0, 0, 0];
        tokens.extend(from_hex("1e0100164203ff00"));
        assert_eq!(decode_name(&tokens, false).unwrap(), "_xlfn.AVERAGEIF(1,)");
    }
    assert_eq!(
        decode_name(&from_hex("23010000004201ff00"), false).unwrap(),
        "_xlfn.AVERAGEIF()"
    );
}

#[test]
fn named_functions_reject_unproven_names_and_malformed_calls() {
    let decode_name = |tokens: &[u8]| {
        decode(
            tokens,
            false,
            CellAddress::new(1, 1).unwrap(),
            &[],
            &[],
            &["MyFunction".into()],
        )
    };
    for hex in [
        "4200ff00",             // no name
        "4202ff00",             // stack underflow
        "2301000000421fff00",   // excessive count
        "230100000021ff00",     // fixed-function token
        "1e01004201ff00",       // number as name
        "17010141004201ff00",   // string as name
        "2301000000154201ff00", // computed/parenthesized name
        "23000000004201ff00",   // zero name index
        "23020000004201ff00",   // unresolved name index
        "23010000004201ff80",   // Cetab must stay distinct
        "23010000004201ff",     // truncated token
    ] {
        assert!(decode_name(&from_hex(hex)).is_err(), "{hex}");
    }
    assert_eq!(
        decode_name(&from_hex("23010000004201ff00")).unwrap(),
        "MyFunction()"
    );
}

#[test]
fn unknown_incomplete_and_malformed_tokens_do_not_invent_text() {
    for tokens in [
        &[][..],
        &[0x03],
        &[0x1e, 1],
        &[0x1e, 1, 0, 0x1e, 2, 0],
        &[0x01, 0, 0, 0, 0],
        &[0x20, 0, 0, 0, 0, 0, 0, 0],
        &[0x1d, 2],
        &[0x1c, 0xff],
        &[0xff],
        &[0x41, 0xff, 0x7f],
        &[0x42, 0, 1, 0x80],
    ] {
        assert!(decoded(tokens, false).is_err(), "{tokens:02x?}");
    }
    let mut nan = vec![0x1f];
    nan.extend(f64::NAN.to_le_bytes());
    assert!(decoded(&nan, false).is_err());
    assert!(decoded(&vec![0x16; MAX_TOKEN_BYTES + 1], false).is_err());
    assert!(decoded(&vec![0x16; MAX_STACK + 1], false).is_err());
    let names = vec!["A".repeat(MAX_EXPRESSION_BYTES / 2 + 1)];
    assert!(
        decode(
            &from_hex("2301000000230100000008"),
            false,
            CellAddress::new(1, 1).unwrap(),
            &[],
            &[],
            &names
        )
        .is_err()
    );
}

#[test]
fn long_chains_render_iteratively_with_bounded_output() {
    let mut tokens = int(1);
    for _ in 0..10_000 {
        tokens.extend(int(1));
        tokens.push(0x03);
    }
    let text = decoded(&tokens, false).unwrap();
    assert_eq!(text.len(), 20_001);
    assert!(text.starts_with("1+1+1"));
}

#[test]
fn external_names_keep_supbook_indices_and_resolve_local_external_and_addin_names() {
    let links = ExternalNames {
        older: None,
        xti_books: vec![Some(0), Some(1), Some(2), None],
        local_books: vec![true, false, false],
        names: vec![
            vec![],
            vec![Some("COMPLEX".into())],
            vec![Some("'[book.xls]Local Sheet'!Rate".into()), None],
        ],
    };
    let names = vec!["'Sheet 2'!Rate".into()];
    let ctx = FormulaContext {
        external_names: Some(&links),
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(false)
    };
    for (tokens, expected) in [
        ("59000001000000", "'Sheet 2'!Rate"),
        ("390100010000001e03001e04004203ff00", "COMPLEX(3,4)"),
        ("59020001000000", "'[book.xls]Local Sheet'!Rate"),
    ] {
        assert_eq!(
            decode_with_context(&from_hex(tokens), &[], &ctx)
                .unwrap()
                .expression,
            expected
        );
    }
    for tokens in [
        "39010000000000",
        "39010002000000",
        "39020002000000",
        "39030001000000",
        "39040001000000",
        "390100010000",
    ] {
        assert!(
            decode_with_context(&from_hex(tokens), &[], &ctx).is_err(),
            "{tokens}"
        );
    }
    let ctx = FormulaContext { cell8: true, ..ctx };
    assert!(decode_with_context(&from_hex("39010001000000"), &[], &ctx).is_err());
}

#[test]
fn dde_identity_is_an_inert_operand_and_never_a_named_function() {
    let identity = dde_reference("O'Brien", "DATA", "ABC,Last,1,0,2").unwrap();
    assert_eq!(identity, "'O''Brien'|'DATA'!'ABC,Last,1,0,2'");
    let links = ExternalNames {
        older: None,
        xti_books: vec![Some(0)],
        local_books: vec![false],
        names: vec![vec![Some(identity.clone())]],
    };
    let ctx = FormulaContext {
        external_names: Some(&links),
        ..context(false)
    };
    let tokens = from_hex("590000010000001e020005");
    assert_eq!(
        decode_with_context(&tokens, &[], &ctx).unwrap().expression,
        format!("{identity}*2")
    );
    assert!(
        decode_with_context(&from_hex("390000010000004201ff00"), &[], &ctx)
            .err()
            .unwrap()
            .contains("named function")
    );
    for spelling in [
        "'MTX'|'DATA'!Item",
        "'MTX'|'DATA'!''",
        "'MTX'|'DATA'!'Item'+1",
        "'MTX'|'DATA'!'\n'",
        "'MTX'|DATA!'Item'",
    ] {
        assert!(!valid_dde_reference(spelling), "{spelling:?}");
    }
    for item in ["", "\0", &"x".repeat(256)] {
        assert!(dde_reference("MTX", "DATA", item).is_none());
    }
}

#[test]
fn rule_grammars_resolve_anchored_offsets_names_and_list_areas() {
    let names = ["Rate".into()];
    let sheets = ["Source".into()];
    let xti = [Some(0)];
    let ctx = FormulaContext {
        origin: "D5".parse().unwrap(),
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        sheet_names: &sheets,
        extern_sheets: &xti,
        ..context(false)
    };
    let decode = |hex, kind| {
        decode_rule_with_context(&from_hex(hex), &[], &ctx, kind).map(|decoded| decoded.expression)
    };
    assert_eq!(
        decode(
            "44020001c0",
            RuleFormulaKind::Validation {
                list_formula1: false
            }
        )
        .unwrap(),
        "B3"
    );
    assert_eq!(
        decode(
            "4cffffffff",
            RuleFormulaKind::Validation {
                list_formula1: false
            }
        )
        .unwrap(),
        "C4"
    );
    assert_eq!(
        decode(
            "43010000001e010003",
            RuleFormulaKind::Validation {
                list_formula1: false
            }
        )
        .unwrap(),
        "Rate+1"
    );
    assert_eq!(
        decode(
            "4dffff0000ffff00c042010400",
            RuleFormulaKind::Validation {
                list_formula1: false
            }
        )
        .unwrap(),
        "SUM(C4:D5)"
    );
    assert!(
        decode(
            "4dffff0000ffff00c0",
            RuleFormulaKind::Validation {
                list_formula1: false
            }
        )
        .is_err()
    );
    let list = RuleFormulaKind::Validation {
        list_formula1: true,
    };
    let scalar = RuleFormulaKind::Validation {
        list_formula1: false,
    };
    assert_eq!(
        decode("3b00000000010000000100", list).unwrap(),
        "'Source'!$A$1:$B$2"
    );
    assert!(decode("3b00000000010000000100", scalar).is_err());
    assert!(decode("3b0000000001000000010042010400", list).is_err());
    for invalid in [
        "210580",
        "39000001000000",
        "1e01001e020010",
        "1e01001e02000f",
    ] {
        assert!(
            decode(
                invalid,
                RuleFormulaKind::Validation {
                    list_formula1: false
                }
            )
            .is_err(),
            "{invalid}"
        );
    }
    let native = FormulaContext { cell8: true, ..ctx };
    assert_eq!(
        decode_rule_with_context(
            &from_hex("4cffff0f00ffff"),
            &[],
            &native,
            RuleFormulaKind::Validation {
                list_formula1: false
            }
        )
        .unwrap()
        .expression,
        "C4"
    );
    // The same native offset token remains unsupported in an ordinary
    // cell without shared/rule origin semantics.
    assert!(decode_with_context(&from_hex("4cffff0f00ffff"), &[], &native).is_err());
}

#[test]
fn missing_sheet_is_explicit_but_unresolved_sheet_is_not_invented() {
    // Original 31749.xls _Proj!J3 uses missing-sheet XTI 3.
    let tokens = from_hex("5a03000b001fc0");
    let deleted = [false, false, false, true];
    let ctx = FormulaContext {
        deleted_sheets: &deleted,
        ..context(false)
    };
    assert_eq!(
        decode_with_context(&tokens, &[], &ctx).unwrap().expression,
        "#REF!AF12"
    );
    assert!(decode_with_context(&tokens, &[], &context(false)).is_err());
    assert!(decode_with_context(&tokens[..6], &[], &ctx).is_err());
    assert!(decode_with_context(&from_hex("5a04000b001fc0"), &[], &ctx).is_err());
}

#[test]
fn older_layouts_use_original_string_reference_name_and_function_widths() {
    let sheets = vec!["O'Brien".into(), "Last".into()];
    let names = vec!["Rate".into()];
    let ctx = FormulaContext {
        sheet_names: &sheets,
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(false)
    };
    let decode = |text: &str, version, named| {
        decode_older(&from_hex(text), &[], &ctx, version, named, &mut |b| {
            Ok(b.iter().map(|b| char::from(*b)).collect())
        })
        .map(|d| d.expression)
    };
    for version in 2..=5 {
        assert_eq!(decode("44054001", version, false).unwrap(), "B$6");
        let attr = if version == 2 { "191000" } else { "19100000" };
        assert_eq!(
            decode(&format!("25000002000102{attr}"), version, false).unwrap(),
            "SUM($B$1:$C$3)"
        );
        assert_eq!(
            decode(&format!("1703612262{attr}"), version, false).unwrap(),
            "SUM(\"a\"\"b\")"
        );
        assert!(decode("4405c001", version, true).is_err());
        assert!(decode("4c000001", version, false).is_err());
    }
    assert_eq!(decode("1e05004118", 2, false).unwrap(), "ABS(5)");
    assert_eq!(decode("1e0500411800", 4, false).unwrap(), "ABS(5)");
    assert!(decode("1e0500411800", 3, false).is_err());
    assert_eq!(decode("4301000000000000", 2, false).unwrap(), "Rate");
    assert_eq!(decode("4301000000000000000000", 4, false).unwrap(), "Rate");
    assert_eq!(
        decode("430100000000000000000000000000", 5, false).unwrap(),
        "Rate"
    );
    assert_eq!(
        decode("3affff000000000000000000000100000000", 5, false).unwrap(),
        "'O''Brien:Last'!$A$1"
    );
    assert!(decode("3a0100000000000000000000000000000000", 5, false).is_err());
    assert!(decode("3affff000000000000000000000100000000", 4, false).is_err());
}

#[test]
fn rule_constants_parse_strings_and_scalars_without_inventing_reference_origins() {
    assert_eq!(
        decode_rule_constants(&from_hex("1e02001e030003")).unwrap(),
        "2+3"
    );
    assert_eq!(
        decode_rule_constants(&from_hex("170400413a4232")).unwrap(),
        "\"A:B2\""
    );
    assert_eq!(
        decode_rule_constants(&from_hex("170300390059")).unwrap(),
        "\"9\u{0}Y\""
    );
    assert_eq!(
        decode_rule_constants(&from_hex("1e0500411800")).unwrap(),
        "ABS(5)"
    );
    for text in [
        "2400000000",
        "2c00000000",
        "2301000000",
        "39000001000000",
        "42000080",
        "ff",
    ] {
        assert!(decode_rule_constants(&from_hex(text)).is_err(), "{text}");
    }
}

#[test]
fn names_that_spell_cells_or_booleans_never_change_operand_identity() {
    for name in ["A1", "a1", "IV65536", "TRUE", "false", "R1C1", "c1r1"] {
        assert!(name_reference(name, None).is_none(), "{name}");
        assert!(name_reference(name, Some("Sheet")).is_none(), "{name}");
        let names = vec![name.into()];
        let links = ExternalNames {
            older: None,
            xti_books: vec![Some(0)],
            local_books: vec![false],
            names: vec![vec![Some(name.into())]],
        };
        let ctx = FormulaContext {
            defined_names: &names,
            repeat_names: None,
            repeat_links: None,
            external_names: Some(&links),
            ..context(false)
        };
        assert!(
            decode_with_context(&from_hex("2301000000"), &[], &ctx).is_err(),
            "{name}"
        );
        assert!(
            decode_with_context(&from_hex("39000001000000"), &[], &ctx).is_err(),
            "{name}"
        );
        assert!(
            decode_older(
                &from_hex("4301000000000000"),
                &[],
                &ctx,
                2,
                false,
                &mut |_| unreachable!()
            )
            .is_err()
        );
    }
    let names = vec!["On2".into()];
    let biff = FormulaContext {
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(false)
    };
    assert_eq!(
        decode_with_context(&from_hex("2301000000"), &[], &biff)
            .unwrap()
            .expression,
        "On2"
    );
    let cell8 = FormulaContext {
        cell8: true,
        ..biff
    };
    assert!(decode_with_context(&from_hex("2301000000"), &[], &cell8).is_err());
    assert!(!valid_name_reference("XFD1048576", true));
    assert!(valid_name_reference("XFD1048576", false));
    for name in [
        "Rate",
        "A1_Rate",
        "R1C1_Rate",
        "TRUE_value",
        "C0R1",
        "_xlfn.AVERAGEIF",
    ] {
        assert!(name_reference(name, None).is_some(), "{name}");
    }
}

#[test]
fn older_arrays_memory_and_shared_offsets_keep_version_widths() {
    for version in 2..=5 {
        let ctx = FormulaContext {
            origin: CellAddress::new(3, 3).unwrap(),
            ..context(false)
        };
        let mut array = vec![0x60];
        array.extend(vec![0; if version == 2 { 6 } else { 7 }]);
        let mut extra = vec![2, 1, 0, 1];
        extra.extend(3.5f64.to_le_bytes());
        extra.extend([2, 3, b'a', b'"', b'b']);
        let decoded = decode_older(&array, &extra, &ctx, version, false, &mut |b| {
            Ok(String::from_utf8(b.to_vec()).unwrap())
        })
        .unwrap();
        assert_eq!(decoded.expression, "{3.5,\"a\"\"b\"}");
        assert_eq!(decoded.extra_bytes_used, extra.len());
        assert!(
            decode_older(
                &array,
                &extra[..extra.len() - 1],
                &ctx,
                version,
                false,
                &mut |_| Ok(String::new())
            )
            .is_err()
        );
        let reference = from_hex("24000000240100010f");
        let mut memory = vec![0x46];
        memory.extend(vec![0; if version == 2 { 3 } else { 4 }]);
        if version == 2 {
            memory.push(reference.len() as u8);
        } else {
            memory.extend((reference.len() as u16).to_le_bytes());
        }
        memory.extend(reference);
        let cache = from_hex("0100000001000001");
        let decoded = decode_older(
            &memory,
            &cache,
            &ctx,
            version,
            false,
            &mut |_| unreachable!(),
        )
        .unwrap();
        assert_eq!(decoded.expression, "$A$1 $B$2");
        assert_eq!(decoded.extra_bytes_used, 8);
        assert!(
            decode_older(
                &memory,
                &cache[..7],
                &ctx,
                version,
                false,
                &mut |_| unreachable!()
            )
            .is_err()
        );
        let shared = from_hex("4cffffff");
        assert_eq!(
            decode_older_mode(
                &shared,
                &[],
                &ctx,
                version,
                OlderFormulaMode::Shared,
                &mut |_| unreachable!()
            )
            .unwrap()
            .expression,
            "B2"
        );
        let wrap = FormulaContext {
            origin: CellAddress::new(1, 1).unwrap(),
            ..ctx
        };
        assert_eq!(
            decode_older_mode(
                &shared,
                &[],
                &wrap,
                version,
                OlderFormulaMode::Shared,
                &mut |_| unreachable!()
            )
            .unwrap()
            .expression,
            "IV16384"
        );
        assert!(
            decode_older_mode(
                &shared,
                &[],
                &wrap,
                version,
                OlderFormulaMode::Array,
                &mut |_| unreachable!()
            )
            .is_err()
        );
    }
}

#[test]
fn older_external_names_and_external_cells_follow_their_own_link_table() {
    let links = ExternalNames {
        older: None,
        xti_books: vec![Some(0)],
        local_books: vec![false],
        names: vec![vec![Some("ISODD".into())]],
    };
    let prefixes = [Some("'[book.xls]Sheet'!".into())];
    let ctx = FormulaContext {
        external_names: Some(&links),
        external_sheet_prefixes: &prefixes,
        ..context(false)
    };
    let mut name = vec![0x39, 1, 0];
    name.extend([0; 8]);
    name.extend(1u16.to_le_bytes());
    name.extend([0; 12]);
    name.extend(from_hex("1e01004202ff00"));
    assert_eq!(
        decode_older(&name, &[], &ctx, 5, false, &mut |_| unreachable!())
            .unwrap()
            .expression,
        "ISODD(1)"
    );
    let mut cell = vec![0x3a, 1, 0];
    cell.extend([0; 12]);
    cell.extend([0, 0, 0]);
    assert_eq!(
        decode_older(&cell, &[], &ctx, 5, false, &mut |_| unreachable!())
            .unwrap()
            .expression,
        "'[book.xls]Sheet'!$A$1"
    );
    assert!(
        decode_older(
            &cell,
            &[],
            &context(false),
            5,
            false,
            &mut |_| unreachable!()
        )
        .is_err()
    );
    for end in 0..cell.len() {
        assert!(decode_older(&cell[..end], &[], &ctx, 5, false, &mut |_| unreachable!()).is_err());
    }
}

#[test]
fn canonical_self_workbook_names_keep_original_index_identity_under_shadowing() {
    let names = ["[0]!광고종류".into(), "'제1작업'!광고종류".into()];
    let ctx = FormulaContext {
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        ..context(true)
    };
    let decoded = decode_with_context(&from_hex("2301000000230200000003"), &[], &ctx).unwrap();
    assert_eq!(decoded.expression, "[0]!광고종류+'제1작업'!광고종류");
    assert!(decoded.qualified_self_names);
    for invalid in ["[1]!Rate", "[0]!TRUE", "[0]!A1", "[0]!", "[0]!Bad!Name"] {
        let names = [invalid.into()];
        let ctx = FormulaContext {
            defined_names: &names,
            repeat_names: None,
            repeat_links: None,
            ..context(false)
        };
        assert!(decode_with_context(&from_hex("2301000000"), &[], &ctx).is_err());
    }
}

#[test]
fn native_repeat_names_require_physical_provenance_and_never_become_range_endpoints() {
    use crate::legacy::record::Record;

    // Even a non-renderable forward definition is structurally stable. The
    // physical target spelling remains the existing canonical catalog label.
    let mut data = vec![0; 15];
    data[3] = 4;
    data[4..6].copy_from_slice(&5u16.to_le_bytes());
    for character in "Rate".encode_utf16() {
        data.extend(character.to_le_bytes());
    }
    data.extend([0x23, 0xff, 0xff, 0xff, 0xff]);
    assert!(repeat_names::definition_allowed(&data));
    let records = [Record {
        id: 0x18,
        offset: 0,
        header_size: 4,
        data: &data,
    }];
    let names = ["Rate".into()];
    let base = FormulaContext {
        defined_names: &names,
        ..context(true)
    };
    let ctx = FormulaContext {
        repeat_names: Some(repeat_names::Catalog::new(&records, 1, true)),
        ..base
    };
    for class in [0x23, 0x43, 0x63] {
        let token = [class, 1, 0, 0, 0];
        let decoded = decode_with_context(&token, &[], &ctx).unwrap();
        assert_eq!(decoded.expression, "Rate");
        assert!(decoded.ordinary_repeat_text);
        for unavailable in [None, Some(repeat_names::Catalog::new(&records, 1, false))] {
            let unavailable_ctx = FormulaContext {
                repeat_names: unavailable,
                ..ctx
            };
            let ordinary = decode_with_context(&token, &[], &unavailable_ctx).unwrap();
            assert_eq!(ordinary.expression, "Rate");
            assert!(!ordinary.ordinary_repeat_text);
            assert!(
                decode_with_context(&[0x1e, 1, 0], &[], &unavailable_ctx)
                    .unwrap()
                    .ordinary_repeat_text
            );
        }
        // Parenthesized Name is still an atom, never an admitted reference
        // endpoint, even when its token class says reference.
        let mut reference = token.to_vec();
        reference.extend([0x15, 0x24, 0, 0, 0, 0, 0, 0, 0x11]);
        let decoded = decode_with_context(&reference, &[], &ctx).unwrap();
        assert!(!decoded.ordinary_repeat_text);
        assert!(
            !decode_shared_with_context(&token, &[], &ctx)
                .unwrap()
                .ordinary_repeat_text
        );
        assert!(
            !decode_defined_name_with_context(&token, &[], &ctx)
                .unwrap()
                .ordinary_repeat_text
        );
    }
    let ordinary_error = decode_with_context(&[0x23, 2, 0, 0, 0], &[], &ctx)
        .err()
        .unwrap();
    let unavailable = FormulaContext {
        repeat_names: None,
        repeat_links: None,
        ..ctx
    };
    assert_eq!(
        decode_with_context(&[0x23, 2, 0, 0, 0], &[], &unavailable)
            .err()
            .unwrap(),
        ordinary_error
    );
}

#[test]
fn native_namex_is_cell_only_and_checks_the_raw_expansion_marker() {
    use crate::legacy::record::Record;

    let record = |id, data| Record {
        id,
        offset: 0,
        header_size: 4,
        data,
    };
    let mut data = vec![0; 15];
    data[3] = 4;
    for unit in "Rate".encode_utf16() {
        data.extend(unit.to_le_bytes());
    }
    let records = [record(0x18, data.as_slice())];
    let names = ["Rate".into()];
    let links = [repeat_links::Link::new(0, 0xffff, 0xfffe, true)];
    let mut globals = repeat_links::Globals::new();
    globals.observe(record(0x1ae, &[1, 0, 1, 4]));
    globals.observe(record(0x17, &[1, 0, 0, 0, 0xff, 0xff, 0xfe, 0xff]));
    let ctx = FormulaContext {
        defined_names: &names,
        repeat_names: Some(repeat_names::Catalog::new(&records, 1, true)),
        repeat_links: Some(globals.catalog(&links, 1, true, true, Some(0))),
        ..context(true)
    };
    for class in [0x39, 0x59, 0x79] {
        let tokens = [class, 0, 0, 1, 0, 0xff, 0xff];
        let decoded = decode_with_context(&tokens, &[], &ctx).unwrap();
        assert_eq!(decoded.expression, "[0]!Rate");
        assert!(decoded.ordinary_repeat_text);
        for mode in [
            FormulaMode::Shared,
            FormulaMode::Array,
            FormulaMode::Name,
            FormulaMode::RuleConstants,
        ] {
            assert!(decode_mode(&tokens, &[], &ctx, mode).is_err());
        }
        let unavailable = FormulaContext {
            repeat_names: None,
            ..ctx
        };
        assert!(decode_with_context(&tokens, &[], &unavailable).is_err());
        let unavailable = FormulaContext {
            repeat_links: None,
            ..ctx
        };
        assert!(decode_with_context(&tokens, &[], &unavailable).is_err());
    }
    // A usable supplied label must not hide the physical expansion marker.
    let mut marker_data = data.clone();
    marker_data[15..17].copy_from_slice(&1u16.to_le_bytes());
    let records = [record(0x18, marker_data.as_slice())];
    let catalog = repeat_names::Catalog::new(&records, 1, true);
    assert!(catalog.target_allowed(1, "Rate"));
    assert!(catalog.namex_reference(1, "Rate").is_none());
}

#[test]
fn native_local_3d_repeat_atoms_require_physical_catalog_and_keep_endpoint_exclusion() {
    use crate::legacy::record::Record;

    let sheets = ["O'Brien".into(), "끝".into()];
    let extern_sheets = [Some(0), None];
    let prefixes = [None, Some("'O''Brien:끝'!".into())];
    let links = [
        repeat_links::Link::new(0, 0, 0, true),
        repeat_links::Link::new(0, 0, 1, true),
    ];
    let mut globals = repeat_links::Globals::new();
    for (id, data) in [
        (0x01ae, &[99, 0, 1, 4][..]),
        (0x0017, &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0][..]),
    ] {
        globals.observe(Record {
            id,
            offset: 0,
            header_size: 4,
            data,
        });
    }
    let ctx = FormulaContext {
        sheet_names: &sheets,
        extern_sheets: &extern_sheets,
        external_sheet_prefixes: &prefixes,
        repeat_links: Some(globals.catalog(&links, sheets.len(), true, true, Some(0))),
        ..context(true)
    };
    for class in [0, 0x20, 0x40] {
        let reference = vec![0x3a + class, 0, 0, 10, 0, 0, 0, 5, 0xc0];
        let area = vec![0x3b + class, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0xc0, 1, 0xc0];
        for (token, expected) in [(reference, "'O''Brien'!F11"), (area, "'O''Brien:끝'!A1:B2")] {
            let decoded = decode_with_context(&token, &[], &ctx).unwrap();
            assert_eq!(decoded.expression, expected);
            assert!(decoded.ordinary_repeat_text);
            for eligibility in [
                None,
                Some(globals.catalog(&links, sheets.len(), true, false, Some(0))),
            ] {
                let unavailable = FormulaContext {
                    repeat_links: eligibility,
                    ..ctx
                };
                let decoded = decode_with_context(&token, &[], &unavailable).unwrap();
                assert_eq!(decoded.expression, expected);
                assert!(!decoded.ordinary_repeat_text);
                assert!(
                    decode_with_context(&[0x1e, 1, 0], &[], &unavailable)
                        .unwrap()
                        .ordinary_repeat_text
                );
            }
            for operator in [0x0f, 0x10, 0x11] {
                let mut composed = token.clone();
                composed.extend([0x15, 0x24, 0, 0, 0, 0, 0, 0, operator]);
                assert!(
                    !decode_with_context(&composed, &[], &ctx)
                        .unwrap()
                        .ordinary_repeat_text
                );
            }
            assert!(
                !decode_array_with_context(&token, &[], &ctx)
                    .unwrap()
                    .ordinary_repeat_text
            );
            assert!(decode_shared_with_context(&token, &[], &ctx).is_err());
            assert!(
                !decode_with_context(&token, &[0], &ctx)
                    .unwrap()
                    .ordinary_repeat_text
            );
        }
    }
    let unknown = [0x3a, 2, 0, 0, 0, 0, 0, 0, 0];
    let unavailable = FormulaContext {
        repeat_links: None,
        ..ctx
    };
    assert_eq!(
        decode_with_context(&unknown, &[], &ctx).err(),
        decode_with_context(&unknown, &[], &unavailable).err()
    );
}

#[test]
fn memory_text_preserves_saved_grouping_and_operand_coercion() {
    let body = [native_reference(0, 0), native_reference(1, 1), vec![0x11]].concat();
    for kind in [0x26, 0x27, 0x28, 0x29] {
        for class in [0, 0x20, 0x40] {
            let tokens = native_memory(kind + class, &body);
            let extra = if kind == 0x26 {
                [1u32.to_le_bytes().to_vec(), vec![0xff; 16]].concat()
            } else {
                vec![]
            };
            let result = decode_with_context(&tokens, &extra, &context(true)).unwrap();
            assert!(result.ordinary_repeat_text);
            assert_eq!(
                decode_native_table_tokens(&tokens, &extra).unwrap(),
                "$A$1:$B$2"
            );
            for available in [0, extra.len().saturating_sub(1), 65536 + extra.len()] {
                assert_eq!(
                    decode_native_table_tokens_with_context(&tokens, &extra, None, available)
                        .is_ok(),
                    extra.len() <= available & 65535
                );
            }
        }
    }
    let right = native_memory(0x29, &body);
    let bare = [native_reference(2, 2), right.clone(), vec![0x11]].concat();
    assert!(
        !decode_with_context(&bare, &[], &context(true))
            .unwrap()
            .ordinary_repeat_text
    );
    assert!(decode_native_table_tokens(&bare, &[]).is_err());
    let grouped = [native_reference(2, 2), right, vec![0x15, 0x11]].concat();
    assert_eq!(
        decode_native_table_tokens(&grouped, &[]).unwrap(),
        "$C$3:($A$1:$B$2)"
    );
    assert!(
        decode_with_context(&grouped, &[], &context(true))
            .unwrap()
            .ordinary_repeat_text
    );
}

#[test]
fn memory_text_observes_control_headers_and_shared_auxiliary_bounds() {
    let body = [native_reference(0, 0), native_reference(1, 1), vec![0x11]].concat();
    let branch = native_memory(0x26, &body);
    let extra = [1u32.to_le_bytes().to_vec(), vec![0xff; 16]].concat();
    let mut tokens = [
        vec![0x1e, 1, 0, 0x19, 2],
        ((branch.len() + 4) as u16).to_le_bytes().to_vec(),
        branch.clone(),
        vec![0x19, 8, 3, 0, 0x42, 2, 1, 0],
    ]
    .concat();
    assert_eq!(
        decode_native_table_tokens(&tokens, &extra).unwrap(),
        "IF(1,$A$1:$B$2)"
    );
    assert!(
        decode_with_context(&tokens, &extra, &context(true))
            .unwrap()
            .ordinary_repeat_text
    );
    tokens[5] -= 1;
    assert!(decode_native_table_tokens(&tokens, &extra).is_err());
    for count in [1023u32, 1024] {
        let extra = [
            count.to_le_bytes().to_vec(),
            vec![0xff; count as usize * 16],
        ]
        .concat();
        let ordinary = decode_with_context(&branch, &extra, &context(true)).unwrap();
        assert_eq!(ordinary.ordinary_repeat_text, count == 1023);
        assert_eq!(
            decode_native_table_tokens(&branch, &extra).is_ok(),
            count == 1023
        );
        assert_eq!(ordinary.expression, "$A$1:$B$2");
    }
}

#[test]
fn repeated_native_arrays_preserve_value_classes_and_complete_auxiliary_data() {
    let extra =
        from_hex("01000100000001000000000000f83f040100000000000000100700000000000000020200004122");
    for class in [0x40, 0x60] {
        let tokens = [vec![class], vec![0; 7]].concat();
        let result = decode_with_context(&tokens, &extra, &context(true)).unwrap();
        assert_eq!(result.expression, "{1.5,TRUE;#DIV/0!,\"A\"\"\"}");
        assert!(result.ordinary_repeat_text);
        for end in 0..extra.len() {
            assert!(decode_with_context(&tokens, &extra[..end], &context(true)).is_err());
        }
        let tail = [extra.clone(), vec![0xff]].concat();
        let result = decode_with_context(&tokens, &tail, &context(true)).unwrap();
        assert!(!result.ordinary_repeat_text);
        assert_eq!(result.extra_bytes_used, extra.len());
    }
}

#[test]
fn repeated_native_array_strings_consume_flags_and_escape_unicode() {
    for flags in [0u8, 1, 4, 5, 8, 9, 12, 13] {
        let value = if flags & 1 != 0 { "가😀\"" } else { "A\"" };
        let units: Vec<_> = value.encode_utf16().collect();
        let mut extra = vec![0; 6];
        extra.push(2);
        extra.extend((units.len() as u16).to_le_bytes());
        extra.push(flags);
        if flags & 8 != 0 {
            extra.extend(1u16.to_le_bytes());
        }
        if flags & 4 != 0 {
            extra.extend(3u32.to_le_bytes());
        }
        if flags & 1 != 0 {
            extra.extend(units.into_iter().flat_map(u16::to_le_bytes));
        } else {
            extra.extend(value.as_bytes());
        }
        if flags & 8 != 0 {
            extra.extend([0x19; 4]);
        }
        if flags & 4 != 0 {
            extra.extend([0x19; 3]);
        }
        let tokens = from_hex("6000000000000000");
        let result = decode_with_context(&tokens, &extra, &context(true)).unwrap();
        assert_eq!(
            result.expression,
            format!("{{\"{}\"}}", value.replace('"', "\"\""))
        );
        assert!(result.ordinary_repeat_text);
    }
}

#[test]
fn repeated_native_text_withholds_nul_and_unmatched_error_spelling() {
    let array = from_hex("6000000000000000");
    for (scalar, value, expected, eligible) in [
        (
            from_hex("17030000410042"),
            from_hex("02030000410042"),
            "\"A\0B\"",
            false,
        ),
        (
            from_hex("1c2b"),
            from_hex("102b00000000000000"),
            "#GETTING_DATA",
            false,
        ),
        (
            from_hex("1c2a"),
            from_hex("102a00000000000000"),
            "#N/A",
            true,
        ),
        (
            from_hex("1c00"),
            from_hex("100000000000000000"),
            "#NULL!",
            true,
        ),
        (
            from_hex("1c07"),
            from_hex("100700000000000000"),
            "#DIV/0!",
            true,
        ),
        (
            from_hex("1c0f"),
            from_hex("100f00000000000000"),
            "#VALUE!",
            true,
        ),
        (
            from_hex("1c17"),
            from_hex("101700000000000000"),
            "#REF!",
            true,
        ),
        (
            from_hex("1c1d"),
            from_hex("101d00000000000000"),
            "#NAME?",
            true,
        ),
        (
            from_hex("1c24"),
            from_hex("102400000000000000"),
            "#NUM!",
            true,
        ),
        (
            from_hex("1d00"),
            from_hex("040000000000000000"),
            "FALSE",
            true,
        ),
        (
            from_hex("1d01"),
            from_hex("040100000000000000"),
            "TRUE",
            true,
        ),
    ] {
        let extra = [vec![0; 6], value].concat();
        for (tokens, extra, expected) in [
            (&scalar, &[][..], expected.to_owned()),
            (&array, extra.as_slice(), format!("{{{expected}}}")),
        ] {
            let result = decode_with_context(tokens, extra, &context(true)).unwrap();
            assert_eq!(result.expression, expected);
            assert_eq!(result.ordinary_repeat_text, eligible);
            assert_eq!(decode_native_table_tokens(tokens, extra).unwrap(), expected);
        }
    }
}

#[test]
fn repeated_native_arrays_share_memory_capacity_in_token_order() {
    let array = from_hex("6000000000000000");
    let body = [native_reference(0, 0), native_reference(1, 1), vec![0x11]].concat();
    let memory = native_memory(0x26, &body);
    // 1023 memory ranges occupy 16370 converted bytes; an array Boolean
    // occupies 10 more, whereas a number occupies 17 and exceeds the cap.
    let cache = [1023u32.to_le_bytes().to_vec(), vec![0xff; 1023 * 16]].concat();
    for (value, literal, eligible) in [
        (from_hex("040100000000000000"), "TRUE", true),
        (from_hex("01000000000000f03f"), "1", false),
    ] {
        let extra = [vec![0; 6], value].concat();
        for first in [true, false] {
            let (tokens, auxiliary, expected) = if first {
                (
                    [array.clone(), memory.clone(), from_hex("42020400")].concat(),
                    [extra.clone(), cache.clone()].concat(),
                    format!("SUM({{{literal}}},$A$1:$B$2)"),
                )
            } else {
                (
                    [memory.clone(), array.clone(), from_hex("42020400")].concat(),
                    [cache.clone(), extra.clone()].concat(),
                    format!("SUM($A$1:$B$2,{{{literal}}})"),
                )
            };
            let result = decode_with_context(&tokens, &auxiliary, &context(true)).unwrap();
            assert_eq!(result.expression, expected);
            assert_eq!(result.ordinary_repeat_text, eligible);
        }
    }
}

#[test]
fn repeated_native_arrays_observe_control_offsets_and_reference_operands() {
    let array = from_hex("6000000000000000");
    let extra = from_hex("00000000000001000000000000f03f");
    let mut tokens = [
        from_hex("1e010019020c00"),
        array.clone(),
        from_hex("1908030042020100"),
    ]
    .concat();
    let result = decode_with_context(&tokens, &extra, &context(true)).unwrap();
    assert_eq!(result.expression, "IF(1,{1})");
    assert!(result.ordinary_repeat_text);
    tokens[5] -= 1;
    assert!(
        !decode_with_context(&tokens, &extra, &context(true))
            .unwrap()
            .ordinary_repeat_text
    );
    let tokens = [array.clone(), array, vec![0x11]].concat();
    assert!(
        !decode_with_context(&tokens, &[extra.clone(), extra].concat(), &context(true))
            .unwrap()
            .ordinary_repeat_text
    );
}

#[test]
fn native_memory_n_payloads_are_transparent_without_operands_or_caches() {
    for class in [0x2e, 0x2f, 0x4e, 0x4f, 0x6e, 0x6f] {
        for word in [0u16, 1, 0x1926, u16::MAX] {
            let marker = [vec![class], word.to_le_bytes().to_vec()].concat();
            for tokens in [
                [marker.clone(), int(7)].concat(),
                [int(7), marker.clone()].concat(),
                [int(3), marker.clone(), int(4), vec![3]].concat(),
            ] {
                let result = decode_with_context(&tokens, &[], &context(true)).unwrap();
                let expected = if tokens.len() == 10 { "3+4" } else { "7" };
                assert_eq!(result.expression, expected);
                assert_eq!(result.extra_bytes_used, 0);
                assert!(result.ordinary_repeat_text);
                assert_eq!(decode_native_table_tokens(&tokens, &[]).unwrap(), expected);
                let tailed = decode_with_context(&tokens, &[0xff], &context(true)).unwrap();
                assert_eq!(tailed.expression, expected);
                assert!(!tailed.ordinary_repeat_text);
                assert!(decode_native_table_tokens(&tokens, &[0xff]).is_err());
            }
            // A marker alone never supplies a missing expression operand.
            assert!(decode_with_context(&marker, &[], &context(true)).is_err());
            for end in 1..3 {
                let truncated = [int(7), marker[..end].to_vec()].concat();
                assert!(decode_with_context(&truncated, &[], &context(true)).is_err());
            }
        }
    }
}

#[test]
fn native_memory_n_control_branches_require_real_operands_and_exact_targets() {
    for class in [0x2e, 0x2f, 0x4e, 0x4f, 0x6e, 0x6f] {
        let mut tokens = [
            from_hex("1e010019020a00"),
            vec![class, 0xff, 0xff],
            int(7),
            from_hex("1908030042020100"),
        ]
        .concat();
        let result = decode_with_context(&tokens, &[], &context(true)).unwrap();
        assert_eq!(result.expression, "IF(1,7)");
        assert!(result.ordinary_repeat_text);
        assert_eq!(decode_native_table_tokens(&tokens, &[]).unwrap(), "IF(1,7)");
        tokens[5] -= 1;
        assert!(
            !decode_with_context(&tokens, &[], &context(true))
                .unwrap()
                .ordinary_repeat_text
        );
        assert!(decode_native_table_tokens(&tokens, &[]).is_err());
        // A target inside the otherwise opaque payload must not be accepted.
        tokens[5] = 5;
        assert!(
            !decode_with_context(&tokens, &[], &context(true))
                .unwrap()
                .ordinary_repeat_text
        );
    }
}

#[test]
fn native_memory_n_keeps_dialect_mode_and_conversion_limits() {
    let mut tokens = vec![0x2e, 0xff, 0xff];
    tokens.extend(int(7));
    assert!(decode_with_context(&tokens, &[], &context(false)).is_err());
    for mode in [
        FormulaMode::RuleConstants,
        FormulaMode::Rule(RuleFormulaKind::Validation {
            list_formula1: false,
        }),
    ] {
        assert!(decode_mode(&tokens, &[], &context(true), mode).is_err());
    }
    for count in [4095, 4096] {
        let tokens = [[0x2e, 0xff, 0xff].repeat(count), int(7)].concat();
        let result = decode_with_context(&tokens, &[], &context(true)).unwrap();
        assert_eq!(result.expression, "7");
        assert_eq!(result.ordinary_repeat_text, count == 4095);
        assert_eq!(
            decode_native_table_tokens(&tokens, &[]).is_ok(),
            count == 4095
        );
    }
    let tokens = from_hex("aeffff1e0700");
    assert!(decode_with_context(&tokens, &[], &context(true)).is_err());
}

#[test]
fn native_memory_n_preserves_array_auxiliary_order_and_memory_scope_floors() {
    let marker = from_hex("2effff");
    let array = from_hex("6000000000000000");
    let extra = from_hex("00000000000001000000000000f03f");
    let body = [
        native_reference(0, 0),
        marker.clone(),
        native_reference(1, 1),
        vec![0x11],
    ]
    .concat();
    let memory = native_memory(0x26, &body);
    let cache = [1u32.to_le_bytes().to_vec(), vec![0xff; 16]].concat();
    for (tokens, auxiliary, expected) in [
        (
            [
                marker.clone(),
                array.clone(),
                memory.clone(),
                from_hex("42020400"),
            ]
            .concat(),
            [extra.clone(), cache.clone()].concat(),
            "SUM({1},$A$1:$B$2)",
        ),
        (
            [memory, marker.clone(), array, from_hex("42020400")].concat(),
            [cache, extra].concat(),
            "SUM($A$1:$B$2,{1})",
        ),
    ] {
        let result = decode_with_context(&tokens, &auxiliary, &context(true)).unwrap();
        assert_eq!(result.expression, expected);
        assert!(result.ordinary_repeat_text);
        assert_eq!(
            decode_native_table_tokens(&tokens, &auxiliary).unwrap(),
            expected
        );
    }
    let borrowed = [
        native_reference(0, 0),
        native_memory(0x29, &[marker, native_reference(1, 1), vec![0x11]].concat()),
    ]
    .concat();
    assert!(decode_with_context(&borrowed, &[], &context(true)).is_err());
}

#[test]
fn native_memory_n_other_modes_preserve_grammar_origins_and_auxiliary_consumption() {
    let ctx = context(true); // Established follower C5.
    for class in [0x2e, 0x2f, 0x4e, 0x4f, 0x6e, 0x6f] {
        let marker = vec![class, 0xff, 0xff];
        for mode in [FormulaMode::Name, FormulaMode::Shared, FormulaMode::Array] {
            for plain in [int(7), from_hex("1e03001e040003"), from_hex("170200004122")] {
                let expected = decode_mode(&plain, &[], &ctx, mode).unwrap();
                for tokens in [
                    [marker.clone(), plain.clone()].concat(),
                    [plain, marker.clone()].concat(),
                ] {
                    let result = decode_mode(&tokens, &[], &ctx, mode).unwrap();
                    assert_eq!(result.expression, expected.expression);
                    assert_eq!(result.extra_bytes_used, expected.extra_bytes_used);
                    assert!(!result.ordinary_repeat_text);
                }
            }
            assert!(decode_mode(&marker, &[], &ctx, mode).is_err());
            for end in 1..3 {
                assert!(
                    decode_mode(&[int(7), marker[..end].to_vec()].concat(), &[], &ctx, mode)
                        .is_err()
                );
            }
        }
        let relative = from_hex("2cfffffffffeff");
        let tokens = [marker.clone(), relative].concat();
        assert_eq!(
            decode_shared_with_context(&tokens, &[], &ctx)
                .unwrap()
                .expression,
            "A4"
        );
        assert!(decode_array_with_context(&tokens, &[], &ctx).is_err());
        assert!(decode_mode(&tokens, &[], &ctx, FormulaMode::Name).is_err());
        let tokens = [marker.clone(), native_reference(0, 0)].concat();
        assert!(decode_mode(&tokens, &[], &ctx, FormulaMode::Name).is_err());
        for mode in [FormulaMode::Shared, FormulaMode::Array] {
            assert_eq!(
                decode_mode(&tokens, &[], &ctx, mode).unwrap().expression,
                "$A$1"
            );
        }
        let array = [marker, from_hex("6000000000000000")].concat();
        let extra = from_hex("00000000000001000000000000f03f");
        for mode in [FormulaMode::Name, FormulaMode::Array] {
            let result = decode_mode(&array, &extra, &ctx, mode).unwrap();
            assert_eq!(result.expression, "{1}");
            assert_eq!(result.extra_bytes_used, extra.len());
            assert!(decode_mode(&array, &extra[..extra.len() - 1], &ctx, mode).is_err());
        }
        assert!(decode_shared_with_context(&array, &extra, &ctx).is_err());
    }
}
