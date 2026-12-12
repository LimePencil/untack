//! Initial physical NAME identity, without executing native table attachment.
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

#[test]
fn table_names_use_all_physical_slots_and_preserve_scope_raw_bytes_and_roles() {
    for class in [0x23, 0x43, 0x63] {
        for (index, expected) in [(2u32, "[0]!Rate"), (3, "'S'!Rate"), (4, "한글이름")] {
            let tokens = [
                vec![class],
                index.to_le_bytes().to_vec(),
                vec![0x1e, 2, 0, 0x03],
            ]
            .concat();
            let column = table(&tokens);
            // Physical slot 1 is unrenderable but still counts. NAME records
            // after the column are included in the initial globals snapshot.
            let globals = [
                name("", 0x038b, 0, &[]),
                column.clone(),
                name("Rate", 1, 0, &[]),
                name("Rate", 0, 1, &[0x1e, 7, 0]),
                name("한글이름", 0, 0, &[0x23, 99, 0, 0, 0]),
            ];
            let bytes = workbook(0x1001, &globals, &[]);
            let book = parse(bytes.clone());
            let expected = format!("{expected}+2");
            assert_eq!(expression(&book, 0), Some(expected.as_str()));
            assert_eq!(
                book.source.sha256.to_string(),
                hex::encode(Sha256::digest(bytes))
            );
            assert_eq!(
                book.native_table_records[0].source.raw_hex,
                hex::encode(&column)
            );
            assert_eq!(book.defined_names.len(), 4);
            let evidence = book.native_table_records[0]
                .formula_evidence
                .as_ref()
                .unwrap();
            for (i, section) in evidence.sections.iter().enumerate() {
                assert_eq!(section.tokens_hex, hex::encode(&tokens));
                assert_eq!(section.token_expression.as_ref().unwrap().value, expected);
                assert_eq!(section.role.is_some(), i == 1);
            }
            assert!(book.sheets[0].cells.is_empty());
            assert!(book.sheets[0].native_table_associations.is_empty());
            let page = inspect(&book, &InspectRequest::default(), &Limits::default()).unwrap();
            let item = page
                .items
                .iter()
                .find(|item| item.kind == "native_table_record")
                .unwrap();
            assert!(item.source.sheet_id.is_none() && item.source.range.is_none());
            assert_eq!(
                item.data["formula_evidence"]["sections"][0]["token_expression"]["value"],
                expected
            );
        }
    }
}

#[test]
fn table_name_target_gates_do_not_infer_identity_from_spelling() {
    for (label, flags, scope, expected) in [
        ("Rate", 0, 0, Some("Rate")),
        ("Rate", 1, 0, Some("Rate")),
        ("Rate", 8, 0, None),
        ("Rate", 12, 0, Some("Rate")),
        ("Rate", 0, 2, None),
        ("\u{1}", 0, 0, None),
        ("\u{6}", 32, 0, Some("_xlnm.Print_Area")),
        ("\u{7}", 32, 0, Some("_xlnm.Print_Titles")),
        ("\u{d}", 32, 0, Some("_xlnm._FilterDatabase")),
        ("\u{8}", 32, 0, None),
        ("_xlnm.Print_Area", 0, 0, Some("_xlnm.Print_Area")),
    ] {
        let book = parse(workbook(
            0x1001,
            &[name(label, flags, scope, &[]), table(&[0x43, 1, 0, 0, 0])],
            &[],
        ));
        assert_eq!(expression(&book, 0), expected, "{label:?} {flags} {scope}");
    }
    for index in [0u32, 2, 65535, 65536, 65537, u32::MAX] {
        let tokens = [vec![0x23], index.to_le_bytes().to_vec()].concat();
        let book = parse(workbook(
            0x1001,
            &[name("Rate", 0, 0, &[]), table(&tokens)],
            &[],
        ));
        assert!(expression(&book, 0).is_none());
    }
}

#[test]
fn table_names_require_every_definition_and_import_wrapper_to_pass() {
    let target = table(&[0x43, 1, 0, 0, 0]);
    let constant = table(&[0x1e, 42, 0]);
    for after in [false, true] {
        for unsafe_record in [
            name("Other", 0, 0, &[0x1e, 1, 0, 0x19, 0x02, 0, 0]),
            table(&[0x1e, 1, 0, 0x19, 0x02, 0, 0]),
            table(&[0x43, 1, 0, 0, 0, 0x42, 1, 255, 0]),
        ] {
            let mut globals = vec![name("Rate", 0, 0, &[]), target.clone(), constant.clone()];
            let at = if after { globals.len() } else { 1 };
            globals.insert(at, unsafe_record);
            let book = parse(workbook(0x1001, &globals, &[]));
            let target_index = book
                .native_table_records
                .iter()
                .position(|r| r.source.raw_hex == hex::encode(&target))
                .unwrap();
            let constant_index = book
                .native_table_records
                .iter()
                .position(|r| r.source.raw_hex == hex::encode(&constant))
                .unwrap();
            assert!(expression(&book, target_index).is_none());
            assert_eq!(expression(&book, constant_index), Some("42"));
        }
    }
}

#[test]
fn table_names_are_arguments_but_never_reference_endpoints_or_named_callees() {
    for (suffix, expected) in [
        (vec![0x42, 1, 4, 0], Some("SUM(Rate)")),
        (vec![0x15, 0x42, 1, 4, 0], Some("SUM((Rate))")),
        (vec![0x42, 1, 255, 0], None),
        (vec![0x24, 0, 0, 0, 0, 0, 0xc0, 0x11], None),
        (vec![0x24, 0, 0, 0, 0, 0, 0, 0x0f], None),
    ] {
        let tokens = [vec![0x43, 1, 0, 0, 0], suffix].concat();
        let book = parse(workbook(
            0x1001,
            &[name("Rate", 0, 0, &[]), table(&tokens)],
            &[],
        ));
        assert_eq!(expression(&book, 0), expected);
    }
}

#[test]
fn reconstructed_table_names_consume_the_text_budget() {
    let label = "LongName".repeat(31);
    let mut tokens = vec![0x23, 1, 0, 0, 0];
    for _ in 1..500 {
        tokens.extend([0x23, 1, 0, 0, 0, 0x03]);
    }
    let limits = Limits {
        max_decoded_text_bytes: 60_000,
        ..Default::default()
    };
    // The same raw payload fits when the target's flags withhold its label.
    let control = workbook(0x1001, &[name(&label, 8, 0, &[]), table(&tokens)], &[]);
    assert!(extract_bytes(control, &limits).is_ok());
    let enabled = workbook(0x1001, &[name(&label, 0, 0, &[]), table(&tokens)], &[]);
    let error = extract_bytes(enabled.clone(), &limits).unwrap_err();
    assert!(error.to_string().contains("decoded model text bytes"));
    let book = parse(enabled);
    assert_eq!(expression(&book, 0).unwrap().len(), label.len() * 500 + 499);
}

#[test]
fn table_noncontrol_attributes_keep_initial_names_and_local_targets() {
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
            for mask in [1, 0x10, 0x20, 0x21, 0x40, 0x41] {
                let tokens = [operand.clone(), vec![0x19, mask, 6, 0xff]].concat();
                let source = table(&tokens);
                let globals = [
                    record(0x1ae, &[1, 0, 1, 4]),
                    record(0x17, &[1, 0, 0, 0, 0, 0, 0, 0]),
                    name("Rate", 0, 0, &[]),
                    source.clone(),
                ];
                let bytes = workbook(0x1001, &globals, &[]);
                let book = parse(bytes.clone());
                let expected = if mask == 0x10 {
                    format!("SUM({expected})")
                } else {
                    expected.to_owned()
                };
                assert_eq!(expression(&book, 0), Some(expected.as_str()));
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
fn table_import_effects_remain_distinct_from_text_and_name_definition_admission() {
    let target = table(&[0x23, 1, 0, 0, 0]);
    // An invalid spacing operand withholds its own text, but the exact mask
    // still copies unchanged and cannot invalidate another initial Name slot.
    for after in [false, true] {
        let other = table(&[0x1e, 7, 0, 0x19, 0x40, 7, 0]);
        let mut globals = vec![name("Rate", 0, 0, &[]), target.clone()];
        globals.insert(if after { 2 } else { 1 }, other);
        let book = parse(workbook(0x1001, &globals, &[]));
        assert_eq!(expression(&book, usize::from(!after)), Some("Rate"));
        assert!(expression(&book, usize::from(after)).is_none());
    }
    for mask in [0, 2, 3, 4, 8, 0x11, 0x80, 0xff] {
        let book = parse(workbook(
            0x1001,
            &[
                name("Rate", 0, 0, &[]),
                target.clone(),
                table(&[0x1e, 7, 0, 0x19, mask, 0, 0]),
            ],
            &[],
        ));
        assert!(expression(&book, 0).is_none());
    }
    for mask in [1, 0x10, 0x20, 0x21, 0x40, 0x41] {
        let book = parse(workbook(
            0x1001,
            &[
                name("Rate", 0, 0, &[0x1e, 7, 0, 0x19, mask, 0, 0]),
                target.clone(),
            ],
            &[],
        ));
        assert_eq!(expression(&book, 0), Some("Rate"));
    }
}

#[test]
fn table_name_identity_accepts_complete_array_definitions_and_imports() {
    for class in [0x20, 0x40, 0x60] {
        let tokens = [class, 0, 0, 0, 0, 0, 0, 0];
        let extra = [vec![0; 6], vec![1], 7f64.to_le_bytes().to_vec()].concat();
        for complete in [false, true] {
            let tail = &extra[..extra.len() - usize::from(!complete)];
            for builtin in [false, true] {
                let definition = name(
                    if builtin { "\u{6}" } else { "Other" },
                    if builtin { 32 } else { 0 },
                    1,
                    &tokens,
                );
                let definition = record(0x18, &[&definition[4..], tail].concat());
                let target = table(&[0x23, 1, 0, 0, 0]);
                let book = parse(workbook(
                    0x1001,
                    &[name("Rate", 0, 0, &[]), definition, target.clone()],
                    &[],
                ));
                assert_eq!(expression(&book, 0), complete.then_some("Rate"));
                assert_eq!(
                    book.native_table_records[0].source.raw_hex,
                    hex::encode(target)
                );
            }
            let mut payload = column();
            payload.truncate(payload.len() - 5);
            payload.push(3);
            for _ in 0..2 {
                payload.extend([0xa5, 8, 0]);
                payload.extend(tokens);
                payload.extend(tail);
            }
            let import = record(0xb00b, &payload);
            let book = parse(workbook(
                0x1001,
                &[name("Rate", 0, 0, &[]), import, table(&[0x23, 1, 0, 0, 0])],
                &[],
            ));
            assert_eq!(expression(&book, 1), complete.then_some("Rate"));
            assert!(book.sheets[0].native_table_associations.is_empty());
        }
    }
}

#[test]
fn table_names_and_memory_text_preserve_saved_operands_instead_of_cached_ranges() {
    let body = [0x24, 0, 0, 0, 0, 0, 0, 0x24, 1, 0, 0, 0, 0, 0, 0x11];
    for class in [
        0x26, 0x27, 0x28, 0x29, 0x46, 0x47, 0x48, 0x49, 0x66, 0x67, 0x68, 0x69,
    ] {
        let mut tokens = vec![class];
        if class & 0x1f != 9 {
            tokens.extend([0xff; 4]);
        }
        tokens.extend((body.len() as u16).to_le_bytes());
        tokens.extend(body);
        let extra = if class & 0x1f == 6 {
            [1u32.to_le_bytes().to_vec(), vec![0xff; 16]].concat()
        } else {
            vec![]
        };
        for valid in [false, true] {
            let mut tokens = tokens.clone();
            if !valid {
                *tokens.last_mut().unwrap() = 0x03;
            }
            let mut payload = column();
            payload.truncate(payload.len() - 5);
            payload.push(3);
            for _ in 0..2 {
                payload.push(0xa5);
                payload.extend((tokens.len() as u16).to_le_bytes());
                payload.extend(&tokens);
                payload.extend(&extra);
            }
            let import = record(0xb00b, &payload);
            let book = parse(workbook(
                0x1001,
                &[
                    name("Rate", 0, 0, &[]),
                    import.clone(),
                    table(&[0x23, 1, 0, 0, 0]),
                ],
                &[],
            ));
            assert_eq!(expression(&book, 0), valid.then_some("$A$1:$A$2"));
            assert_eq!(expression(&book, 1), valid.then_some("Rate"));
            assert_eq!(
                book.native_table_records[0].source.raw_hex,
                hex::encode(&import)
            );
            assert!(book.sheets[0].cells.is_empty());
            assert!(book.sheets[0].native_table_associations.is_empty());
            let definition = name("Other", 0, 0, &tokens);
            let definition = record(0x18, &[&definition[4..], &extra].concat());
            let book = parse(workbook(
                0x1001,
                &[
                    name("Rate", 0, 0, &[]),
                    definition,
                    table(&[0x23, 1, 0, 0, 0]),
                ],
                &[],
            ));
            assert_eq!(expression(&book, 0), valid.then_some("Rate"));
        }
    }
}

#[test]
fn table_memory_window_includes_the_following_wrapper_in_extended_records() {
    let body = [0x24, 0, 0, 0, 0, 0, 0, 0x24, 1, 0, 0, 0, 0, 0, 0x11];
    let tokens = [vec![0x26, 0, 0, 0, 0, 15, 0], body.to_vec()].concat();
    let extra = [1u32.to_le_bytes().to_vec(), vec![0xff; 16]].concat();
    for following_tokens in [65532usize, 65533] {
        let mut payload = column();
        payload.truncate(payload.len() - 5);
        payload.push(3);
        payload.push(0);
        payload.extend((tokens.len() as u16).to_le_bytes());
        payload.extend(&tokens);
        payload.extend(&extra);
        payload.push(0);
        payload.extend((following_tokens as u16).to_le_bytes());
        payload.extend([0x17, 0, 0, 4]);
        payload.extend(((following_tokens - 8) as u32).to_le_bytes());
        payload.extend(vec![0; following_tokens - 8]);
        let raw = record(0xb00b, &payload);
        let book = parse(workbook(0x1001, std::slice::from_ref(&raw), &[]));
        assert_eq!(
            expression(&book, 0),
            (following_tokens == 65533).then_some("$A$1:$A$2")
        );
        assert_eq!(
            book.native_table_records[0].source.raw_hex,
            hex::encode(raw)
        );
        let sections = &book.native_table_records[0]
            .formula_evidence
            .as_ref()
            .unwrap()
            .sections;
        assert_eq!(sections[1].token_expression.as_ref().unwrap().value, "\"\"");
        if following_tokens == 65532 {
            assert!(
                sections[0]
                    .token_expression_issue
                    .as_ref()
                    .unwrap()
                    .contains("staged record window")
            );
        }
    }
}
