use super::*;

fn label(subtype: u8, row: u16, column: u16) -> Vec<u8> {
    [
        vec![0x18, subtype],
        row.to_le_bytes().to_vec(),
        column.to_le_bytes().to_vec(),
    ]
    .concat()
}

fn cache(header: u32, coordinates: &[(u16, u16)]) -> Vec<u8> {
    let mut bytes = header.to_le_bytes().to_vec();
    for (row, column) in coordinates {
        bytes.extend(row.to_le_bytes());
        bytes.extend(column.to_le_bytes());
    }
    bytes
}

#[test]
fn import_errors_preserve_opaque_payload_lengths_and_explicit_provenance() {
    for subtype in [1, 16] {
        let mut tokens = vec![0x18, subtype];
        tokens.extend(vec![0xff; if subtype == 1 { 4 } else { 13 }]);
        let result = decode_with_context(&tokens, &[], &context(true)).unwrap();
        assert_eq!(result.expression, "#NAME?");
        assert!(result.native_import && result.ordinary_repeat_text);
        assert_eq!(result.extra_bytes_used, 0);
        for end in 0..tokens.len() {
            assert!(decode_with_context(&tokens[..end], &[], &context(true)).is_err());
        }
        assert!(decode_with_context(&tokens, &[0], &context(true)).is_err());
        for mode in [
            FormulaMode::Name,
            FormulaMode::Shared,
            FormulaMode::Array,
            FormulaMode::TableTokens,
        ] {
            let result = decode_mode(&tokens, &[], &context(true), mode).unwrap();
            assert_eq!(result.expression, "#NAME?");
            assert!(result.native_import);
            assert!(!result.ordinary_repeat_text);
        }
        assert!(decode_mode(&tokens, &[], &context(true), FormulaMode::RuleConstants).is_err());
    }
    let plain = decode_with_context(&[0x1c, 0x1d], &[], &context(true)).unwrap();
    assert!(!plain.native_import);
}

#[test]
fn import_area_directions_flags_and_saturation_follow_native_coordinates() {
    for subtype in [2, 3, 6, 7, 12, 13, 14, 15] {
        for relative in [false, true] {
            for (row, column) in [(4, 2), (65535, 255)] {
                let tokens = label(subtype, row, column | if relative { 0x8000 } else { 0 });
                let extra = if subtype >= 11 {
                    cache(1 | if relative { 0x8000_0000 } else { 0 }, &[(row, column)])
                } else {
                    vec![]
                };
                let horizontal = matches!(subtype, 2 | 6 | 12 | 14);
                let expected = match (horizontal, relative, row == 65535) {
                    (true, false, false) => "$D$5:$IV$5",
                    (true, true, false) => "$D5:$IV5",
                    (false, false, false) => "$C$6:$C$65536",
                    (false, true, false) => "C$6:C$65536",
                    (true, false, true) | (false, false, true) => "$IV$65536:$IV$65536",
                    (true, true, true) => "$IV65536:$IV65536",
                    (false, true, true) => "IV$65536:IV$65536",
                };
                let result = decode_with_context(&tokens, &extra, &context(true)).unwrap();
                assert_eq!(result.expression, expected, "subtype {subtype}");
                assert!(result.native_import && result.ordinary_repeat_text);
                assert_eq!(result.extra_bytes_used, extra.len());
            }
        }
    }
}

#[test]
fn import_cache_uses_independent_maxima_low_column_byte_and_header_flags() {
    for subtype in [12, 13, 14, 15] {
        let tokens = label(subtype, 60000, 0xffff);
        let extra = cache(0xc000_0003, &[(20, 0xff01), (4, 0x8107), (10, 3)]);
        let result = decode_with_context(&tokens, &extra, &context(true)).unwrap();
        assert_eq!(
            result.expression,
            if matches!(subtype, 12 | 14) {
                "$I21:$IV21"
            } else {
                "H$22:H$65536"
            }
        );
        for end in 0..extra.len() {
            assert!(decode_with_context(&tokens, &extra[..end], &context(true)).is_err());
        }
        assert!(decode_with_context(&tokens, &u32::MAX.to_le_bytes(), &context(true)).is_err());
        let empty = decode_with_context(&tokens, &0u32.to_le_bytes(), &context(true)).unwrap();
        assert_eq!(
            empty.expression,
            if matches!(subtype, 12 | 14) {
                "$B$1:$IV$1"
            } else {
                "$A$2:$A$65536"
            }
        );
    }
}

#[test]
fn import_explicit_rectangles_use_column_priority_and_keep_saved_endpoint_order() {
    for subtype in [10, 11] {
        for (row, column, expected) in
            [(0, 0, "$C5:$F10"), (0, 2, "C$5:F$10"), (4, 2, "$C$5:$F$10")]
        {
            let mut tokens = label(subtype, row, column | 0x8000);
            tokens.extend([0xa5, 4, 0, 9, 0, 2, 0xff, 5, 0x80]);
            let extra = if subtype == 11 {
                cache(0x8000_0001, &[(row, column)])
            } else {
                vec![]
            };
            assert_eq!(
                decode_with_context(&tokens, &extra, &context(true))
                    .unwrap()
                    .expression,
                expected
            );
            for end in 0..tokens.len() {
                assert!(decode_with_context(&tokens[..end], &extra, &context(true)).is_err());
            }
            // Native conversion does not sort the explicit rectangle.
            tokens[7..9].copy_from_slice(&20u16.to_le_bytes());
            tokens[11..13].copy_from_slice(&8u16.to_le_bytes());
            assert_eq!(
                decode_with_context(&tokens, &extra, &context(true))
                    .unwrap()
                    .expression,
                "$I21:$F10"
            );
        }
    }
}

#[test]
fn import_labels_require_safe_whole_expression_and_exact_control_targets() {
    let branch = label(2, 4, 2);
    let mut tokens = [
        vec![0x1e, 1, 0, 0x19, 2, 10, 0],
        branch.clone(),
        vec![0x19, 8, 3, 0, 0x42, 2, 1, 0],
    ]
    .concat();
    assert_eq!(
        decode_with_context(&tokens, &[], &context(true))
            .unwrap()
            .expression,
        "IF(1,$D$5:$IV$5)"
    );
    tokens[5] -= 1;
    assert!(decode_with_context(&tokens, &[], &context(true)).is_err());
    for prefix in [
        vec![0x1c, 0x2b],
        vec![0x17, 1, 0, 0, 0],
        vec![0x23, 1, 0, 0, 0],
    ] {
        let mut ctx = context(true);
        let names = vec!["Rate".into()];
        ctx.defined_names = &names;
        for first in [true, false] {
            let tokens = if first {
                [prefix.clone(), branch.clone(), vec![0x03]].concat()
            } else {
                [branch.clone(), prefix.clone(), vec![0x03]].concat()
            };
            assert!(decode_with_context(&tokens, &[], &ctx).is_err());
        }
    }
    for subtype in [0, 4, 5, 8, 9, 17, 25, 29, 255] {
        let tokens = [vec![0x18, subtype], vec![0; 30]].concat();
        assert!(decode_with_context(&tokens, &[], &context(true)).is_err());
    }
}

#[test]
fn fixed_iferror_does_not_extend_native_import_label_conversion() {
    let error = label(1, 0, 0);
    let fixed_iferror = from_hex("1e01001e020041e001");
    for tokens in [
        [error.as_slice(), &fixed_iferror[3..]].concat(),
        [fixed_iferror.as_slice(), &error, &[3]].concat(),
    ] {
        assert_eq!(
            decode_with_context(&tokens, &[], &context(true))
                .err()
                .as_deref(),
            Some(
                "native import label requires a complete supported conversion prefix and auxiliary layout"
            )
        );
    }
}

#[test]
fn reverse_sheet_spans_are_limited_to_ordinary_cell8_repetition() {
    use crate::legacy::record::Record;
    let mut globals = repeat_links::Globals::new();
    for (id, data) in [
        (0x01ae, &[2, 0, 1, 4][..]),
        (0x0017, &[1, 0, 0, 0, 1, 0, 0, 0][..]),
    ] {
        globals.observe(Record {
            id,
            offset: 0,
            header_size: 4,
            data,
        });
    }
    let links = [repeat_links::Link::new(0, 1, 0, true)];
    let prefixes = [Some("'Second:First'!".into())];
    let ctx = FormulaContext {
        external_sheet_prefixes: &prefixes,
        repeat_links: Some(globals.catalog(&links, 2, true, true, Some(0))),
        ..context(true)
    };
    let reference = from_hex("3a00000000000000c0");
    let decoded = decode_with_context(&reference, &[], &ctx).unwrap();
    assert_eq!(decoded.expression, "'Second:First'!A1");
    assert!(decoded.ordinary_repeat_text);
    let extended = label(1, 0, 0);
    for tokens in [
        [reference.as_slice(), &extended, &[3]].concat(),
        [extended.as_slice(), &reference, &[3]].concat(),
    ] {
        assert_eq!(
            decode_with_context(&tokens, &[], &ctx).err().as_deref(),
            Some(
                "native import label requires a complete supported conversion prefix and auxiliary layout"
            )
        );
    }
    assert_eq!(
        decode_mode(&reference, &[], &ctx, FormulaMode::TableTokens)
            .err()
            .as_deref(),
        Some("native table local sheet reference lacks an eligible initial link target")
    );
}

#[test]
fn import_labels_share_array_and_memory_conversion_budgets_in_saved_order() {
    let label = label(12, 0, 0);
    let label_cache = cache(1, &[(4, 2)]);
    let body = [native_reference(0, 0), native_reference(1, 1), vec![0x11]].concat();
    let memory = native_memory(0x26, &body);
    for count in [1023u32, 1024] {
        let memory_cache = [count.to_le_bytes().to_vec(), vec![0; count as usize * 16]].concat();
        for first in [true, false] {
            let (tokens, extra) = if first {
                (
                    [memory.clone(), label.clone(), vec![0x42, 2, 4, 0]].concat(),
                    [memory_cache.clone(), label_cache.clone()].concat(),
                )
            } else {
                (
                    [label.clone(), memory.clone(), vec![0x42, 2, 4, 0]].concat(),
                    [label_cache.clone(), memory_cache.clone()].concat(),
                )
            };
            assert_eq!(
                decode_with_context(&tokens, &extra, &context(true)).is_ok(),
                count == 1023
            );
        }
    }
    let array = vec![0x60, 0, 0, 0, 0, 0, 0, 0];
    let array_extra = from_hex("00000000000001000000000000f03f");
    for first in [true, false] {
        let (tokens, extra, expected) = if first {
            (
                [array.clone(), label.clone(), vec![0x42, 2, 4, 0]].concat(),
                [array_extra.clone(), label_cache.clone()].concat(),
                "SUM({1},$D$5:$IV$5)",
            )
        } else {
            (
                [label.clone(), array.clone(), vec![0x42, 2, 4, 0]].concat(),
                [label_cache.clone(), array_extra.clone()].concat(),
                "SUM($D$5:$IV$5,{1})",
            )
        };
        assert_eq!(
            decode_with_context(&tokens, &extra, &context(true))
                .unwrap()
                .expression,
            expected
        );
        for end in 0..extra.len() {
            assert!(decode_with_context(&tokens, &extra[..end], &context(true)).is_err());
        }
    }
}

#[test]
fn import_labels_charge_converted_primary_bytes_and_preserve_reference_class() {
    let operand = label(2, 4, 2);
    // 878 areas + 877 binary operators occupy 12291 converted bytes.
    for count in [877, 878] {
        let mut tokens = operand.clone();
        for _ in 1..count {
            tokens.extend(&operand);
            tokens.push(3);
        }
        assert_eq!(
            decode_with_context(&tokens, &[], &context(true)).is_ok(),
            count == 877
        );
    }
    for subtype in [2, 3, 6, 7] {
        let tokens = [label(subtype, 4, 2), native_reference(0, 0), vec![0x11]].concat();
        let tokens = native_memory(0x29, &tokens);
        // Memory expressions require the saved reference class.
        assert_eq!(
            decode_with_context(&tokens, &[], &context(true)).is_ok(),
            matches!(subtype, 2 | 3)
        );
    }
}

#[test]
fn import_contexts_preserve_name_scope_and_shared_absolute_reference_rules() {
    for subtype in [2, 3, 6, 7, 10, 11, 12, 13, 14, 15] {
        for relative in [false, true] {
            let mut tokens = label(subtype, 4, 2 | if relative { 0x8000 } else { 0 });
            if matches!(subtype, 10 | 11) {
                tokens.extend([0, 4, 0, 4, 0, 3, 0, 255, 0]);
            }
            let extra = if subtype >= 11 {
                cache(1 | if relative { 0x8000_0000 } else { 0 }, &[(4, 2)])
            } else {
                vec![]
            };
            let ordinary = decode_with_context(&tokens, &extra, &context(true)).unwrap();
            for mode in [
                FormulaMode::Name,
                FormulaMode::Shared,
                FormulaMode::Array,
                FormulaMode::TableTokens,
            ] {
                let result = decode_mode(&tokens, &extra, &context(true), mode);
                let allowed =
                    mode != FormulaMode::Name && !(mode == FormulaMode::Shared && relative);
                assert_eq!(
                    result.is_ok(),
                    allowed,
                    "subtype {subtype}, relative {relative}"
                );
                if let Ok(result) = result {
                    assert_eq!(result.expression, ordinary.expression);
                    assert!(result.native_import);
                    assert!(!result.ordinary_repeat_text);
                    assert_eq!(result.extra_bytes_used, extra.len());
                }
            }
        }
    }
}

#[test]
fn import_names_leave_description_tails_and_keep_unproved_catalog_effects_excluded() {
    let error = label(1, 0, 0);
    let extra = [1, 0, 0, b'x'];
    let decoded = decode_defined_name_with_context(&error, &extra, &context(true)).unwrap();
    assert_eq!(decoded.expression, "#NAME?");
    assert_eq!(decoded.extra_bytes_used, 0);
    assert!(decoded.native_import);
    assert!(!repeat_names::text_conversion_allowed(&error, &extra));
    assert!(repeat_names::extended_text_conversion_allowed(
        &error, &extra
    ));
    let mut name = vec![0; 15];
    name[3] = 1;
    name[4..6].copy_from_slice(&(error.len() as u16).to_le_bytes());
    name.extend([b'X', 0]);
    name.extend(&error);
    assert!(!repeat_names::definition_allowed(&name));
}

#[test]
fn import_table_cache_staging_includes_following_record_bytes() {
    let tokens = label(12, 0, 0);
    let extra = cache(1, &[(4, 2)]);
    for remaining in [0, 7, 8, 65535, 65536, 65543, 65544] {
        let result = decode_native_table_tokens_with_context(&tokens, &extra, None, remaining);
        assert_eq!(result.is_ok(), extra.len() <= remaining & 65535);
        if let Ok(result) = result {
            assert_eq!(result.expression, "$D$5:$IV$5");
            assert!(result.native_import);
        }
    }
    let mut trailing = extra;
    trailing.push(0);
    assert!(decode_native_table_tokens(&tokens, &trailing).is_err());
}

#[test]
fn import_contexts_validate_full_prefix_without_changing_plain_text_acceptance() {
    let error = label(1, 0, 0);
    let string = from_hex("1701000000");
    for mode in [
        FormulaMode::Name,
        FormulaMode::Shared,
        FormulaMode::Array,
        FormulaMode::TableTokens,
    ] {
        assert!(decode_mode(&string, &[], &context(true), mode).is_ok());
        let combined = [string.clone(), error.clone(), vec![3]].concat();
        assert!(decode_mode(&combined, &[], &context(true), mode).is_err());
        let mut controlled = [
            from_hex("1e010019020a00"),
            error.clone(),
            from_hex("1908030042020100"),
        ]
        .concat();
        assert_eq!(
            decode_mode(&controlled, &[], &context(true), mode)
                .unwrap()
                .expression,
            "IF(1,#NAME?)"
        );
        controlled[5] -= 1;
        assert!(decode_mode(&controlled, &[], &context(true), mode).is_err());
    }
}
