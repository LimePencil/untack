use std::path::Path;
use untack_core::{
    extract,
    limits::Limits,
    model::{CacheFreshness, CellValue, FormulaKind, Workbook},
};

fn formula_workbook(name: &str) -> Workbook {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    extract::extract_path(fixtures.join(name), &Limits::default()).unwrap()
}

#[test]
fn hancell_saved_function_aliases_keep_their_expression_and_independent_caches() {
    let sum = r#"SUMIFS(A2:A4,B2:B4,"East")"#;
    let min = r#"MINIFS(A2:A4,B2:B4,"East")"#;
    let native_sum = format!("_xlfn.{sum}");
    for (fixture, binary, expressions) in [
        ("function-alias-native.cell", true, [native_sum.as_str(); 2]),
        ("function-alias-ooxml.cell", false, [sum, min]),
        ("function-alias-biff8.xls", true, [native_sum.as_str(), min]),
    ] {
        let workbook = formula_workbook(fixture);
        let sheet = &workbook.sheets[0];
        assert_eq!(sheet.name, "Alias Check");
        let d2 = sheet.cell("D2".parse().unwrap()).unwrap();
        let d3 = sheet.cell("D3".parse().unwrap()).unwrap();
        let d2_formula = d2.formula.as_ref().unwrap();
        let d3_formula = d3.formula.as_ref().unwrap();
        for (formula, expression, cache) in [
            (d2_formula, expressions[0], CellValue::Number(12.0)),
            (
                d3_formula,
                expressions[1],
                CellValue::Error("#NAME?".into()),
            ),
        ] {
            if binary {
                assert!(formula.text.is_empty());
                assert_eq!(
                    formula.derived_expression_text(),
                    Some(expression),
                    "{fixture}"
                );
            } else {
                assert_eq!(formula.text, expression, "{fixture}");
            }
            assert_eq!(formula.cache.value.as_ref(), Some(&cache));
        }
        if fixture == "function-alias-native.cell" {
            assert_eq!(
                d2_formula.attributes["binary_tokens_hex"],
                d3_formula.attributes["binary_tokens_hex"]
            );
            assert_ne!(
                d2_formula.attributes["binary_cache_hex"],
                d3_formula.attributes["binary_cache_hex"]
            );
            assert_ne!(
                d2.binary_source.as_ref().unwrap().offset,
                d3.binary_source.as_ref().unwrap().offset
            );
            assert_eq!(workbook.defined_names[0].name, "_xlfn.SUMIFS");
            assert_eq!(workbook.defined_names[1].name, "MINIFS");
        }
    }
}

#[test]
fn hancell_binary_formulas_preserve_saved_sheet_span_order() {
    for fixture in ["formula-lab-native.cell", "formula-lab-biff8.xls"] {
        let workbook = formula_workbook(fixture);
        let report = workbook
            .sheets
            .iter()
            .find(|sheet| sheet.name == "Formula Lab")
            .unwrap();
        let cell = report.cell("D22".parse().unwrap()).unwrap();
        let formula = cell.formula.as_ref().unwrap();
        assert_eq!(
            formula.derived_expression_text(),
            Some("SUM('Inputs North:Inputs South'!A2)"),
            "{fixture}"
        );
        assert_eq!(formula.cache.value, Some(CellValue::Number(0.0)));
    }
}

#[test]
fn hancell_sheet_spans_keep_cell_and_area_references_in_saved_order() {
    let descending = "'West Team:East''s 한글'!";
    let ascending = "'East''s 한글:West Team'!";
    let cases = [
        ("A2", format!("SUM({descending}A1)"), 0.0),
        ("A3", format!("SUM({ascending}A1)"), 43.0),
        ("A4", format!("SUM({descending}$A$1:$B$2)"), 0.0),
        ("A5", format!("SUM({ascending}$A$1:$B$2)"), 110.0),
        ("A6", format!("MAX({descending}$A$1)"), 0.0),
        ("A7", "SUM('West Team'!$A$1:$B$2)".into(), 59.0),
        (
            "A8",
            format!("SUM({descending}A1)+SUM({ascending}A1)"),
            43.0,
        ),
    ];
    for fixture in ["spans-native.cell", "spans-biff8.xls"] {
        let workbook = formula_workbook(fixture);
        let report = &workbook.sheets[0];
        assert_eq!(report.name, "Report");
        for (address, expression, saved) in &cases {
            let cell = report.cell(address.parse().unwrap()).unwrap();
            let formula = cell.formula.as_ref().unwrap();
            assert_eq!(
                formula.derived_expression_text(),
                Some(expression.as_str()),
                "{fixture} {address}"
            );
            assert_eq!(formula.cache.value, Some(CellValue::Number(*saved)));
            assert_eq!(
                formula
                    .derived_expression
                    .as_ref()
                    .unwrap()
                    .provenance
                    .sources[0]
                    .range
                    .to_string(),
                *address
            );
        }
    }
}

#[test]
fn hancell_repeated_sheet_spans_keep_source_order_and_saved_coordinates() {
    let descending = "'West Team:East''s 한글'!";
    let ascending = "'East''s 한글:West Team'!";
    let repeated = [
        ('A', format!("SUM({descending}A1)+SUM({ascending}A1)"), 43.0),
        ('B', format!("SUM({descending}$A$1:$B$2)"), 0.0),
        (
            'C',
            format!("SUM({ascending}A1)+MAX({descending}$A$1)"),
            43.0,
        ),
        ('D', format!("IF(4>0,SUM({descending}A1),1)"), 0.0),
    ];
    for fixture in ["spans-repeat-rebuilt.cell", "spans-repeat-copied.cell"] {
        let workbook = formula_workbook(fixture);
        let sheet = &workbook.sheets[0];
        assert_eq!(sheet.name, "Report");
        let cell = |column: char, row| {
            sheet
                .cell(format!("{column}{row}").parse().unwrap())
                .unwrap()
        };
        for (column, text, cache) in &repeated {
            let source = cell(*column, 8);
            let formula = source.formula.as_ref().unwrap();
            for row in 9..=10 {
                let repeated = cell(*column, row);
                let observed = repeated.formula.as_ref().unwrap();
                assert_eq!(
                    observed.derived_expression_text(),
                    Some(text.as_str()),
                    "{fixture} {column}{row}"
                );
                assert_eq!(observed.cache.value, Some(CellValue::Number(*cache)));
                assert_eq!(observed.cache, formula.cache);
                assert_eq!(observed.attributes, formula.attributes);
                assert_eq!(repeated.binary_source, source.binary_source);
                let provenance = &observed.derived_expression.as_ref().unwrap().provenance;
                assert_eq!(provenance.method, "cell8_repeated_ordinary_a1_token_decode");
                assert_eq!(
                    provenance.sources[0].range.to_string(),
                    format!("{column}8")
                );
            }
        }
        if fixture == "spans-repeat-copied.cell" {
            let copied = cell('A', 12).formula.as_ref().unwrap();
            let expected = format!("SUM({descending}A4)+SUM({ascending}A4)");
            assert_eq!(copied.derived_expression_text(), Some(expected.as_str()));
            assert_eq!(copied.cache.value, Some(CellValue::Number(0.0)));
            assert_eq!(
                copied
                    .derived_expression
                    .as_ref()
                    .unwrap()
                    .provenance
                    .sources[0]
                    .range
                    .to_string(),
                "A12"
            );
        }
    }
}

#[test]
fn hancell_iferror_keeps_saved_tokens_and_cache_in_both_binary_formats() {
    for (name, tokens, string_record) in [
        (
            "formula-lab-native.cell",
            "1e01001e000006170700007265636f76657241e001",
            "0700007200650063006f00760065007200",
        ),
        (
            "formula-lab-biff8.xls",
            "1e01001e0000061707007265636f76657241e001",
            "0700017200650063006f00760065007200",
        ),
    ] {
        let workbook = formula_workbook(name);
        let sheet = workbook
            .sheets
            .iter()
            .find(|sheet| sheet.name == "Formula Lab")
            .unwrap();
        let cell = sheet.cell("D28".parse().unwrap()).unwrap();
        let formula = cell.formula.as_ref().unwrap();
        assert_eq!(formula.kind, FormulaKind::Normal);
        assert_eq!(
            formula.cache.value,
            Some(CellValue::String("recover".into()))
        );
        assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
        assert_eq!(formula.attributes["binary_cache_hex"], "000000000000ffff");
        assert_eq!(
            formula.attributes["binary_string_record_hex"],
            string_record
        );
        assert_eq!(formula.attributes["binary_tokens_hex"], tokens);
        assert!(
            cell.binary_source
                .as_ref()
                .unwrap()
                .raw_hex
                .ends_with(tokens)
        );
        assert_eq!(formula.text, "");
        assert_eq!(
            formula.derived_expression_text(),
            Some("IFERROR(1/0,\"recover\")"),
            "{name}: {:?}",
            formula.attributes.get("expression_decode_error")
        );
    }
}

#[test]
fn hancell_resaved_iferror_repeats_keep_the_saved_named_call_and_cache() {
    let expected = [
        ("D", "_xlfn.IFERROR($A6/$B6,ROW())", CellValue::Number(6.0)),
        ("E", "_xlfn.IFERROR(B2,ROW())", CellValue::Number(11.0)),
        (
            "F",
            "_xlfn.IFERROR(IF(A6>0,1/0,2),\"wait\")",
            CellValue::String("wait".into()),
        ),
        ("G", "_xlfn.IFERROR(SUM(B2:B3),0)", CellValue::Number(24.0)),
        ("H", "_xlfn.IFERROR(NA(),FALSE)", CellValue::Boolean(false)),
    ];
    for fixture in ["iferror-repeat-rebuilt.cell", "iferror-repeat-copied.cell"] {
        let workbook = formula_workbook(fixture);
        let sheet = &workbook.sheets[0];
        assert_eq!(sheet.name, "IFERROR Rows");
        for (column, display, cache) in &expected {
            let source_address = format!("{column}6");
            let source = sheet.cell(source_address.parse().unwrap()).unwrap();
            let source_formula = source.formula.as_ref().unwrap();
            assert_eq!(source_formula.derived_expression_text(), Some(*display));
            for row in 7..=9 {
                let address = format!("{column}{row}");
                let outer = sheet.cell(address.parse().unwrap()).unwrap();
                let formula = outer.formula.as_ref().unwrap();
                assert_eq!(
                    formula.derived_expression_text(),
                    Some(*display),
                    "{fixture} {address}"
                );
                assert_eq!(
                    formula.cache.value.as_ref(),
                    Some(cache),
                    "{fixture} {address}"
                );
                assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
                assert_eq!(
                    formula.attributes["binary_tokens_hex"],
                    source_formula.attributes["binary_tokens_hex"]
                );
                assert_eq!(outer.binary_source, source.binary_source);
                let cite = &formula
                    .derived_expression
                    .as_ref()
                    .unwrap()
                    .provenance
                    .sources[0];
                assert_eq!(cite.file_hash, workbook.source.sha256);
                assert_eq!(cite.range.to_string(), source_address);
            }
        }
        if fixture == "iferror-repeat-copied.cell" {
            let copied = sheet
                .cell("D12".parse().unwrap())
                .unwrap()
                .formula
                .as_ref()
                .unwrap();
            assert_eq!(
                copied.derived_expression_text(),
                Some("_xlfn.IFERROR($A10/$B10,ROW())")
            );
            assert_eq!(copied.cache.value, Some(CellValue::Number(12.0)));
        }
    }
}

#[test]
fn hancell_repeated_iferror_keeps_both_calls_inside_control_branches() {
    let workbook = formula_workbook("iferror-repeat-nested.cell");
    let sheet = &workbook.sheets[0];
    for (column, expected, cache) in [
        (
            'D',
            "IF(A6>0,_xlfn.IFERROR(1/0,\"yes\"),_xlfn.IFERROR(1/0,\"no\"))",
            CellValue::String("yes".into()),
        ),
        (
            'E',
            "_xlfn.IFERROR(_xlfn.IFERROR(1/0,1/0),7)",
            CellValue::Number(7.0),
        ),
        (
            'F',
            "CHOOSE(2,_xlfn.IFERROR(1/0,\"one\"),_xlfn.IFERROR(1/0,\"two\"))",
            CellValue::String("two".into()),
        ),
        (
            'G',
            "SUM(_xlfn.IFERROR(1/0,13),_xlfn.IFERROR(NA(),41))",
            CellValue::Number(54.0),
        ),
        (
            'H',
            "_xlfn.IFERROR(CHOOSE(2,_xlfn.IFERROR(1/0,8),NA()),ROW())",
            CellValue::Number(6.0),
        ),
    ] {
        for row in 7..=9 {
            let address = format!("{column}{row}");
            let formula = sheet
                .cell(address.parse().unwrap())
                .unwrap()
                .formula
                .as_ref()
                .unwrap();
            let projected = formula.derived_expression.as_ref().unwrap();
            assert_eq!(projected.value, expected, "{address}");
            assert_eq!(formula.cache.value.as_ref(), Some(&cache), "{address}");
            assert_eq!(
                formula.attributes["binary_tokens_hex"]
                    .matches("4203ff00")
                    .count(),
                2
            );
            assert_eq!(
                projected.provenance.sources[0].range.to_string(),
                format!("{column}6")
            );
        }
    }
}

#[test]
fn hancell_sort_resaves_cite_each_materialized_formula_row() {
    for (file, keys, start, repeated) in [
        (
            "iferror-repeat-unsorted.cell",
            [20, 8, 8, 8, 8, 10],
            6,
            true,
        ),
        (
            "iferror-repeat-sorted-ascending.cell",
            [8, 8, 8, 8, 10, 20],
            5,
            false,
        ),
        (
            "iferror-repeat-sorted-descending.cell",
            [20, 10, 8, 8, 8, 8],
            7,
            false,
        ),
    ] {
        let workbook = formula_workbook(file);
        let sheet = &workbook.sheets[0];
        assert_eq!(sheet.name, "IFERROR Rows");
        let cell = |column: char, row| {
            sheet
                .cell(format!("{column}{row}").parse().unwrap())
                .unwrap()
        };
        let mut physical_offsets = std::collections::BTreeSet::new();
        for (row, key) in (5..=10).zip(keys) {
            assert_eq!(
                cell('A', row).stored.value,
                Some(CellValue::Number(f64::from(key))),
                "{file} A{row}"
            );
            if !(start..start + 4).contains(&row) {
                assert!(sheet.cell(format!("D{row}").parse().unwrap()).is_none());
                continue;
            }
            let projected = cell('D', row);
            let formula = projected.formula.as_ref().unwrap();
            let expression = formula.derived_expression.as_ref().unwrap();
            assert_eq!(
                expression.value,
                format!("_xlfn.IFERROR($A{start}/$B{start},ROW())")
            );
            let physical_row = if repeated { start } else { row };
            assert_eq!(
                formula.cache.value,
                Some(CellValue::Number(f64::from(physical_row)))
            );
            assert_eq!(
                expression.provenance.sources[0].range.to_string(),
                format!("D{physical_row}")
            );
            assert_eq!(
                projected.derived.len(),
                usize::from(repeated && row != start)
            );
            physical_offsets.insert(projected.binary_source.as_ref().unwrap().offset);
        }
        assert_eq!(
            physical_offsets.len(),
            if repeated { 1 } else { 4 },
            "{file}"
        );
    }
}

#[test]
fn hancell_skips_repeats_that_name_a_previous_row() {
    let workbook = formula_workbook("formula-inactive-repeat.cell");
    assert_eq!(
        workbook.source.sha256.as_str(),
        "254b4538dd8211eb9f83f70023fd2bc772d63bff34b02cc74a3bcf0a2612b146"
    );
    let sheet = workbook
        .sheets
        .iter()
        .find(|sheet| sheet.name == "Formula Context")
        .unwrap();
    let cell = |address: &str| sheet.cell(address.parse().unwrap());
    assert_eq!(
        cell("C6").unwrap().formula.as_ref().unwrap().cache.value,
        Some(CellValue::Number(6.0))
    );
    for address in ["C7", "C8", "C9"] {
        assert!(cell(address).is_none(), "{address}");
    }
    assert_eq!(
        cell("A13").unwrap().stored.value,
        Some(CellValue::String("End of context block".into()))
    );
    let repeat = sheet
        .diagnostics
        .iter()
        .find(|item| item.code == "legacy_row_repeat_inactive_source")
        .unwrap();
    assert_eq!(repeat.part.as_deref(), Some("Workbook"));
    assert!(repeat.message.contains("Workbook byte 6667"));
    assert!(repeat.message.ends_with("raw_hex=02b008000500000008000000"));
}

#[test]
fn hancell_preserves_saved_formula_caches_after_row_repetition_copy_and_edit() {
    for (name, rows, repeat_source, repeat_end) in [
        ("formula-repeated.cell", &[6.0, 6.0, 6.0, 6.0][..], 6, 9),
        ("formula-copied.cell", &[6.0, 6.0, 6.0, 6.0, 10.0][..], 6, 9),
        ("formula-edited.cell", &[6.0, 1007.0, 8.0, 8.0][..], 8, 9),
        ("formula-chained.cell", &[6.0, 7.0, 7.0, 7.0][..], 7, 9),
    ] {
        let workbook = formula_workbook(name);
        let sheet = workbook
            .sheets
            .iter()
            .find(|sheet| sheet.name == "Formula Context")
            .unwrap();
        let cell = |address: &str| sheet.cell(address.parse().unwrap()).unwrap();
        for (index, value) in rows.iter().enumerate() {
            let address = format!("C{}", index + 6);
            let formula = cell(&address).formula.as_ref().unwrap();
            assert_eq!(
                formula.cache.value,
                Some(CellValue::Number(*value)),
                "{name}"
            );
            assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
        }

        let physical = cell(&format!("C{repeat_source}"));
        let physical_formula = physical.formula.as_ref().unwrap();
        for row in repeat_source + 1..=repeat_end {
            let repeated = cell(&format!("C{row}"));
            let formula = repeated.formula.as_ref().unwrap();
            assert_eq!(repeated.binary_source, physical.binary_source, "{name}");
            assert_eq!(
                formula.attributes["binary_tokens_hex"],
                physical_formula.attributes["binary_tokens_hex"]
            );
            assert_eq!(formula.derived_expression_text(), Some("ROW()"));
            let evidence = repeated.derived.last().unwrap();
            assert_eq!(evidence.value["source_row"], repeat_source);
            assert_eq!(evidence.value["last_row"], repeat_end);
            assert_eq!(
                evidence.provenance.sources[0].range.to_string(),
                format!("C{repeat_source}")
            );
        }

        if name == "formula-copied.cell" {
            for (address, expression, value) in [
                ("E10", "A4", 91.0),
                ("F10", "$A$2", 10.0),
                ("Q10", "'Lookup'!A4", 73.0),
            ] {
                let copy = cell(address);
                let formula = copy.formula.as_ref().unwrap();
                assert_eq!(formula.derived_expression_text(), Some(expression));
                assert_eq!(formula.cache.value, Some(CellValue::Number(value)));
                assert!(copy.derived.is_empty());
            }
        }
    }
}

#[test]
fn hancell_cross_workbook_range_and_sheet_copies_keep_their_saved_context() {
    let range_copy = formula_workbook("formula-transferred-range.cell");
    let target = range_copy
        .sheets
        .iter()
        .find(|sheet| sheet.name == "Transfer")
        .unwrap();
    for (address, text, value) in [
        ("C12", "ROW()", 12.0),
        ("E12", "A6", 116.0),
        ("F12", "$A$2", 112.0),
        ("Q12", "'[repeat-source.cell]Lookup'!A6", 0.0),
        ("R12", "'[repeat-source.cell]Korean Lookups'!$B$2", 111.0),
    ] {
        let cell = target.cell(address.parse().unwrap()).unwrap();
        let formula = cell.formula.as_ref().unwrap();
        assert_eq!(formula.derived_expression_text(), Some(text));
        assert_eq!(formula.cache.value, Some(CellValue::Number(value)));
        assert!(cell.derived.is_empty());
    }

    let sheet_copy = formula_workbook("formula-transferred-sheet.cell");
    let target = sheet_copy
        .sheets
        .iter()
        .find(|sheet| sheet.name == "Formula Context")
        .unwrap();
    let physical = target.cell("C6".parse().unwrap()).unwrap();
    for row in 7..=9 {
        let cell = target.cell(format!("C{row}").parse().unwrap()).unwrap();
        let formula = cell.formula.as_ref().unwrap();
        assert_eq!(formula.derived_expression_text(), Some("ROW()"));
        assert_eq!(formula.cache.value, Some(CellValue::Number(6.0)));
        assert_eq!(cell.binary_source, physical.binary_source);
        assert_eq!(
            cell.derived[0].provenance.sources[0].range.to_string(),
            "C6"
        );
    }

    for workbook in [range_copy, sheet_copy] {
        assert_eq!(workbook.external_references.len(), 1);
        assert_eq!(
            workbook.external_references[0].target.as_deref(),
            Some("repeat-source.cell")
        );
    }
}

#[test]
fn hancell_ooxml_sheet_copy_keeps_caches_written_before_reopen() {
    let workbook = formula_workbook("formula-transferred-sheet-ooxml.cell");
    let sheet = workbook
        .sheets
        .iter()
        .find(|sheet| sheet.name == "Formula Context")
        .unwrap();
    for row in 7..=9 {
        for (column, value) in [('O', 27.0), ('P', 10.0)] {
            let address = format!("{column}{row}");
            let formula = sheet
                .cell(address.parse().unwrap())
                .unwrap()
                .formula
                .as_ref()
                .unwrap();
            assert_eq!(formula.cache.value, Some(CellValue::Number(value)));
            assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
        }
    }
}

#[test]
fn hancell_long_repeat_chain_keeps_the_physical_cache_across_save_variants() {
    for (file, hash, origin, expected_sources, expected_cache) in [
        (
            "formula-long-chain-control.cell",
            "fee0d29f4272c97bed14cdc710c41df7df4079ecc81ea90db9e1877ff3b1c560",
            "C6",
            &["C6", "C1000"][..],
            6.0,
        ),
        (
            "formula-long-chain-native.cell",
            "f109ec87e4ce9c66e4d4ec77f340d8de3434f2fe16060f225225a08ed7e3c5c4",
            "C1000",
            &["C1000"][..],
            1000.0,
        ),
    ] {
        let workbook = formula_workbook(file);
        assert_eq!(workbook.source.sha256.as_str(), hash);
        let sheet = &workbook.sheets[0];
        let cell = |address: &str| sheet.cell(address.parse().unwrap()).unwrap();
        for (address, value) in [
            ("C999", 6.0),
            ("C1000", expected_cache),
            ("C1001", expected_cache),
            ("C2000", expected_cache),
            ("C4096", 4096.0),
        ] {
            let formula = cell(address).formula.as_ref().unwrap();
            assert_eq!(formula.cache.value, Some(CellValue::Number(value)));
            assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
        }
        let follower = cell("C2000");
        assert_eq!(follower.binary_source, cell(origin).binary_source);
        let chain: Vec<_> = follower
            .derived
            .iter()
            .map(|item| item.provenance.sources[0].range.to_string())
            .collect();
        assert_eq!(chain, expected_sources);
        assert_eq!(
            cell("G2000").formula.as_ref().unwrap().cache.value,
            Some(CellValue::String(format!("row-{expected_cache}")))
        );
    }
}

#[test]
fn hancell_repeated_formulas_keep_reference_flags_and_typed_saved_results() {
    let workbook = formula_workbook("formula-repeated.cell");
    let sheet = workbook
        .sheets
        .iter()
        .find(|sheet| sheet.name == "Formula Context")
        .unwrap();
    for (address, expression, cached) in [
        ("E7", Some("A2"), CellValue::Number(10.0)),
        ("F7", Some("$A$2"), CellValue::Number(10.0)),
        ("G7", Some("$A2"), CellValue::Number(10.0)),
        ("H7", Some("A$2"), CellValue::Number(10.0)),
        ("I7", Some("SUM(A2:A4)"), CellValue::Number(128.0)),
        ("Q7", Some("'Lookup'!A2"), CellValue::Number(51.0)),
        ("N7", Some("ISERROR(1/0)"), CellValue::Boolean(true)),
        (
            "U7",
            Some("\"row-\"&ROW()"),
            CellValue::String("row-6".into()),
        ),
        ("V7", Some("SUM({1,2;3,4})"), CellValue::Number(10.0)),
        ("S7", None, CellValue::Error("#NAME?".into())),
        ("T7", Some("_xlfn.IFERROR(1/0,7)"), CellValue::Number(7.0)),
    ] {
        let formula = sheet
            .cell(address.parse().unwrap())
            .unwrap()
            .formula
            .as_ref()
            .unwrap();
        assert_eq!(formula.derived_expression_text(), expression, "{address}");
        assert_eq!(formula.cache.value, Some(cached), "{address}");
    }
}

#[test]
fn hancell_preserves_deleted_sheet_coordinates_in_physical_and_repeated_formulas() {
    for (file, row) in [
        ("deleted-sheet-native.cell", 6),
        ("deleted-sheet-repeat.cell", 8),
    ] {
        let workbook = formula_workbook(file);
        let sheet = workbook
            .sheets
            .iter()
            .find(|sheet| sheet.name == "Report")
            .unwrap();
        let cell = |column: char, row| {
            sheet
                .cell(format!("{column}{row}").parse().unwrap())
                .unwrap()
        };
        for (column, expression, cache) in [
            ('C', Some("#REF!A2"), CellValue::Error("#REF!".into())),
            ('D', Some("#REF!$A$2"), CellValue::Error("#REF!".into())),
            (
                'E',
                Some("SUM(#REF!A2:B4)"),
                CellValue::Error("#REF!".into()),
            ),
            (
                'F',
                Some("SUM(#REF!$A$2:$B$4)"),
                CellValue::Error("#REF!".into()),
            ),
            ('I', Some("IFERROR(#REF!A2,7)"), CellValue::Number(7.0)),
            (
                'J',
                Some("IFERROR(SUM(#REF!A2:B4),8)"),
                CellValue::Number(8.0),
            ),
            ('K', Some("ISERROR(#REF!A2)"), CellValue::Boolean(true)),
            (
                'N',
                Some("SUM(#REF!$A2:B$4)"),
                CellValue::Error("#REF!".into()),
            ),
        ] {
            let item = cell(column, row);
            let formula = item.formula.as_ref().unwrap();
            assert_eq!(
                formula.derived_expression_text(),
                expression,
                "{file} {column}"
            );
            assert_eq!(formula.cache.value, Some(cache));
            assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
            if row == 8 {
                let physical = cell(column, 6);
                let physical_formula = physical.formula.as_ref().unwrap();
                let repetition = item.derived.last().unwrap();
                let projection = formula.derived_expression.as_ref().unwrap();
                assert_eq!(item.binary_source, physical.binary_source);
                assert_eq!(formula.attributes, physical_formula.attributes);
                assert_eq!(repetition.value["source_row"], 6);
                assert_eq!(repetition.value["last_row"], 9);
                assert_eq!(
                    repetition.provenance.sources[0].range.to_string(),
                    format!("{column}6")
                );
                assert_eq!(
                    projection.provenance.method,
                    "cell8_repeated_ordinary_a1_token_decode"
                );
                assert_eq!(projection.provenance.sources, repetition.provenance.sources);
            }
        }
    }
}

#[test]
fn hancell_retains_saved_caches_when_a_repeat_edit_detaches_a_row() {
    let workbook = formula_workbook("formula-cleared-repeat.cell");
    let sheet = workbook
        .sheets
        .iter()
        .find(|sheet| sheet.name == "Formula Context")
        .unwrap();
    let cell = |address: &str| sheet.cell(address.parse().unwrap());
    let physical = cell("C6").unwrap();
    let repeated = cell("C7").unwrap();
    let detached = cell("C9").unwrap();
    assert_eq!(repeated.binary_source, physical.binary_source);
    assert_ne!(detached.binary_source, physical.binary_source);
    assert!(cell("C8").is_none_or(|value| value.formula.is_none()));
    assert!(detached.derived.is_empty());
    let formula = detached.formula.as_ref().unwrap();
    assert_eq!(formula.derived_expression_text(), Some("ROW()"));
    assert_eq!(formula.cache.value, Some(CellValue::Number(6.0)));
    assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
    assert_eq!(
        cell("U9").unwrap().formula.as_ref().unwrap().cache.value,
        Some(CellValue::String("row-6".into()))
    );
}
