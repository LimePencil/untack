use super::*;

mod errors_and_offsets;
mod namex;

fn native_row(row: u32, flags: u32) -> Vec<u8> {
    let mut payload = row.to_le_bytes().to_vec();
    payload.extend([0, 0, 3, 0]);
    payload.extend(400u16.to_le_bytes());
    payload.extend([0; 4]);
    payload.extend(flags.to_le_bytes());
    record(0x208, &payload)
}

fn row_repeat(first: u32, last: u32) -> Vec<u8> {
    record(0xb002, &[first.to_le_bytes(), last.to_le_bytes()].concat())
}

fn native_number(row: u32, value: f64) -> Vec<u8> {
    let mut payload = row.to_le_bytes().to_vec();
    payload.extend([0; 4]);
    payload.extend(value.to_le_bytes());
    record(0x203, &payload)
}

#[test]
fn cell8_repeated_rows_keep_stored_cells_and_original_source_coordinates() {
    let mut label = vec![0; 8];
    label[4] = 2;
    label.extend(string("stored text", false));
    let mut blank = vec![0; 8];
    blank[4] = 4;
    let workbook = parse(&cell8_stream(
        vec![],
        vec![
            native_row(0, 0x100a0),
            native_number(0, 12.5),
            record(0x204, &label),
            record(0x201, &blank),
            row_repeat(0, 2),
        ],
    ));
    let sheet = &workbook.sheets[0];
    assert_eq!(sheet.cells.len(), 9);
    assert_eq!(sheet.rows.len(), 3);
    for row in 1..=3 {
        assert!(sheet.is_row_hidden(row));
        assert_eq!(sheet.rows[(row - 1) as usize].style_index, Some(1));
        assert!(sheet.cell(CellAddress::new(row, 2).unwrap()).is_none());
        for column in [1, 3, 5] {
            let cell = sheet.cell(CellAddress::new(row, column).unwrap()).unwrap();
            let source = sheet.cell(CellAddress::new(1, column).unwrap()).unwrap();
            assert_eq!(cell.stored, source.stored);
            assert_eq!(cell.style, source.style);
            assert_eq!(cell.binary_source, source.binary_source);
            if row > 1 {
                let evidence = &cell.derived[0];
                assert_eq!(evidence.value["source_row"], 1);
                assert_eq!(evidence.value["last_row"], 3);
                assert_eq!(evidence.value["raw_hex"], hex::encode(row_repeat(0, 2)));
                assert_eq!(
                    evidence.provenance.sources[0].range,
                    CellRange::single(source.address)
                );
            }
        }
    }
    assert_eq!(sheet.observed_bounds.unwrap().to_string(), "A1:E3");
    assert!(
        !workbook
            .coverage
            .iter()
            .any(|c| c.detail.as_deref().is_some_and(|s| s.contains("0xb002")))
    );
}

#[test]
fn cell8_row_repetitions_chain_and_leave_other_dialects_unknown() {
    let workbook = parse(&cell8_stream(
        vec![],
        vec![native_number(0, 4.0), row_repeat(0, 1), row_repeat(1, 2)],
    ));
    let cells = &workbook.sheets[0].cells;
    assert_eq!(cells.len(), 3);
    assert_eq!(cells[2].binary_source, cells[0].binary_source);
    assert_eq!(cells[2].derived.len(), 2);
    assert_eq!(
        cells[2].derived[0].provenance.sources[0].range.to_string(),
        "A1"
    );
    assert_eq!(
        cells[2].derived[1].provenance.sources[0].range.to_string(),
        "A2"
    );
    let biff = parse(&biff8_stream(
        vec![],
        vec![numeric(0, 0, 4.0), row_repeat(0, 2)],
        0,
    ));
    assert_eq!(biff.sheets[0].cells.len(), 1);
    assert!(
        biff.coverage
            .iter()
            .any(|c| c.detail.as_deref() == Some("0xb002: 1"))
    );
}

#[test]
fn cell8_row_repetition_rejects_bad_ranges_lengths_and_overlaps() {
    for repetition in [
        record(0xb002, &[0; 7]),
        record(0xb002, &[0; 9]),
        row_repeat(2, 1),
        row_repeat(0, 1048576),
    ] {
        assert!(parse_error(&cell8_stream(vec![], vec![repetition])).contains("row repetition"));
    }
    for destination in [native_number(1, 2.0), native_row(1, 0)] {
        assert!(
            parse_error(&cell8_stream(
                vec![],
                vec![native_number(0, 1.0), destination, row_repeat(0, 2)]
            ))
            .contains("overlaps")
        );
    }
    let workbook = parse(&cell8_stream(
        vec![],
        vec![native_number(0, 1.0), row_repeat(0, 0)],
    ));
    assert_eq!(workbook.sheets[0].cells.len(), 1);
}

#[test]
fn cell8_repeated_ordinary_formula_keeps_cache_and_marks_a1_text_projection() {
    let mut formula = vec![0; 24];
    formula[8..16].copy_from_slice(&7f64.to_le_bytes());
    formula[22..24].copy_from_slice(&3u16.to_le_bytes());
    formula.extend([0x1e, 1, 0]);
    let workbook = parse(&cell8_stream(
        vec![],
        vec![record(6, &formula), row_repeat(0, 1)],
    ));
    let cells = &workbook.sheets[0].cells;
    let original = cells[0].formula.as_ref().unwrap();
    let repeated = cells[1].formula.as_ref().unwrap();
    assert_eq!(original.derived_expression_text(), Some("1"));
    assert_eq!(repeated.derived_expression_text(), Some("1"));
    assert_eq!(
        repeated
            .derived_expression
            .as_ref()
            .unwrap()
            .provenance
            .method,
        row_repeats::TEXT_METHOD
    );
    assert_eq!(repeated.cache, original.cache);
    assert_eq!(
        repeated.attributes["binary_tokens_hex"],
        original.attributes["binary_tokens_hex"]
    );
    assert!(!repeated.attributes.contains_key("expression_decode_error"));
}

fn native_formula(tokens: &[u8], flags: u16, extra: &[u8]) -> Vec<u8> {
    let mut payload = vec![0; 24];
    payload[..4].copy_from_slice(&1u32.to_le_bytes());
    payload[4..6].copy_from_slice(&1u16.to_le_bytes());
    payload[8..16].copy_from_slice(&7f64.to_le_bytes());
    payload[16..18].copy_from_slice(&flags.to_le_bytes());
    payload[22..24].copy_from_slice(&(tokens.len() as u16).to_le_bytes());
    payload.extend(tokens);
    payload.extend(extra);
    record(6, &payload)
}

fn native_reference(row: u32, column_and_flags: u16) -> Vec<u8> {
    let mut tokens = vec![0x44];
    tokens.extend(row.to_le_bytes());
    tokens.extend(column_and_flags.to_le_bytes());
    tokens
}

// Physical Cell8 NAME globals, including slots which are not usable targets.
fn native_defined_name(name: &str, flags: u16, scope: u16, definition: &[u8]) -> Vec<u8> {
    let mut payload = vec![0; 14];
    payload[..2].copy_from_slice(&flags.to_le_bytes());
    payload[3] = name.encode_utf16().count() as u8;
    payload[4..6].copy_from_slice(&(definition.len() as u16).to_le_bytes());
    payload[8..10].copy_from_slice(&scope.to_le_bytes());
    payload.extend_from_slice(&string(name, true)[1..]);
    payload.extend_from_slice(definition);
    record(0x18, &payload)
}

fn native_name_operand(class: u8, index: u32) -> Vec<u8> {
    [vec![class], index.to_le_bytes().to_vec()].concat()
}

// Keep physical link slots, including duplicates and unused entries, in wire order.
fn native_local_links(entries: &[(u16, u16, u16)]) -> Vec<Vec<u8>> {
    let mut globals = vec![record(0x1ae, &[1, 0, 1, 4])];
    // Cell8 reserves length bit 15 for a six-byte extended header. Keep these
    // ordinary four-byte records below that boundary while preserving every XTI.
    for chunk in entries.chunks(4_000) {
        let mut payload = (chunk.len() as u16).to_le_bytes().to_vec();
        for &(book, first, last) in chunk {
            for word in [book, first, last] {
                payload.extend(word.to_le_bytes());
            }
        }
        assert!(payload.len() < 0x8000);
        globals.push(record(0x17, &payload));
    }
    globals
}

fn native_local_reference(class: u8, index: u16, row: u32, column: u16) -> Vec<u8> {
    [
        vec![class],
        index.to_le_bytes().to_vec(),
        row.to_le_bytes().to_vec(),
        column.to_le_bytes().to_vec(),
    ]
    .concat()
}

fn native_local_area(class: u8, index: u16) -> Vec<u8> {
    [
        vec![class],
        index.to_le_bytes().to_vec(),
        0u32.to_le_bytes().to_vec(),
        1_048_575u32.to_le_bytes().to_vec(),
        0x4000u16.to_le_bytes().to_vec(),
        0xbfffu16.to_le_bytes().to_vec(),
    ]
    .concat()
}

fn native_local_sheet_stream(
    globals: Vec<Vec<u8>>,
    sheets: &[(&str, u8)],
    first_sheet_records: Vec<Vec<u8>>,
) -> Vec<u8> {
    let mut bof = vec![0; 16];
    bof[..2].copy_from_slice(&0x1001u16.to_le_bytes());
    bof[2..4].copy_from_slice(&5u16.to_le_bytes());
    let mut out = record(0x809, &bof);
    out.extend(globals.into_iter().flatten());
    let mut offsets = Vec::new();
    for &(name, kind) in sheets {
        offsets.push(out.len() + 4);
        let mut bound = vec![0; 6];
        bound[5] = kind;
        bound.extend(string(name, true));
        out.extend(record(0x85, &bound));
    }
    out.extend(record(0xa, &[]));
    for (index, offset) in offsets.into_iter().enumerate() {
        let sheet_type: u16 = match sheets[index].1 {
            0 => 0x10,
            1 => 0x40,
            2 => 0x20,
            6 => 0x06,
            _ => panic!("unsupported authored sheet kind"),
        };
        bof[2..4].copy_from_slice(&sheet_type.to_le_bytes());
        let start = out.len() as u32;
        out[offset..offset + 4].copy_from_slice(&start.to_le_bytes());
        out.extend(record(0x809, &bof));
        if index == 0 {
            out.extend(first_sheet_records.iter().flatten().copied());
        }
        out.extend(record(0xa, &[]));
    }
    out
}

#[test]
fn cell8_repeated_local_3d_classes_keep_dollars_coordinates_and_physical_chains() {
    // Slot zero is deliberately unusable; duplicate slot one is still physical.
    let globals = native_local_links(&[(0, 0xffff, 0xffff), (0, 0, 0), (0, 0, 0)]);
    for class in [0x3a, 0x5a, 0x7a] {
        for (flags, expected) in [
            (0, "'검증'!$A$1"),
            (0x4000, "'검증'!A$1"),
            (0x8000, "'검증'!$A1"),
            (0xc000, "'검증'!A1"),
        ] {
            check_repeated_range_chain_with_globals(
                globals.clone(),
                &native_local_reference(class, 2, 0, flags),
                expected,
                true,
            );
        }
    }
    for class in [0x3b, 0x5b, 0x7b] {
        check_repeated_range_chain_with_globals(
            globals.clone(),
            &native_local_area(class, 1),
            "'검증'!A$1:$XFD1048576",
            true,
        );
    }
}

#[test]
fn cell8_repeated_local_3d_spans_keep_unicode_quotes_and_supported_sheet_order() {
    for class in [0x3a, 0x5a, 0x7a, 0x3b, 0x5b, 0x7b] {
        let (tokens, suffix) = if class & 0x1f == 0x1a {
            (native_local_reference(class, 0, 0, 0xc000), "A1")
        } else {
            (native_local_area(class, 0), "A$1:$XFD1048576")
        };
        let expected = format!("'O''Brien:끝 표'!{suffix}");
        let globals = native_local_links(&[(0, 0, 1)]);
        let physical = native_formula(&tokens, 0, &[]);
        let stream = native_local_sheet_stream(
            globals.clone(),
            &[("O'Brien", 0), ("끝 표", 1)],
            vec![physical.clone(), row_repeat(1, 2), row_repeat(2, 4)],
        );
        let workbook = parse(&stream);
        let source_only = parse(&native_local_sheet_stream(
            globals,
            &[("O'Brien", 0), ("끝 표", 1)],
            vec![physical],
        ));
        let cells = &workbook.sheets[0].cells;
        assert_eq!(cells.len(), 4);
        assert_eq!(cells[0], source_only.sheets[0].cells[0]);
        for cell in cells {
            assert_eq!(
                cell.formula.as_ref().unwrap().derived_expression_text(),
                Some(expected.as_str())
            );
            assert_eq!(cell.binary_source, cells[0].binary_source);
            assert_eq!(
                cell.formula.as_ref().unwrap().cache,
                cells[0].formula.as_ref().unwrap().cache
            );
        }
    }
}

#[test]
fn cell8_repeated_local_3d_context_gates_do_not_change_name_or_plain_2d_text() {
    let tokens = native_local_reference(0x5a, 0, 0, 0xc000);
    let links = native_local_links(&[(0, 0, 0)]);
    let name = native_defined_name("Rate", 0, 0, &[]);
    let mut contexts = Vec::new();
    let mut name_before_links = vec![name.clone()];
    name_before_links.extend(links.clone());
    contexts.push(name_before_links);
    let mut late_unused_link = links.clone();
    late_unused_link.extend([name.clone(), record(0x1ae, &[1, 0, 1, 4])]);
    contexts.push(late_unused_link);
    for excluded in [0x59, 0x5a, 0xb005, 0xb00b, 0xb00d] {
        // Table records are decoded even when they withhold repeated text.
        // Supply the fixed words, six empty archive strings, and column flags.
        let payload = match excluded {
            0xb005 => vec![0; 16 * 4 + 6 * 4],
            0xb00b => vec![0; 6 * 4 + 6 * 4 + 1],
            _ => vec![],
        };
        let mut globals = links.clone();
        globals.extend([name.clone(), record(excluded, &payload)]);
        contexts.push(globals);
    }
    // An unused non-self supporting book still makes the context inadmissible.
    let mut other_book = links.clone();
    other_book.extend([record(0x1ae, &[0, 0, 1, 0x3a]), name]);
    contexts.push(other_book);
    for globals in contexts {
        check_repeated_range_chain_with_globals(globals.clone(), &tokens, "'검증'!A1", false);
        check_repeated_range_chain_with_globals(
            globals.clone(),
            &native_name_operand(0x43, 1),
            "Rate",
            true,
        );
        check_repeated_range_chain_with_globals(globals, &native_reference(0, 0xc000), "A1", true);
    }
    // All physical definitions are checked, even when this expression uses no Name.
    for before in [false, true] {
        let mut globals = links.clone();
        let unsafe_name = native_defined_name("Other", 0, 0, &[0x18]);
        if before {
            globals.insert(0, unsafe_name);
        } else {
            globals.push(unsafe_name);
        }
        check_repeated_range_chain_with_globals(globals, &tokens, "'검증'!A1", false);
    }
    let mut globals = links;
    globals.push(native_defined_name("Rate", 0, 0, &[]));
    let mut mixed = tokens;
    mixed.extend(native_name_operand(0x63, 1));
    mixed.push(0x03);
    check_repeated_range_chain_with_globals(globals, &mixed, "'검증'!A1+Rate", true);
}

#[test]
fn cell8_repeated_local_3d_capacity_counts_builtin_definitions_in_every_scope() {
    for (count, definition, expected_eligible) in [
        (16_383, native_reference(0, 0), true),
        (16_384, native_reference(0, 0), false),
        (16_384, vec![0x1e, 1, 0], false), // Conservative count, even without references.
        (16_385, vec![], true),
        (32_768, vec![], true),
        (32_769, vec![], false),
    ] {
        let mut globals = native_local_links(&vec![(0, 0, 0); count]);
        // Scope exceeds the final saved sheet count. It must still count toward C.
        globals.push(native_defined_name("\u{6}", 0x20, u16::MAX, &definition));
        let tokens = native_local_reference(0x5a, (count - 1) as u16, 0, 0xc000);
        let workbook = parse(&cell8_stream(
            globals,
            vec![native_formula(&tokens, 0, &[]), row_repeat(1, 2)],
        ));
        let cells = &workbook.sheets[0].cells;
        assert_eq!(
            cells[0].formula.as_ref().unwrap().derived_expression_text(),
            Some("'검증'!A1")
        );
        assert_eq!(
            cells[1].formula.as_ref().unwrap().derived_expression_text(),
            expected_eligible.then_some("'검증'!A1")
        );
        assert_eq!(cells[1].binary_source, cells[0].binary_source);
        assert_eq!(
            cells[1].formula.as_ref().unwrap().cache,
            cells[0].formula.as_ref().unwrap().cache
        );
    }
}

#[test]
fn cell8_repeated_local_3d_keeps_forward_books_and_withholds_unsupported_sheets() {
    let tokens = native_local_reference(0x5a, 0, 0, 0xc000);
    for (forward_book, sheets, eligible) in [
        // The unfiltered tuple resolves against the final prefix.
        // Keep the ordinary reader's existing forward-book span text as well.
        (true, vec![("First", 0), ("Last", 0)], true),
        (false, vec![("First", 0), ("Last", 0), ("Unused", 2)], false),
    ] {
        let mut globals = native_local_links(&[(0, 0, 1)]);
        if forward_book {
            globals.swap(0, 1);
        }
        let physical = native_formula(&tokens, 0, &[]);
        let source = parse(&native_local_sheet_stream(
            globals.clone(),
            &sheets,
            vec![physical.clone()],
        ));
        let workbook = parse(&native_local_sheet_stream(
            globals,
            &sheets,
            vec![physical, row_repeat(1, 2)],
        ));
        let cells = &workbook.sheets[0].cells;
        assert_eq!(cells[0], source.sheets[0].cells[0]);
        assert_eq!(
            cells[0].formula.as_ref().unwrap().derived_expression_text(),
            Some("'First:Last'!A1")
        );
        assert_eq!(
            cells[1].formula.as_ref().unwrap().derived_expression_text(),
            eligible.then_some("'First:Last'!A1")
        );
        assert_eq!(cells[1].binary_source, cells[0].binary_source);
    }
}

#[test]
fn cell8_repeated_local_3d_keeps_endpoint_group_flag_and_tail_exclusions() {
    let globals = native_local_links(&[(0, 0, 0)]);
    let leaf = native_local_reference(0x5a, 0, 0, 0xc000);
    for (operator, separator) in [(0x11, ":"), (0x10, ","), (0x0f, " ")] {
        let tokens = native_reference_operator(&leaf, &native_reference(1, 0xc001), operator);
        check_repeated_range_chain_with_globals(
            globals.clone(),
            &tokens,
            &format!("'검증'!A1{separator}B2"),
            false,
        );
    }
    for (flags, tail) in [(4, vec![]), (8, vec![]), (0x8000, vec![]), (0, vec![0])] {
        let workbook = parse(&cell8_stream(
            globals.clone(),
            vec![native_formula(&leaf, flags, &tail), row_repeat(1, 2)],
        ));
        let cells = &workbook.sheets[0].cells;
        assert_eq!(
            cells[0].formula.as_ref().unwrap().derived_expression_text(),
            Some("'검증'!A1")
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
            cells[1].formula.as_ref().unwrap().cache,
            cells[0].formula.as_ref().unwrap().cache
        );
    }
    check_repeated_group_exclusions(globals, &leaf);
}

#[test]
fn cell8_repeated_local_3d_controls_check_targets_across_both_operand_widths() {
    let globals = native_local_links(&[(0, 0, 0)]);
    let reference = native_local_reference(0x5a, 0, 0, 0xc000);
    let area = native_local_area(0x7b, 0);
    let choose = native_control_formula(100, &[0x1e, 1, 0], &[reference.clone(), area]);
    let tokens = native_control_formula(1, &[0x1d, 1], &[choose, reference]);
    let expected = "IF(TRUE,CHOOSE(1,'검증'!A1,'검증'!A$1:$XFD1048576),'검증'!A1)";
    check_repeated_range_chain_with_globals(globals.clone(), &tokens, expected, true);
    check_repeated_query_evidence_with_globals(globals.clone(), &tokens, expected);

    let mut bad_target = tokens;
    bad_target[4] += 1;
    check_repeated_range_chain_with_globals(globals, &bad_target, expected, false);
}

#[test]
fn cell8_repeated_local_3d_queries_keep_windows_exports_and_source_citations() {
    let globals = native_local_links(&[(0, 0, 0)]);
    let mut tokens = native_local_reference(0x7a, 0, 0, 0xc000);
    tokens.extend([0x1e, 1, 0, 0x03]);
    check_repeated_bounded_query_with_globals(globals.clone(), &tokens, "'검증'!A1+1");
    check_repeated_query_evidence_with_globals(globals, &tokens, "'검증'!A1+1");
}

#[test]
fn cell8_repeated_names_keep_physical_prefix_slots_classes_and_canonical_scopes() {
    for class in [0x23, 0x43, 0x63] {
        let globals = vec![
            native_defined_name("FunctionPrefix", 907, 0, &[]),
            native_defined_name("", 0, 0, &[]),
            native_defined_name("계수", 0, 0, &[]),
            native_defined_name("계수", 0, 1, &[]),
            native_defined_name("Unresolved", 0, 9, &[]),
        ];
        for (index, expected) in [(3, "[0]!계수"), (4, "'검증'!계수")] {
            let mut tokens = native_name_operand(class, index);
            tokens.extend([0x1e, 2, 0, 0x03]);
            check_repeated_range_chain_with_globals(
                globals.clone(),
                &tokens,
                &format!("{expected}+2"),
                true,
            );
        }
        // An unusable placeholder is still an ordinal, not a deleted slot.
        for index in [0, 2, 5, 0x0001_0003, u32::MAX] {
            let workbook = parse(&cell8_stream(
                globals.clone(),
                vec![
                    native_formula(&native_name_operand(class, index), 0, &[]),
                    row_repeat(1, 2),
                ],
            ));
            assert_eq!(workbook.defined_names.len(), 5);
            for cell in &workbook.sheets[0].cells {
                assert!(cell.formula.as_ref().unwrap().derived_expression.is_none());
            }
        }
    }
}

#[test]
fn cell8_repeated_names_apply_exact_target_flags_and_actual_builtin_ids() {
    for (flags, eligible) in [
        (0, true),
        (1, true),
        (4, true),
        (8, false),
        (12, true),
        (907, false),
    ] {
        check_repeated_range_chain_with_globals(
            vec![native_defined_name("Rate", flags, 0, &[0x1e, 9, 0])],
            &native_name_operand(0x43, 1),
            "Rate",
            eligible,
        );
    }
    for (id, expected, eligible) in [
        (6, "_xlnm.Print_Area", true),
        (7, "_xlnm.Print_Titles", true),
        (13, "_xlnm._FilterDatabase", true),
        (8, "_xlnm.Builtin_8", false),
    ] {
        let name = char::from_u32(id).unwrap().to_string();
        check_repeated_range_chain_with_globals(
            vec![native_defined_name(&name, 0x21, 0, &[])],
            &native_name_operand(0x23, 1),
            expected,
            eligible,
        );
    }
}

#[test]
fn cell8_repeated_names_check_every_definition_before_and_after_the_target() {
    // These records remain ordinary extracted NAME evidence. An excluded
    // definition in any physical slot only withholds Name-containing repeats.
    for (name, flags, scope) in [
        ("Other", 0, 0),
        ("", 0, 0),
        ("FunctionPrefix", 907, 0),
        ("Other", 0, 9),
    ] {
        for definition in [vec![0x19, 2, 0, 0], vec![0x1e], vec![0xff]] {
            for before in [false, true] {
                let unsafe_record = native_defined_name(name, flags, scope, &definition);
                let target = native_defined_name("Rate", 0, 0, &[]);
                let globals = if before {
                    vec![unsafe_record, target]
                } else {
                    vec![target, unsafe_record]
                };
                check_repeated_range_chain_with_globals(
                    globals.clone(),
                    &native_name_operand(0x43, if before { 2 } else { 1 }),
                    "Rate",
                    false,
                );
                check_repeated_range_chain_with_globals(
                    globals,
                    &native_reference(0, 0xc000),
                    "A1",
                    true,
                );
            }
        }
    }
}

#[test]
fn cell8_repeated_names_accept_noncontrol_definition_attributes_in_every_slot() {
    for mask in [1, 0x10, 0x20, 0x21, 0x40, 0x41] {
        for (label, flags, scope) in [
            ("Other", 0, 0),
            ("", 907, 0),
            ("\u{6}", 32, 1),
            ("\u{7}", 32, 9),
        ] {
            for before in [false, true] {
                let definition = [native_reference(0, 0), vec![0x19, mask, 0xff, 0xff]].concat();
                let other = native_defined_name(label, flags, scope, &definition);
                let target = native_defined_name("Rate", 0, 0, &[]);
                let globals = if before {
                    vec![other, target]
                } else {
                    vec![target, other]
                };
                check_repeated_range_chain_with_globals(
                    globals,
                    &native_name_operand(0x43, if before { 2 } else { 1 }),
                    "Rate",
                    true,
                );
            }
        }
    }
}

#[test]
fn cell8_repeated_name_catalogs_accept_complete_nested_definition_controls() {
    for class in [0x22, 0x42, 0x62] {
        let choose = native_control_formula(
            100,
            &[0x1e, 1, 0],
            &[native_reference(0, 0), native_name_operand(0x43, u32::MAX)],
        );
        let mut valid = native_control_formula(1, &[0x1d, 1], &[choose, vec![0x1e, 7, 0]]);
        let terminal = valid.len() - 4;
        valid[terminal] = class;
        let mut invalid = valid.clone();
        invalid[4] += 1;
        for (definition, eligible) in [(&valid, true), (&invalid, false)] {
            for (label, flags, scope) in [
                ("Other", 0, 0),
                ("", 907, 0),
                ("\u{6}", 32, 1),
                ("\u{7}", 32, 9),
            ] {
                for before in [false, true] {
                    let other = native_defined_name(label, flags, scope, definition);
                    let target = native_defined_name("Rate", 0, 0, &[]);
                    let globals = if before {
                        vec![other, target]
                    } else {
                        vec![target, other]
                    };
                    check_repeated_range_chain_with_globals(
                        globals,
                        &native_name_operand(0x43, if before { 2 } else { 1 }),
                        "Rate",
                        eligible,
                    );
                }
            }
        }
    }
}

#[test]
fn cell8_repeated_names_accept_unrenderable_safe_definitions_without_expanding_them() {
    // Definition Name operands are copied without resolving their indices.
    // Self/forward/out-of-catalog aliases do not become an invented evaluator.
    for definition in [
        native_name_operand(0x23, 1),
        native_name_operand(0x43, 2),
        native_name_operand(0x63, u32::MAX),
        vec![0x03], // Structurally safe, though not a valid one-root RPN expression.
        vec![0x21, 0x73, 0x07], // Full function id1907; no text whitelist requirement.
        [vec![0x17, 0, 1, 0], vec![b'x'; 256]].concat(), // u16 definition string count.
    ] {
        let globals = vec![
            native_defined_name("Rate", 0, 0, &definition),
            // A non-target builtin6 with unresolved scope is still a slot.
            native_defined_name("\u{6}", 0x20, 9, &native_reference(0, 0)),
            native_defined_name("\u{7}", 0x20, 9, &native_reference(0, 0)),
        ];
        check_repeated_range_chain_with_globals(
            globals,
            &native_name_operand(0x43, 1),
            "Rate",
            true,
        );
    }
}

#[test]
fn cell8_repeated_names_keep_zero_definitions_descriptions_and_opaque_tails_distinct() {
    for (definition, description, tail, eligible) in [
        (vec![], 0, vec![0xff], true),
        (vec![], 1, vec![0, b'd', 0, 0xff], true),
        (vec![], 1, vec![0, b'd'], false),
        (vec![0x1e, 7, 0], 0, vec![0xff], true),
        (vec![0x1e, 7, 0], 1, vec![0, b'd', 0], false),
    ] {
        let mut record = native_defined_name("Rate", 0, 0, &definition);
        let mut payload = record.split_off(4);
        payload[11] = description;
        // These optional counts do not select the inspected description branch.
        for index in [10, 12, 13] {
            payload[index] = 1;
        }
        payload.extend(tail);
        check_repeated_range_chain_with_globals(
            vec![super::record(0x18, &payload)],
            &native_name_operand(0x43, 1),
            "Rate",
            eligible,
        );
    }
}

#[test]
fn cell8_repeated_names_do_not_become_reference_endpoints_or_bypass_formula_guards() {
    let globals = vec![native_defined_name("Rate", 0, 0, &[])];
    let name = native_name_operand(0x23, 1);
    for (operator, expected) in [
        (0x11, "Rate:$A$1"),
        (0x10, "Rate,$A$1"),
        (0x0f, "Rate $A$1"),
    ] {
        let tokens = native_reference_operator(&name, &native_reference(0, 0), operator);
        check_repeated_range_chain_with_globals(globals.clone(), &tokens, expected, false);
    }
    for (flags, tail) in [(4, vec![]), (8, vec![]), (0x8000, vec![]), (0, vec![0])] {
        let workbook = parse(&cell8_stream(
            globals.clone(),
            vec![
                native_formula(&name, flags, &tail),
                row_repeat(1, 2),
                row_repeat(2, 3),
            ],
        ));
        let source = &workbook.sheets[0].cells[0];
        let original = source.formula.as_ref().unwrap();
        assert_eq!(original.derived_expression_text(), Some("Rate"));
        for cell in &workbook.sheets[0].cells[1..] {
            let formula = cell.formula.as_ref().unwrap();
            assert!(formula.derived_expression.is_none());
            assert_eq!(formula.cache, original.cache);
            assert_eq!(formula.attributes["binary_tokens_hex"], hex::encode(&name));
            assert_eq!(cell.binary_source, source.binary_source);
        }
    }
    check_repeated_group_exclusions(globals, &name);
}

#[test]
fn cell8_repeated_name_queries_keep_windows_citations_and_saved_values() {
    let globals = vec![native_defined_name("NamedRate", 0, 0, &[])];
    let mut tokens = native_name_operand(0x63, 1);
    tokens.extend([0x1e, 1, 0, 0x03]);
    check_repeated_bounded_query_with_globals(globals.clone(), &tokens, "NamedRate+1");
    check_repeated_query_evidence_with_globals(globals, &tokens, "NamedRate+1");
}

fn native_range(left: &[u8], right: &[u8]) -> Vec<u8> {
    [left, right, &[0x11]].concat()
}

fn native_reference_operator(left: &[u8], right: &[u8], operator: u8) -> Vec<u8> {
    [left, right, &[operator]].concat()
}

fn native_control_formula(function: u16, selector: &[u8], branches: &[Vec<u8>]) -> Vec<u8> {
    let mut tokens = selector.to_vec();
    let start = tokens.len();
    let choose = function == 100;
    tokens.extend([0x19, if choose { 4 } else { 2 }, 0, 0]);
    if choose {
        tokens[start + 2..start + 4].copy_from_slice(&(branches.len() as u16).to_le_bytes());
        tokens.extend(((branches.len() + 1) as u16 * 2).to_le_bytes());
        tokens.resize(tokens.len() + branches.len() * 2, 0);
    }
    let mut skips = Vec::new();
    for branch in branches {
        tokens.extend(branch);
        skips.push(tokens.len());
        tokens.extend([0x19, 8, 0, 0]);
    }
    let terminal = tokens.len();
    tokens.extend([0x42, branches.len() as u8 + 1]);
    tokens.extend(function.to_le_bytes());
    for (index, &skip) in skips.iter().enumerate() {
        tokens[skip + 2..skip + 4].copy_from_slice(&((terminal - skip - 1) as u16).to_le_bytes());
        if choose || index == 0 {
            let offset = if choose {
                start + 6 + index * 2
            } else {
                start + 2
            };
            tokens[offset..offset + 2].copy_from_slice(&((skip - start) as u16).to_le_bytes());
        }
    }
    tokens
}

#[test]
fn cell8_repeated_control_formulas_preserve_chains_and_reject_bad_targets_only_at_destinations() {
    let choose = native_control_formula(
        100,
        &native_reference(0, 0xc000),
        &[vec![0x1e, 2, 0], vec![0x16]],
    );
    let valid = native_control_formula(1, &[0x1d, 1], &[choose, native_reference(4, 0)]);
    let mut invalid = valid.clone();
    invalid[4] += 1; // AttrIf targets a byte inside the first branch's delimiter.
    for (tokens, eligible) in [(&valid, true), (&invalid, false)] {
        let workbook = parse(&cell8_stream(
            vec![],
            vec![
                native_formula(tokens, 0, &[]),
                row_repeat(1, 2),
                row_repeat(2, 4),
            ],
        ));
        let sheet = &workbook.sheets[0];
        let source = &sheet.cells[0];
        let original = source.formula.as_ref().unwrap();
        assert_eq!(
            original.derived_expression_text(),
            Some("IF(TRUE,CHOOSE(A1,2,),$A$5)")
        );
        for cell in &sheet.cells[1..] {
            let formula = cell.formula.as_ref().unwrap();
            assert_eq!(formula.derived_expression.is_some(), eligible);
            assert_eq!(formula.cache, original.cache);
            assert_eq!(formula.attributes["binary_tokens_hex"], hex::encode(tokens));
            assert_eq!(cell.binary_source, source.binary_source);
            assert_eq!(
                cell.derived.len(),
                if cell.address.row() == 3 { 1 } else { 2 }
            );
            if let Some(derived) = &formula.derived_expression {
                assert_eq!(
                    formula.derived_expression_text(),
                    original.derived_expression_text()
                );
                assert_eq!(derived.provenance.method, row_repeats::TEXT_METHOD);
                assert_eq!(
                    derived.provenance.sources[0].range,
                    CellRange::single(source.address)
                );
            } else {
                assert!(formula.attributes["expression_decode_error"].contains("unresolved"));
            }
        }
    }
}

#[test]
fn cell8_repeated_a1_references_keep_coordinates_and_physical_source_through_chains() {
    for (flags, expected) in [
        (0, "$A$1+2"),
        (0x4000, "A$1+2"),
        (0x8000, "$A1+2"),
        (0xc000, "A1+2"),
    ] {
        let mut tokens = native_reference(0, flags);
        tokens.extend([0x1e, 2, 0, 0x03]);
        let workbook = parse(&cell8_stream(
            vec![],
            vec![
                native_formula(&tokens, 3, &[]),
                row_repeat(1, 2),
                row_repeat(2, 4),
            ],
        ));
        let sheet = &workbook.sheets[0];
        let source = sheet.cell(CellAddress::new(2, 2).unwrap()).unwrap();
        let source_formula = source.formula.as_ref().unwrap();
        assert_eq!(source_formula.derived_expression_text(), Some(expected));
        assert_eq!(
            source_formula
                .derived_expression
                .as_ref()
                .unwrap()
                .provenance
                .method,
            "legacy_postfix_token_decode"
        );
        for row in 3..=5 {
            let cell = sheet.cell(CellAddress::new(row, 2).unwrap()).unwrap();
            let formula = cell.formula.as_ref().unwrap();
            let derived = formula.derived_expression.as_ref().unwrap();
            assert_eq!(formula.derived_expression_text(), Some(expected));
            assert_eq!(derived.provenance.method, row_repeats::TEXT_METHOD);
            assert_eq!(derived.provenance.version.as_deref(), Some("1"));
            assert_eq!(derived.provenance.sources.len(), 1);
            assert_eq!(
                derived.provenance.sources[0].range,
                CellRange::single(source.address)
            );
            assert_eq!(
                derived.provenance.sources[0].file_hash,
                workbook.source.sha256
            );
            assert_eq!(derived.provenance.sources[0].sheet_id, sheet.id);
            assert!(formula.text.is_empty());
            assert_eq!(formula.cache, source_formula.cache);
            assert_eq!(formula.attributes, source_formula.attributes);
            assert_eq!(cell.binary_source, source.binary_source);
            assert_eq!(cell.derived.len(), if row == 3 { 1 } else { 2 });
            assert_eq!(cell.derived[0].value["source_row"], 2);
            assert_eq!(
                cell.derived[0].value["raw_hex"],
                hex::encode(row_repeat(1, 2))
            );
            if row > 3 {
                assert_eq!(cell.derived[1].value["source_row"], 3);
                assert_eq!(
                    cell.derived[1].value["raw_hex"],
                    hex::encode(row_repeat(2, 4))
                );
                assert_eq!(
                    cell.derived[1].provenance.sources[0].range.to_string(),
                    "B3"
                );
            }
            assert_eq!(
                derived.provenance.assumptions.len(),
                source_formula
                    .derived_expression
                    .as_ref()
                    .unwrap()
                    .provenance
                    .assumptions
                    .len()
                    + 1
            );
        }
    }
}

#[test]
fn cell8_repeated_function_text_keeps_calls_and_source_evidence_through_chains() {
    let mut absolute = native_reference(0, 0x4000);
    absolute.extend([0x21, 24, 0]);
    let mut nested = native_reference(0, 0x8000);
    nested.extend([0x41, 24, 0, 0x1e, 2, 0, 0x42, 0, 8, 0, 0x62, 3, 4, 0]);
    let mut optimized_sum = native_reference(0, 0xc000);
    optimized_sum.extend([0x19, 0x10, 0, 0]);
    let mut annotated = native_reference(0, 0x4000);
    annotated.extend([0x19, 0x40, 6, 8, 0x19, 0x01, 0, 0]);
    for (tokens, expected) in [
        (absolute, "ABS(A$1)"),
        (nested, "SUM(ABS($A1),2,ROW())"),
        (vec![0x22, 0, 9, 0], "COLUMN()"),
        (vec![0x61, 19, 0], "PI()"),
        (optimized_sum, "SUM(A1)"),
        (annotated, "A$1"),
        (
            vec![0x1d, 1, 0x16, 0x1e, 2, 0, 0x22, 3, 1, 0],
            "IF(TRUE,,2)",
        ),
    ] {
        let workbook = parse(&cell8_stream(
            vec![],
            vec![
                native_formula(&tokens, 3, &[]),
                row_repeat(1, 2),
                row_repeat(2, 4),
            ],
        ));
        let sheet = &workbook.sheets[0];
        let source = &sheet.cells[0];
        let original = source.formula.as_ref().unwrap();
        assert_eq!(original.derived_expression_text(), Some(expected));
        for cell in &sheet.cells[1..] {
            let formula = cell.formula.as_ref().unwrap();
            let derived = formula.derived_expression.as_ref().unwrap();
            assert_eq!(formula.derived_expression_text(), Some(expected));
            assert_eq!(formula.attributes, original.attributes);
            assert_eq!(formula.cache, original.cache);
            assert_eq!(cell.binary_source, source.binary_source);
            assert_eq!(derived.provenance.method, row_repeats::TEXT_METHOD);
            assert_eq!(derived.provenance.version.as_deref(), Some("1"));
            assert_eq!(derived.provenance.sources.len(), 1);
            assert_eq!(
                derived.provenance.sources[0].range,
                CellRange::single(source.address)
            );
            assert_eq!(
                derived.provenance.sources[0].file_hash,
                workbook.source.sha256
            );
            assert_eq!(derived.provenance.sources[0].sheet_id, sheet.id);
            assert_eq!(
                cell.derived.len(),
                if cell.address.row() == 3 { 1 } else { 2 }
            );
            assert_eq!(cell.derived[0].value["source_row"], 2);
            if cell.address.row() > 3 {
                assert_eq!(cell.derived[1].value["source_row"], 3);
            }
        }
    }
}

#[test]
fn cell8_repeated_a1_areas_keep_mixed_flags_at_grid_boundaries() {
    let mut tokens = vec![0x45];
    tokens.extend(0u32.to_le_bytes());
    tokens.extend(1_048_575u32.to_le_bytes());
    tokens.extend(0x4000u16.to_le_bytes());
    tokens.extend(0xbfffu16.to_le_bytes());
    let workbook = parse(&cell8_stream(
        vec![],
        vec![native_formula(&tokens, 0, &[]), row_repeat(1, 3)],
    ));
    for cell in &workbook.sheets[0].cells {
        assert_eq!(
            cell.formula.as_ref().unwrap().derived_expression_text(),
            Some("A$1:$XFD1048576")
        );
    }
}

fn check_repeated_range_chain(tokens: &[u8], expected: &str, eligible: bool) {
    check_repeated_range_chain_with_globals(vec![], tokens, expected, eligible);
}

fn check_repeated_range_chain_with_globals(
    globals: Vec<Vec<u8>>,
    tokens: &[u8],
    expected: &str,
    eligible: bool,
) {
    check_repeated_range_chain_with_extra(globals, tokens, &[], expected, eligible);
}

fn check_repeated_range_chain_with_extra(
    globals: Vec<Vec<u8>>,
    tokens: &[u8],
    extra: &[u8],
    expected: &str,
    eligible: bool,
) {
    let physical = native_formula(tokens, 3, extra);
    let first_repeat = row_repeat(1, 2);
    let second_repeat = row_repeat(2, 4);
    let workbook = parse(&cell8_stream(
        globals.clone(),
        vec![
            physical.clone(),
            first_repeat.clone(),
            second_repeat.clone(),
        ],
    ));
    let source_only = parse(&cell8_stream(globals, vec![physical.clone()]));
    let sheet = &workbook.sheets[0];
    assert_eq!(sheet.cells.len(), 4);
    let source = &sheet.cells[0];
    assert_eq!(source, &source_only.sheets[0].cells[0]);
    assert_eq!(source.address.to_string(), "B2");
    assert_eq!(
        source.binary_source.as_ref().unwrap().raw_hex,
        hex::encode(&physical)
    );
    let original = source.formula.as_ref().unwrap();
    assert_eq!(original.derived_expression_text(), Some(expected));
    assert!(!original.attributes.contains_key("expression_decode_error"));
    assert_eq!(
        original.attributes["binary_tokens_hex"],
        hex::encode(tokens)
    );
    assert_eq!(source.stored.value, None);
    assert_eq!(original.cache.value, Some(CellValue::Number(7.0)));
    let first_offset = source.binary_source.as_ref().unwrap().offset + physical.len() as u64;
    let citation = SourceRef {
        file_hash: workbook.source.sha256.clone(),
        sheet_id: sheet.id.clone(),
        range: CellRange::single(source.address),
    };
    for cell in &sheet.cells[1..] {
        let formula = cell.formula.as_ref().unwrap();
        assert_eq!(cell.stored, source.stored);
        assert_eq!(cell.binary_source, source.binary_source);
        assert_eq!(formula.cache, original.cache);
        assert!(formula.text.is_empty());
        assert_eq!(formula.attributes["binary_tokens_hex"], hex::encode(tokens));
        assert_eq!(
            cell.derived.len(),
            if cell.address.row() == 3 { 1 } else { 2 }
        );
        assert_eq!(cell.derived[0].value["raw_hex"], hex::encode(&first_repeat));
        assert_eq!(cell.derived[0].value["offset"], first_offset);
        assert_eq!(cell.derived[0].value["source_row"], 2);
        assert_eq!(cell.derived[0].provenance.sources, vec![citation.clone()]);
        if cell.address.row() > 3 {
            assert_eq!(
                cell.derived[1].value["raw_hex"],
                hex::encode(&second_repeat)
            );
            assert_eq!(
                cell.derived[1].value["offset"],
                first_offset + first_repeat.len() as u64
            );
            assert_eq!(cell.derived[1].value["source_row"], 3);
            assert_eq!(
                cell.derived[1].provenance.sources[0].range.to_string(),
                "B3"
            );
        }
        if eligible {
            let derived = formula.derived_expression.as_ref().unwrap();
            assert_eq!(formula.derived_expression_text(), Some(expected));
            assert_eq!(formula.attributes, original.attributes);
            assert_eq!(derived.provenance.method, row_repeats::TEXT_METHOD);
            assert_eq!(derived.provenance.version.as_deref(), Some("1"));
            assert_eq!(derived.provenance.sources, vec![citation.clone()]);
            assert_eq!(
                derived.provenance.assumptions.len(),
                original
                    .derived_expression
                    .as_ref()
                    .unwrap()
                    .provenance
                    .assumptions
                    .len()
                    + 1
            );
        } else {
            assert!(formula.derived_expression.is_none());
            assert!(formula.attributes["expression_decode_error"].contains("unresolved"));
        }
    }
}

#[test]
fn cell8_repeated_ranges_preserve_left_nesting_area_and_saved_right_parentheses() {
    let a = native_reference(0, 0xc000);
    let b = native_reference(1, 0xc001);
    let c = native_reference(2, 0xc002);
    let mut area = vec![0x45];
    area.extend(2u32.to_le_bytes());
    area.extend(3u32.to_le_bytes());
    area.extend(0xc002u16.to_le_bytes());
    area.extend(0xc003u16.to_le_bytes());
    let mut parenthesized = native_range(&b, &c);
    parenthesized.push(0x15);
    for (tokens, expected) in [
        (native_range(&native_range(&a, &b), &c), "A1:B2:C3"),
        (native_range(&a, &area), "A1:C3:D4"),
        (native_range(&a, &parenthesized), "A1:(B2:C3)"),
    ] {
        check_repeated_range_chain(&tokens, expected, true);
    }
}

#[test]
fn cell8_repeated_ranges_withhold_bare_right_nesting_and_call_endpoints_even_under_sum() {
    let a = native_reference(0, 0xc000);
    let b = native_reference(1, 0xc001);
    let c = native_reference(2, 0xc002);
    let bare_right = native_range(&a, &native_range(&b, &c));
    let mut hidden_in_sum = bare_right.clone();
    hidden_in_sum.extend([0x42, 1, 4, 0]);
    let mut reference_class_index = a.clone();
    reference_class_index.extend([0x1e, 1, 0, 0x22, 2, 29, 0]);
    for (tokens, expected) in [
        (bare_right, "A1:(B2:C3)"),
        (hidden_in_sum, "SUM(A1:(B2:C3))"),
        (native_range(&reference_class_index, &b), "INDEX(A1,1):B2"),
    ] {
        check_repeated_range_chain(&tokens, expected, false);
    }
}

#[test]
fn cell8_repeated_ranges_inside_if_choose_keep_control_targets_and_source_only_failures() {
    let range = native_range(&native_reference(0, 0xc000), &native_reference(1, 0xc001));
    let choose = native_control_formula(100, &[0x1e, 1, 0], &[range.clone(), vec![0x16]]);
    let valid = native_control_formula(1, &[0x1d, 1], &[choose, range]);
    let expected = "IF(TRUE,CHOOSE(1,A1:B2,),A1:B2)";
    check_repeated_range_chain(&valid, expected, true);
    check_repeated_query_evidence(&valid, expected);
    let mut bad_target = valid.clone();
    bad_target[4] += 1;
    check_repeated_range_chain(&bad_target, expected, false);
    // This range consumes the selector protected by AttrIf. The extra D4
    // restores ordinary call arity, but cannot restore control ownership.
    let borrowed_selector = native_control_formula(
        1,
        &native_reference(0, 0xc000),
        &[
            [
                native_reference(1, 0xc001),
                vec![0x11],
                native_reference(3, 0xc003),
            ]
            .concat(),
            native_reference(2, 0xc002),
        ],
    );
    check_repeated_range_chain(&borrowed_selector, "IF(A1:B2,D4,C3)", false);
}

#[test]
fn cell8_repeated_range_text_is_visible_through_bounded_find_and_read_pages() {
    let tokens = native_range(
        &native_range(&native_reference(0, 0xc000), &native_reference(1, 0xc001)),
        &native_reference(2, 0xc002),
    );
    check_repeated_bounded_query(&tokens, "A1:B2:C3");
}

fn check_repeated_bounded_query(tokens: &[u8], expected: &str) {
    check_repeated_bounded_query_with_globals(vec![], tokens, expected);
}

fn check_repeated_bounded_query_with_globals(globals: Vec<Vec<u8>>, tokens: &[u8], expected: &str) {
    use crate::query::{self, FindRequest, QueryOptions, ReadRequest};
    let workbook = parse(&cell8_stream(
        globals.clone(),
        vec![
            native_formula(&tokens, 0, &[]),
            row_repeat(1, 2),
            row_repeat(2, 4),
        ],
    ));
    let sheet = &workbook.sheets[0];
    let limits = Limits::default();
    let mut request = FindRequest {
        options: QueryOptions {
            page_size: 1,
            max_output_bytes: 8192,
            expected_file_hash: Some(workbook.source.sha256.clone()),
            ..QueryOptions::default()
        },
        query: expected.into(),
        sheet: Some(sheet.id.clone()),
        case_sensitive: true,
        include_formulas: true,
        context_radius: 0,
    };
    let mut addresses = Vec::new();
    for _ in 0..8 {
        let page = query::find(&workbook, &request, &limits).unwrap();
        assert_eq!(page.total_items, 4);
        assert!(page.items.len() <= 1);
        assert!(serde_json::to_vec(&page).unwrap().len() + 1 <= 8192);
        for item in &page.items {
            addresses.push(item.source.range.unwrap().to_string());
        }
        let Some(next) = page.continuation else { break };
        assert_ne!(request.options.continuation.as_ref(), Some(&next));
        request.options.continuation = Some(next);
    }
    assert_eq!(addresses, ["B2", "B3", "B4", "B5"]);
    request.options.continuation = None;
    request.include_formulas = false;
    assert_eq!(
        query::find(&workbook, &request, &limits)
            .unwrap()
            .total_items,
        0
    );
    let mut recovered = BTreeMap::<String, String>::new();
    let expected_chars = expected.chars().count();
    for offset in (0..expected_chars).step_by(3) {
        let mut request = ReadRequest {
            cells_only: true,
            sheet: sheet.id.clone(),
            range: "B3:B5".parse().unwrap(),
            options: QueryOptions {
                page_size: 1,
                text_offset: offset as u64,
                text_limit: 3,
                max_output_bytes: 8192,
                expected_file_hash: Some(workbook.source.sha256.clone()),
                ..QueryOptions::default()
            },
        };
        let mut seen = Vec::new();
        for _ in 0..16 {
            let page = query::read(&workbook, &request, &limits).unwrap();
            assert!(page.items.len() <= 1);
            assert!(serde_json::to_vec(&page).unwrap().len() + 1 <= 8192);
            for item in page.items.iter().filter(|item| item.kind == "cell") {
                let address = item.source.range.unwrap().to_string();
                seen.push(address.clone());
                recovered.entry(address).or_default().push_str(
                    item.data["formula"]["derived_expression"]["value"]
                        .as_str()
                        .unwrap(),
                );
                let window = item
                    .text_windows
                    .iter()
                    .find(|window| window.original_path == "/formula/derived_expression/value")
                    .unwrap();
                assert_eq!(
                    (window.offset, window.total_chars),
                    (offset as u64, expected_chars as u64)
                );
            }
            let Some(next) = page.continuation else { break };
            assert_ne!(request.options.continuation.as_ref(), Some(&next));
            request.options.continuation = Some(next);
        }
        assert_eq!(seen, ["B3", "B4", "B5"]);
    }
    assert_eq!(recovered.len(), 3);
    assert!(recovered.values().all(|text| text == expected));
}

#[test]
fn cell8_repeated_reference_operators_keep_mixed_edges_and_actual_saved_parentheses() {
    let a = native_reference(0, 0xc000);
    let b = native_reference(1, 0xc001);
    let c = native_reference(2, 0xc002);
    let d = native_reference(3, 0xc003);
    let union = native_reference_operator(&a, &b, 0x10);
    let mut saved_paren = union.clone();
    saved_paren.push(0x15);
    for (tokens, expected, eligible) in [
        (
            native_reference_operator(
                &native_range(&a, &b),
                &native_reference_operator(&c, &d, 0x0f),
                0x10,
            ),
            "A1:B2,C3 D4",
            true,
        ),
        (
            native_reference_operator(&native_range(&a, &b), &c, 0x0f),
            "A1:B2 C3",
            true,
        ),
        (native_range(&saved_paren, &c), "(A1,B2):C3", true),
        (native_range(&union, &c), "(A1,B2):C3", false),
    ] {
        check_repeated_range_chain(&tokens, expected, eligible);
    }
}

#[test]
fn cell8_repeated_direct_union_arguments_need_saved_parentheses_and_failures_stay_withheld() {
    let union = native_reference_operator(
        &native_reference(0, 0xc000),
        &native_reference(1, 0xc001),
        0x10,
    );
    for (call, expected) in [
        (vec![0x21, 24, 0], "ABS((A1,B2))"),
        (vec![0x42, 1, 4, 0], "SUM((A1,B2))"),
        (vec![0x19, 0x10, 0, 0], "SUM((A1,B2))"),
    ] {
        for parenthesized in [false, true] {
            let mut tokens = union.clone();
            if parenthesized {
                tokens.push(0x15);
            }
            tokens.extend(&call);
            check_repeated_range_chain(&tokens, expected, parenthesized);
        }
    }
    let mut arithmetic_descendant = union.clone();
    arithmetic_descendant.extend([0x1e, 1, 0, 0x03, 0x42, 1, 4, 0]);
    // The saved call has one argument. Its canonical comma-bearing text does
    // not promise to recover that argument count when reparsed.
    check_repeated_range_chain(&arithmetic_descendant, "SUM(A1,B2+1)", true);
    let mut failed_inner_call = union;
    failed_inner_call.extend([0x21, 24, 0, 0x1e, 1, 0, 0x03, 0x42, 1, 4, 0]);
    check_repeated_range_chain(&failed_inner_call, "SUM(ABS((A1,B2))+1)", false);
}

#[test]
fn cell8_repeated_union_control_arguments_preserve_saved_parentheses_and_protected_floors() {
    let a = native_reference(0, 0xc000);
    let b = native_reference(1, 0xc001);
    let c = native_reference(2, 0xc002);
    let union = native_reference_operator(&a, &b, 0x10);
    for parenthesized in [false, true] {
        let mut branch = union.clone();
        if parenthesized {
            branch.push(0x15);
        }
        let conditional = native_control_formula(1, &[0x1d, 1], &[branch.clone(), c.clone()]);
        check_repeated_range_chain(&conditional, "IF(TRUE,(A1,B2),C3)", parenthesized);
        let choice = native_control_formula(100, &[0x1e, 1, 0], &[branch, c.clone()]);
        check_repeated_range_chain(&choice, "CHOOSE(1,(A1,B2),C3)", parenthesized);
    }
    let mut branch = union;
    branch.push(0x15);
    let choice = native_control_formula(100, &[0x1e, 1, 0], &[branch, c.clone()]);
    let conditional = native_control_formula(1, &[0x1d, 1], &[choice, c.clone()]);
    check_repeated_range_chain(&conditional, "IF(TRUE,CHOOSE(1,(A1,B2),C3),C3)", true);
    // Isect consumes the protected selector; a later D4 restores ordinary
    // call arity without restoring the branch's saved stack ownership.
    let borrowed = native_control_formula(
        1,
        &a,
        &[[b, vec![0x0f], native_reference(3, 0xc003)].concat(), c],
    );
    check_repeated_range_chain(&borrowed, "IF(A1 B2,D4,C3)", false);
}

#[test]
fn cell8_repeated_union_and_intersection_queries_keep_saved_values_and_physical_citations() {
    let a = native_reference(0, 0xc000);
    let b = native_reference(1, 0xc001);
    for (tokens, expected) in [
        (native_reference_operator(&a, &b, 0x10), "A1,B2"),
        (native_reference_operator(&a, &b, 0x0f), "A1 B2"),
    ] {
        check_repeated_bounded_query(&tokens, expected);
        check_repeated_query_evidence(&tokens, expected);
    }
    let mut arithmetic_descendant = native_reference_operator(&a, &b, 0x10);
    arithmetic_descendant.extend([0x1e, 1, 0, 0x03, 0x42, 1, 4, 0]);
    check_repeated_bounded_query(&arithmetic_descendant, "SUM(A1,B2+1)");
    check_repeated_query_evidence(&arithmetic_descendant, "SUM(A1,B2+1)");
}

#[test]
fn cell8_repeated_text_excludes_unsupported_flags_tails_and_token_contexts() {
    let ordinary = native_reference(0, 0xc000);
    let mut offset_reference = ordinary.clone();
    offset_reference[0] = 0x4c;
    let function = vec![0x21, 63, 0]; // RAND is supported, but outside the finite proof.
    let cases = [
        (ordinary.clone(), 4, vec![]),
        (ordinary.clone(), 8, vec![]),
        (ordinary.clone(), 0x8000, vec![]),
        (ordinary.clone(), 0, vec![0]),
        (offset_reference, 0, vec![]),
        (function, 0, vec![]),
        (vec![0x16], 0, vec![]),
        (vec![0x44, 0], 0, vec![]),
    ];
    for (tokens, flags, extra) in cases {
        let workbook = parse(&cell8_stream(
            vec![],
            vec![
                native_formula(&tokens, flags, &extra),
                row_repeat(1, 2),
                row_repeat(2, 3),
            ],
        ));
        let source = &workbook.sheets[0].cells[0];
        for cell in &workbook.sheets[0].cells[1..] {
            let formula = cell.formula.as_ref().unwrap();
            assert!(formula.derived_expression.is_none(), "{tokens:?}, {flags}");
            assert!(formula.attributes["expression_decode_error"].contains("unresolved"));
            assert_eq!(cell.binary_source, source.binary_source);
            assert_eq!(formula.cache, source.formula.as_ref().unwrap().cache);
        }
    }
}

#[test]
fn cell8_repeated_text_preserves_string_bytes_that_resemble_reference_tokens() {
    // UTF-16 string characters match excluded token bytes; only the actual
    // decoded token boundary is used to classify this expression.
    let tokens = [0x17, 4, 0, 1, 0x4c, 0, 0x23, 0, 0x16, 0, 0x19, 0];
    let workbook = parse(&cell8_stream(
        vec![],
        vec![native_formula(&tokens, 0, &[]), row_repeat(1, 2)],
    ));
    let cells = &workbook.sheets[0].cells;
    assert_eq!(
        cells[1].formula.as_ref().unwrap().derived_expression_text(),
        cells[0].formula.as_ref().unwrap().derived_expression_text()
    );
    assert!(
        cells[1]
            .formula
            .as_ref()
            .unwrap()
            .derived_expression
            .is_some()
    );
}

#[test]
fn cell8_repeated_ordinary_text_does_not_bypass_malformed_companion_checks() {
    for id in [0x0221, 0x04bc] {
        let error = parse_error(&cell8_stream(
            vec![],
            vec![
                native_formula(&native_reference(0, 0xc000), 0, &[]),
                record(id, &[]),
                row_repeat(1, 2),
            ],
        ));
        assert!(error.contains("anchor does not contain PtgExp"), "{error}");
    }
}

#[test]
fn cell8_repeated_text_queries_and_evidence_keep_source_citations_and_saved_values() {
    let mut tokens = native_reference(0, 0xc000);
    tokens.extend([0x1e, 2, 0, 0x03]);
    check_repeated_query_evidence(&tokens, "A1+2");
    tokens.extend([0x21, 24, 0]);
    check_repeated_query_evidence(&tokens, "ABS(A1+2)");
    tokens.extend([0x19, 0x10, 0, 0, 0x16, 0x22, 2, 4, 0]);
    check_repeated_query_evidence(&tokens, "SUM(SUM(ABS(A1+2)),)");
    let choose = native_control_formula(100, &[0x1e, 1, 0], &[tokens, vec![0x16]]);
    check_repeated_query_evidence(&choose, "CHOOSE(1,SUM(SUM(ABS(A1+2)),),)");
    let conditional = native_control_formula(1, &[0x1d, 1], &[choose]);
    check_repeated_query_evidence(&conditional, "IF(TRUE,CHOOSE(1,SUM(SUM(ABS(A1+2)),),))");
}

fn check_repeated_query_evidence(tokens: &[u8], expected: &str) {
    check_repeated_query_evidence_with_globals(vec![], tokens, expected);
}

fn check_repeated_query_evidence_with_globals(
    globals: Vec<Vec<u8>>,
    tokens: &[u8],
    expected: &str,
) {
    use crate::{
        query::{self, FindRequest, QueryOptions, ReadRequest},
        tables::{self, MarkdownLimits},
    };
    let workbook = parse(&cell8_stream(
        globals.clone(),
        vec![native_formula(&tokens, 0, &[]), row_repeat(1, 2)],
    ));
    let sheet = &workbook.sheets[0];
    let source_only = parse(&cell8_stream(
        globals,
        vec![native_formula(&tokens, 0, &[])],
    ));
    assert_eq!(sheet.cells[0], source_only.sheets[0].cells[0]);
    let limits = Limits::default();
    let mut request = FindRequest {
        options: QueryOptions::default(),
        query: expected.into(),
        sheet: Some(sheet.id.clone()),
        case_sensitive: true,
        include_formulas: true,
        context_radius: 0,
    };
    let found = query::find(&workbook, &request, &limits).unwrap();
    assert_eq!(found.total_items, 2);
    let hit = found
        .items
        .iter()
        .find(|item| {
            item.source
                .range
                .is_some_and(|range| range.to_string() == "B3")
        })
        .unwrap();
    assert_eq!(
        hit.data["matched_fields"],
        serde_json::json!(["formula.derived_expression.value"])
    );
    assert_eq!(
        hit.data["cell"]["formula"]["derived_expression"]["provenance"]["method"],
        row_repeats::TEXT_METHOD
    );
    request.include_formulas = false;
    assert_eq!(
        query::find(&workbook, &request, &limits)
            .unwrap()
            .total_items,
        0
    );
    let read = query::read(
        &workbook,
        &ReadRequest {
            cells_only: true,
            options: QueryOptions::default(),
            sheet: sheet.id.clone(),
            range: "B3".parse().unwrap(),
        },
        &limits,
    )
    .unwrap();
    let item = read.items.iter().find(|item| item.kind == "cell").unwrap();
    assert_eq!(
        item.data["formula"]["derived_expression"]["value"],
        expected
    );
    assert_eq!(
        item.data["formula"]["attributes"]["binary_tokens_hex"],
        hex::encode(&tokens)
    );
    let expected_source = SourceRef {
        file_hash: workbook.source.sha256.clone(),
        sheet_id: sheet.id.clone(),
        range: "B2".parse().unwrap(),
    };
    assert_eq!(
        item.data["formula"]["derived_expression"]["provenance"]["sources"],
        serde_json::json!([expected_source])
    );
    let md = tables::read_table(
        &workbook,
        &sheet.id,
        "B3".parse().unwrap(),
        &MarkdownLimits::default(),
    )
    .unwrap();
    let html = tables::read_table_html(
        &workbook,
        &sheet.id,
        "B3".parse().unwrap(),
        &MarkdownLimits::default(),
    )
    .unwrap();
    // Markdown escapes dollar signs; HTML escapes apostrophes. Compare the
    // actual encoded expression in each output, including the mixed-dollar area.
    for (output, rendered_expression) in [
        (
            &md.markdown,
            expected
                .replace('$', "&#36;")
                .replace('[', "&#91;")
                .replace(']', "&#93;"),
        ),
        (&html.html, expected.replace('\'', "&#39;")),
    ] {
        assert!(output.contains(&format!("derived binary formula: {rendered_expression}")));
        assert!(output.contains("saved: 7"));
        assert!(
            output
                .replace("&#95;", "_")
                .contains(row_repeats::TEXT_METHOD)
        );
        assert!(output.contains(workbook.source.sha256.as_str()));
        assert!(output.contains("B2"));
    }
    let mut without_projection = workbook.clone();
    without_projection.sheets[0].cells[1]
        .formula
        .as_mut()
        .unwrap()
        .derived_expression = None;
    assert_eq!(
        crate::export::markdown(&workbook, None, &limits).unwrap(),
        crate::export::markdown(&without_projection, None, &limits).unwrap()
    );
}

#[test]
fn cell8_repeated_text_provenance_is_budgeted_before_cloning() {
    let ordinary = native_reference(0, 0xc000);
    let mut function = ordinary.clone();
    function.extend([0x21, 24, 0]);
    let mut annotated_missing = ordinary.clone();
    annotated_missing.extend([0x19, 0x10, 0, 0, 0x16, 0x22, 2, 4, 0]);
    let control = native_control_formula(1, &[0x1d, 1], &[ordinary.clone()]);
    let range = native_range(&ordinary, &native_reference(1, 0xc001));
    let union = native_reference_operator(&ordinary, &native_reference(1, 0xc001), 0x10);
    let intersection = native_reference_operator(&ordinary, &native_reference(1, 0xc001), 0x0f);
    for (tokens, globals) in [
        ordinary,
        function,
        annotated_missing,
        control,
        range,
        union,
        intersection,
    ]
    .into_iter()
    .map(|tokens| (tokens, vec![]))
    .chain([
        (
            native_name_operand(0x43, 1),
            vec![native_defined_name("Rate", 0, 0, &[])],
        ),
        (
            native_local_reference(0x5a, 0, 0, 0xc000),
            native_local_links(&[(0, 0, 0)]),
        ),
        (namex::operand(0x59, 0, 1, 0xffff), namex::globals()),
        (errors_and_offsets::absolute_ref(0x4c, 4, 2), vec![]),
        (vec![0x2a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff], vec![]),
        (
            errors_and_offsets::local_error(0x5c, 0, false),
            native_local_links(&[(0, 0, 0)]),
        ),
    ]) {
        let workbook = parse(&cell8_stream(
            globals,
            vec![native_formula(&tokens, 0, &[])],
        ));
        let source = &workbook.sheets[0].cells[0];
        let raw = row_repeat(1, 2);
        let record = Record {
            id: 0xb002,
            offset: 0,
            header_size: 4,
            data: &raw[4..],
        };
        let run = |limits: &Limits| {
            let mut cells = BTreeMap::from([(source.address, source.clone())]);
            let mut sheet = Sheet::new("s", "s", 0, "Workbook");
            let mut budget = Budget {
                limits,
                started: Instant::now(),
                text_bytes: 0,
                cells: 1,
                metadata_items: 0,
            };
            let result = row_repeats::expand(
                record,
                &raw,
                "Workbook",
                &mut cells,
                &mut sheet,
                &mut budget,
                &mut row_repeats::SourceContext {
                    active_row: Some(source.address.row()),
                    formulas: BTreeMap::from([(
                        source.binary_source.as_ref().unwrap().offset,
                        row_repeats::FormulaSource::Ordinary,
                    )]),
                },
            );
            (result, cells, budget.text_bytes, budget.metadata_items)
        };
        let (result, cells, bytes, items) = run(&Limits::default());
        result.unwrap();
        let repeated = &cells[&CellAddress::new(3, 2).unwrap()];
        assert_eq!(
            repeated
                .formula
                .as_ref()
                .unwrap()
                .derived_expression
                .as_ref()
                .unwrap()
                .provenance
                .method,
            row_repeats::TEXT_METHOD
        );
        assert!(bytes >= serde_json::to_vec(repeated).unwrap().len() as u64);
        let exact = Limits {
            max_decoded_text_bytes: bytes,
            max_metadata_items: items,
            ..Limits::default()
        };
        let (result, _, _, _) = run(&exact);
        result.unwrap();
        for limits in [
            Limits {
                max_decoded_text_bytes: bytes - 1,
                ..Limits::default()
            },
            Limits {
                max_metadata_items: items - 1,
                ..Limits::default()
            },
        ] {
            let (result, cells, _, _) = run(&limits);
            assert!(result.is_err());
            assert_eq!(cells.len(), 1);
            assert_eq!(&cells[&source.address], source);
        }
        let (result, cells, _, _) = run(&Limits {
            max_string_bytes: 128,
            ..Limits::default()
        });
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("individual string bytes")
        );
        assert_eq!(cells.len(), 1);
    }
}

#[test]
fn cell8_repeated_text_full_extraction_enforces_final_citation_budgets() {
    let ordinary = native_reference(0, 0xc000);
    let mut function = ordinary.clone();
    function.extend([0x21, 24, 0]);
    let mut annotated_missing = ordinary.clone();
    annotated_missing.extend([0x19, 0x10, 0, 0, 0x16, 0x22, 2, 4, 0]);
    let range = native_range(&ordinary, &native_reference(1, 0xc001));
    let union = native_reference_operator(&ordinary, &native_reference(1, 0xc001), 0x10);
    let intersection = native_reference_operator(&ordinary, &native_reference(1, 0xc001), 0x0f);
    for (tokens, globals) in [
        ordinary,
        function,
        annotated_missing,
        range,
        union,
        intersection,
    ]
    .into_iter()
    .map(|tokens| (tokens, vec![]))
    .chain([
        (
            native_name_operand(0x43, 1),
            vec![native_defined_name("Rate", 0, 0, &[])],
        ),
        (
            native_local_reference(0x5a, 0, 0, 0xc000),
            native_local_links(&[(0, 0, 0)]),
        ),
        (namex::operand(0x59, 0, 1, 0xffff), namex::globals()),
        (errors_and_offsets::absolute_ref(0x4c, 4, 2), vec![]),
        (vec![0x2a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff], vec![]),
        (
            errors_and_offsets::local_error(0x5c, 0, false),
            native_local_links(&[(0, 0, 0)]),
        ),
    ]) {
        let stream = cell8_stream(
            globals,
            vec![native_formula(&tokens, 0, &[]), row_repeat(1, 2)],
        );
        let run = |limits: &Limits| {
            parse_stream(
                &stream,
                "Workbook",
                SourceFile {
                    sha256: FileHash::parse(&"ab".repeat(32)).unwrap(),
                    size_bytes: stream.len() as u64,
                    file_name: None,
                },
                limits,
                Instant::now(),
            )
        };
        for text_budget in [false, true] {
            let mut low = 0;
            let mut high = if text_budget {
                Limits::default().max_decoded_text_bytes
            } else {
                Limits::default().max_metadata_items
            };
            while low < high {
                let middle = low + (high - low) / 2;
                let mut limits = Limits::default();
                if text_budget {
                    limits.max_decoded_text_bytes = middle;
                } else {
                    limits.max_metadata_items = middle;
                }
                if run(&limits).is_ok() {
                    high = middle;
                } else {
                    low = middle + 1;
                }
            }
            assert!(low > 0);
            let mut exact = Limits::default();
            if text_budget {
                exact.max_decoded_text_bytes = low;
            } else {
                exact.max_metadata_items = low;
            }
            let workbook = run(&exact).unwrap();
            let derived = workbook.sheets[0].cells[1]
                .formula
                .as_ref()
                .unwrap()
                .derived_expression
                .as_ref()
                .unwrap();
            assert_eq!(derived.provenance.sources.len(), 1);
            assert_eq!(derived.provenance.sources[0].range.to_string(), "B2");
            if text_budget {
                exact.max_decoded_text_bytes -= 1;
            } else {
                exact.max_metadata_items -= 1;
            }
            assert!(run(&exact).is_err());
        }
    }
}

#[test]
fn cell8_repeated_formulas_do_not_inherit_group_or_table_membership() {
    check_repeated_group_exclusions(vec![], &[0x1e, 1, 0]);
}

fn native_group_at_b2(
    kind: FormulaKind,
    record_id: u16,
    last_row: u32,
    group_tokens: &[u8],
) -> [Vec<u8>; 2] {
    let mut formula = vec![0; 24];
    formula[..4].copy_from_slice(&1u32.to_le_bytes());
    formula[4..6].copy_from_slice(&1u16.to_le_bytes());
    formula[8..16].copy_from_slice(&7f64.to_le_bytes());
    formula[16] = if kind == FormulaKind::Shared { 8 } else { 0 };
    formula[22..24].copy_from_slice(&7u16.to_le_bytes());
    formula.extend([
        if kind == FormulaKind::DataTable { 2 } else { 1 },
        1,
        0,
        0,
        0,
        1,
        0,
    ]);
    let mut metadata = vec![
        0;
        match kind {
            FormulaKind::Shared => 16,
            FormulaKind::Array => 20,
            _ => 26,
        }
    ];
    metadata[..4].copy_from_slice(&1u32.to_le_bytes());
    metadata[4..8].copy_from_slice(&last_row.to_le_bytes());
    metadata[8..10].copy_from_slice(&1u16.to_le_bytes());
    metadata[10..12].copy_from_slice(&1u16.to_le_bytes());
    if kind != FormulaKind::DataTable {
        let count_at = metadata.len() - 2;
        metadata[count_at..].copy_from_slice(&(group_tokens.len() as u16).to_le_bytes());
        metadata.extend(group_tokens);
    }
    [record(6, &formula), record(record_id, &metadata)]
}

#[test]
fn cell8_repeated_groups_require_every_member_and_preserve_chained_sources() {
    for (kind, record_id, label) in [
        (FormulaKind::Array, 0x0221, "array formula"),
        (FormulaKind::DataTable, 0x0236, "data table"),
    ] {
        let [formula, metadata] = native_group_at_b2(kind, record_id, 3, &[0x1e, 1, 0]);
        let with_gap = cell8_stream(
            vec![],
            vec![formula.clone(), metadata.clone(), row_repeat(1, 2)],
        );
        assert!(parse_error(&with_gap).contains(&format!(
            "{label} B2:B4 has 2 saved member cells, expected 3"
        )));
        let workbook = parse(&cell8_stream(
            vec![],
            vec![formula, metadata, row_repeat(1, 2), row_repeat(2, 4)],
        ));
        let cells = &workbook.sheets[0].cells;
        assert_eq!(cells.len(), 4);
        assert_eq!(cells[0].formula.as_ref().unwrap().kind, kind);
        for cell in &cells[1..3] {
            let repeated = cell.formula.as_ref().unwrap();
            assert_eq!(repeated.kind, kind);
            assert_eq!(repeated.range.unwrap().to_string(), "B2:B4");
            assert_eq!(cell.binary_source, cells[0].binary_source);
        }
        assert_eq!(cells[2].derived.len(), 2);
        assert_eq!(
            cells[3].formula.as_ref().unwrap().kind,
            FormulaKind::Unknown
        );
        assert_eq!(cells[3].binary_source, cells[0].binary_source);
    }
}

#[test]
fn cell8_array_repeat_chain_keeps_text_past_the_group() {
    let tokens = [0x45, 1, 0, 0, 0, 3, 0, 0, 0, 5, 0, 5, 0, 0x1e, 2, 0, 0x05];
    let [formula, array] = native_group_at_b2(FormulaKind::Array, 0x0221, 1, &tokens);
    let workbook = parse(&cell8_stream(
        vec![],
        vec![formula, array, row_repeat(1, 2), row_repeat(2, 3)],
    ));
    let cells = &workbook.sheets[0].cells;
    assert_eq!(cells.len(), 3);
    let source = &cells[0];
    let saved = source.formula.as_ref().unwrap();
    for cell in &cells[1..] {
        let repeated = cell.formula.as_ref().unwrap();
        assert_eq!(repeated.derived_expression_text(), Some("$F$2:$F$4*2"));
        assert_eq!(repeated.kind, FormulaKind::Unknown);
        assert_eq!(repeated.range, None);
        assert_eq!(repeated.cache, saved.cache);
        assert_eq!(cell.binary_source, source.binary_source);
        let expression = repeated.derived_expression.as_ref().unwrap();
        assert_eq!(expression.provenance.sources.len(), 1);
        assert_eq!(expression.provenance.sources[0].range.to_string(), "B2");
    }
    assert_eq!(cells[2].derived.len(), 2);
    assert_eq!(
        cells[2].derived[0].provenance.sources[0].range.to_string(),
        "B2"
    );
    assert_eq!(
        cells[2].derived[1].provenance.sources[0].range.to_string(),
        "B3"
    );
}

#[test]
fn cell8_repeated_array_if_requires_saved_branch_targets() {
    let valid = hex::decode(concat!(
        "650100000003000000050005001e01000d19020e00",
        "1706000041636365707419080f0017040000486f6c641908030042030100",
    ))
    .unwrap();
    let expression = r#"IF($F$2:$F$4>1,"Accept","Hold")"#;
    for (branch, offset) in [
        ("saved offsets", None),
        ("IF", Some(19)),
        ("first skip", Some(33)),
        ("last skip", Some(45)),
    ] {
        let mut tokens = valid.clone();
        if let Some(offset) = offset {
            tokens[offset] -= 1;
        }
        let [formula, array] = native_group_at_b2(FormulaKind::Array, 0x0221, 2, &tokens);
        let workbook = parse(&cell8_stream(
            vec![],
            vec![formula, array, row_repeat(1, 2), row_repeat(2, 3)],
        ));
        let cells = &workbook.sheets[0].cells;
        assert_eq!(cells.len(), 3);
        let source = &cells[0];
        assert!(source.binary_source.is_some());
        let saved = source.formula.as_ref().unwrap();
        assert_eq!(saved.derived_expression_text(), Some(expression));
        assert_eq!(saved.cache.value, Some(CellValue::Number(7.0)));
        assert_eq!(
            saved.attributes["binary_group_tokens_hex"],
            hex::encode(&tokens)
        );
        for (cell, kind) in cells[1..]
            .iter()
            .zip([FormulaKind::Array, FormulaKind::Unknown])
        {
            let repeated = cell.formula.as_ref().unwrap();
            assert_eq!(repeated.kind, kind);
            assert_eq!(repeated.cache, saved.cache);
            assert_eq!(
                repeated.attributes["binary_tokens_hex"],
                saved.attributes["binary_tokens_hex"]
            );
            assert_eq!(
                repeated.attributes["binary_repeat_source_group_tokens_hex"],
                saved.attributes["binary_group_tokens_hex"]
            );
            assert_eq!(cell.binary_source, source.binary_source);
            assert_eq!(
                cell.derived[0].provenance.sources[0].range,
                CellRange::single(source.address)
            );
            assert_eq!(
                repeated.derived_expression_text(),
                offset.is_none().then_some(expression),
                "{} with {branch}",
                cell.address,
            );
        }
    }
}

#[test]
fn cell8_array_replacements_require_a_physical_value_or_formula_at_each_slot() {
    let [formula, array] = native_group_at_b2(FormulaKind::Array, 0x0221, 3, &[0x1e, 1, 0]);
    let mut blank = [0; 8];
    blank[0] = 2; // B3
    blank[4] = 1;
    let mut number = native_number(2, 12.5);
    number[8] = 1; // B3
    for replacement in [record(0x0201, &blank), number] {
        let stream = cell8_stream(
            vec![],
            vec![
                formula.clone(),
                array.clone(),
                replacement,
                row_repeat(2, 3),
            ],
        );
        assert!(parse_error(&stream).contains("array formula B2:B4"));
    }
}

#[test]
fn cell8_unlinked_followers_require_an_earlier_physical_target() {
    for (kind, record_id, token) in [
        (FormulaKind::Array, 0x0221, "PtgExp"),
        (FormulaKind::DataTable, 0x0236, "PtgTbl"),
    ] {
        let [mut follower, _] = native_group_at_b2(kind, record_id, 2, &[0x1e, 1, 0]);
        follower[4] = 2; // B3 points to B2.
        let mut target = native_number(1, 5.0);
        target[8] = 1;
        let mut repeated_target = target.clone();
        repeated_target[4] = 0; // B1 is repeated into B2.
        for records in [
            vec![follower.clone()],
            vec![follower.clone(), target.clone()],
            vec![repeated_target, row_repeat(0, 1), follower.clone()],
        ] {
            assert!(
                parse_error(&cell8_stream(vec![], records))
                    .contains(&format!("orphan {token} at B3"))
            );
        }
        if kind == FormulaKind::Array {
            follower[20] = 8; // Shared membership needs the exact header.
            let stream = cell8_stream(vec![], vec![target, follower]);
            assert!(parse_error(&stream).contains("orphan PtgExp at B3"));
        }
    }
}

fn check_repeated_group_exclusions(globals: Vec<Vec<u8>>, group_tokens: &[u8]) {
    for (kind, record_id, source_kind) in [
        (FormulaKind::Shared, 0x04bc, "shared"),
        (FormulaKind::Array, 0x0221, "array"),
        (FormulaKind::DataTable, 0x0236, "data_table"),
    ] {
        // B3 is inside the shared range and outside the array and table ranges.
        let last_row = if kind == FormulaKind::Shared { 2 } else { 1 };
        let [formula, metadata] = native_group_at_b2(kind, record_id, last_row, group_tokens);
        let workbook = parse(&cell8_stream(
            globals.clone(),
            vec![formula, metadata, row_repeat(1, 2), row_repeat(2, 3)],
        ));
        let cells = &workbook.sheets[0].cells;
        let original = cells[0].formula.as_ref().unwrap();
        assert_eq!(original.kind, kind);
        assert!(original.range.is_some());
        for (index, cell) in cells[1..].iter().enumerate() {
            let repeated = cell.formula.as_ref().unwrap();
            assert_eq!(repeated.kind, FormulaKind::Unknown);
            assert_eq!(repeated.range, None);
            assert_eq!(repeated.reference, None);
            assert_eq!(repeated.derived_expression, None);
            assert_eq!(repeated.cache, original.cache);
            assert_eq!(cell.binary_source, cells[0].binary_source);
            assert_eq!(
                repeated.attributes["binary_tokens_hex"],
                original.attributes["binary_tokens_hex"]
            );
            assert_eq!(
                repeated.attributes["binary_repeat_source_formula_kind"],
                source_kind
            );
            assert_eq!(
                repeated.attributes["binary_repeat_source_formula_reference"],
                original.reference.as_ref().unwrap().as_str()
            );
            assert_eq!(
                repeated.attributes["binary_repeat_source_formula_range"],
                original.range.unwrap().to_string()
            );
            for (key, value) in &original.attributes {
                if key.starts_with("binary_group_") || key.starts_with("binary_table_") {
                    assert!(!repeated.attributes.contains_key(key));
                    assert_eq!(
                        &repeated.attributes[&key.replacen("binary_", "binary_repeat_source_", 1)],
                        value
                    );
                }
            }
            assert_eq!(cell.derived.len(), index + 1);
            assert!(repeated.attributes["expression_decode_error"].contains("unresolved"));
        }
    }
}

#[test]
fn cell8_repeated_rows_enforce_cell_and_row_metadata_budgets_before_expansion() {
    for rows in [
        vec![native_number(0, 1.0), row_repeat(0, 1048575)],
        vec![native_row(0, 0), row_repeat(0, 1048575)],
    ] {
        let stream = cell8_stream(vec![], rows);
        let error = parse_stream(
            &stream,
            "Workbook",
            SourceFile {
                sha256: FileHash::parse(&"ab".repeat(32)).unwrap(),
                size_bytes: stream.len() as u64,
                file_name: None,
            },
            &Limits {
                max_cells: 2,
                ..Limits::default()
            },
            Instant::now(),
        )
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("cells") || error.contains("row metadata"),
            "{error}"
        );
    }
}

#[test]
fn cell8_repeated_name_catalogs_accept_arrays_with_complete_auxiliary_data() {
    for class in [0x20, 0x40, 0x60] {
        let array = vec![class, 0, 0, 0, 0, 0, 0, 0];
        let reference = native_reference(0, 0);
        for definition in [
            array.clone(),
            [array.clone(), reference, vec![0x03]].concat(),
            native_control_formula(1, &[0x1d, 1], &[array, vec![0x1e, 7, 0]]),
        ] {
            for (label, flags, scope) in [
                ("Other", 0, 0),
                ("", 907, 0),
                ("\u{6}", 32, 1),
                ("\u{7}", 32, 9),
            ] {
                for before in [false, true] {
                    for complete in [false, true] {
                        let record = native_defined_name(label, flags, scope, &definition);
                        let mut payload = record[4..].to_vec();
                        payload.extend([0; 6]);
                        payload.extend([1; 9]);
                        if !complete {
                            payload.pop();
                        }
                        let other = super::record(0x18, &payload);
                        let target = native_defined_name("Rate", 0, 0, &[]);
                        check_repeated_range_chain_with_globals(
                            if before {
                                vec![other, target]
                            } else {
                                vec![target, other]
                            },
                            &native_name_operand(0x43, if before { 2 } else { 1 }),
                            "Rate",
                            complete,
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn cell8_repeated_name_catalogs_accept_verified_memory_definition_effects() {
    let body = [native_reference(0, 0), native_reference(1, 0), vec![0x11]].concat();
    for class in [
        0x26, 0x27, 0x28, 0x29, 0x46, 0x47, 0x48, 0x49, 0x66, 0x67, 0x68, 0x69,
    ] {
        let mut definition = vec![class];
        if class & 0x1f != 9 {
            definition.extend([0xff; 4]);
        }
        definition.extend((body.len() as u16).to_le_bytes());
        definition.extend(&body);
        let extra = if class & 0x1f == 6 {
            [1u32.to_le_bytes().to_vec(), vec![0xff; 16]].concat()
        } else {
            vec![]
        };
        for (label, flags, scope) in [
            ("Other", 0, 0),
            ("", 907, 0),
            ("\u{6}", 32, 1),
            ("\u{7}", 32, 9),
        ] {
            for before in [false, true] {
                for valid in [false, true] {
                    let mut tokens = definition.clone();
                    if !valid {
                        *tokens.last_mut().unwrap() = 0x03;
                    }
                    let record = native_defined_name(label, flags, scope, &tokens);
                    let other =
                        super::record(0x18, &[record[4..].to_vec(), extra.clone()].concat());
                    let target = native_defined_name("Rate", 0, 0, &[]);
                    check_repeated_range_chain_with_globals(
                        if before {
                            vec![other, target]
                        } else {
                            vec![target, other]
                        },
                        &native_name_operand(0x43, if before { 2 } else { 1 }),
                        "Rate",
                        valid,
                    );
                }
            }
        }
    }
}

#[test]
fn cell8_repeated_memory_text_retains_caches_and_physical_citations() {
    let reference = |row, column| {
        let mut token = native_reference(row, column);
        token[0] = 0x24;
        token
    };
    let body = [reference(0, 0), reference(1, 1), vec![0x11]].concat();
    for class in [
        0x26, 0x27, 0x28, 0x29, 0x46, 0x47, 0x48, 0x49, 0x66, 0x67, 0x68, 0x69,
    ] {
        let mut tokens = vec![class];
        if class & 0x1f != 9 {
            tokens.extend([0xff; 4]);
        }
        tokens.extend((body.len() as u16).to_le_bytes());
        tokens.extend(&body);
        let extra = if class & 0x1f == 6 {
            [1u32.to_le_bytes().to_vec(), vec![0xff; 16]].concat()
        } else {
            vec![]
        };
        check_repeated_range_chain_with_extra(vec![], &tokens, &extra, "$A$1:$B$2", true);
        let tail = [extra, vec![0xff]].concat();
        check_repeated_range_chain_with_extra(vec![], &tokens, &tail, "$A$1:$B$2", false);
    }
}

#[test]
fn cell8_repeated_array_text_preserves_physical_source_and_repeat_chain() {
    let extra = hex::decode(
        "01000100000001000000000000f83f040100000000000000100700000000000000020200004122",
    )
    .unwrap();
    for class in [0x40, 0x60] {
        let tokens = [vec![class], vec![0; 7]].concat();
        check_repeated_range_chain_with_extra(
            vec![],
            &tokens,
            &extra,
            "{1.5,TRUE;#DIV/0!,\"A\"\"\"}",
            true,
        );
        check_repeated_range_chain_with_extra(
            vec![],
            &tokens,
            &[extra.clone(), vec![0xff]].concat(),
            "{1.5,TRUE;#DIV/0!,\"A\"\"\"}",
            false,
        );
    }
    for (tokens, expected) in [
        (hex::decode("17030000410042").unwrap(), "\"A\0B\""),
        (hex::decode("1c2b").unwrap(), "#GETTING_DATA"),
    ] {
        check_repeated_range_chain_with_extra(vec![], &tokens, &[], expected, false);
    }
}

#[test]
fn cell8_repeated_memory_n_text_preserves_payloads_caches_and_repeat_chain() {
    for class in [0x2e, 0x2f, 0x4e, 0x4f, 0x6e, 0x6f] {
        for word in [0u16, 0x1926, u16::MAX] {
            let tokens = [vec![class], word.to_le_bytes().to_vec(), vec![0x1e, 7, 0]].concat();
            check_repeated_range_chain_with_extra(vec![], &tokens, &[], "7", true);
            check_repeated_range_chain_with_extra(vec![], &tokens, &[0xff], "7", false);
        }
    }
}

#[test]
fn cell8_memory_n_group_text_does_not_assign_membership_to_repeated_destinations() {
    for class in [0x2e, 0x2f, 0x4e, 0x4f, 0x6e, 0x6f] {
        check_repeated_group_exclusions(vec![], &[class, 0xff, 0xff, 0x1e, 7, 0]);
    }
}
