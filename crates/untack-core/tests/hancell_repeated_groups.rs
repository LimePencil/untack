use std::path::Path;
use untack_core::{
    extract,
    limits::Limits,
    model::{CellValue, CoverageStatus, FormulaKind},
};

#[test]
fn hancell_saved_repetitions_cover_only_array_and_data_table_destinations_in_range() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    for (file, hash, kind, range, columns, source_row, end_row, values) in [
        (
            "array-vertical-outside.cell",
            "4f2ebaeb1409e157e4f1514d80ad8d2b3daf94b47ee2c25ae7adb7ecb3461ce8",
            FormulaKind::Array,
            "C6:C8",
            "C",
            6,
            8,
            &[1.0][..],
        ),
        (
            "table-outside.cell",
            "8903b7c01a5ec9660d432dacd03573efb6a2c9174add8bf367e94fb0df29f9c2",
            FormulaKind::DataTable,
            "E21:F22",
            "EF",
            21,
            22,
            &[42.0, 43.0][..],
        ),
    ] {
        let workbook = extract::extract_path(fixtures.join(file), &Limits::default()).unwrap();
        assert_eq!(workbook.source.sha256.as_str(), hash);
        if kind == FormulaKind::DataTable {
            let coverage = |feature| {
                workbook
                    .coverage
                    .iter()
                    .find(|item| item.feature == feature)
                    .unwrap()
            };
            assert!(
                coverage("data_tables")
                    .detail
                    .as_ref()
                    .unwrap()
                    .starts_with("2 physical saved-result cells and 2 repeated members linked to 1 TABLE records")
            );
            assert!(
                coverage("formula_metadata")
                    .detail
                    .as_ref()
                    .unwrap()
                    .starts_with("1 shared/array/data-table source records decoded")
            );
        }
        let sheet = &workbook.sheets[0];
        for (column, value) in columns.chars().zip(values) {
            let cell = |row| {
                let address = format!("{column}{row}").parse().unwrap();
                sheet
                    .cells
                    .iter()
                    .find(|cell| cell.address == address)
                    .unwrap()
            };
            let source = cell(source_row);
            let original = source.formula.as_ref().unwrap();
            assert_eq!(original.kind, kind, "{file}");
            assert_eq!(original.range.unwrap().to_string(), range);
            assert_eq!(original.cache.value, Some(CellValue::Number(*value)));
            for row in source_row + 1..=end_row + 1 {
                let destination = cell(row);
                let repeated = destination.formula.as_ref().unwrap();
                assert_eq!(destination.binary_source, source.binary_source);
                assert_eq!(repeated.cache, original.cache);
                assert_eq!(
                    repeated.attributes["binary_tokens_hex"],
                    original.attributes["binary_tokens_hex"]
                );
                assert_eq!(destination.derived[0].kind, "binary_row_repetition");
                assert_eq!(destination.derived[0].value["source_row"], source_row);
                assert_eq!(destination.derived[0].value["last_row"], end_row + 1);
                let expression = if kind == FormulaKind::Array {
                    Some("ROW($F1:$H1)")
                } else {
                    None
                };
                assert_eq!(repeated.derived_expression_text(), expression);
                assert_eq!(
                    repeated.attributes["binary_repeat_source_formula_range"],
                    range
                );
                if row <= end_row {
                    assert_eq!(repeated.kind, kind, "{file} {column}{row}");
                    assert_eq!(repeated.reference, original.reference);
                    assert_eq!(repeated.range, original.range);
                } else {
                    assert_eq!(repeated.kind, FormulaKind::Unknown, "{file} {column}{row}");
                    assert_eq!(repeated.reference, None);
                    assert_eq!(repeated.range, None);
                }
            }
        }
    }
}

#[test]
fn hancell_array_members_can_be_overwritten_by_physical_formulas_and_values() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    for (name, number, repeated) in [
        ("array-edit-physical.cell", 100.0, false),
        ("array-edit-repeated.cell", 100.5, true),
    ] {
        let workbook = extract::extract_path(fixtures.join(name), &Limits::default()).unwrap();
        let sheet = &workbook.sheets[0];
        let cell = |address: &str| sheet.cell(address.parse().unwrap()).unwrap();
        let replaced = cell("C7");
        assert!(replaced.derived.is_empty());
        if repeated {
            assert_eq!(replaced.formula, None);
            assert_eq!(replaced.stored.value, Some(CellValue::Number(number)));
        } else {
            let replacement = replaced.formula.as_ref().unwrap();
            assert_eq!(replacement.kind, FormulaKind::Normal);
            assert_eq!(replacement.cache.value, Some(CellValue::Number(number)));
            assert_eq!(replacement.range, None);
        }
        for (address, value) in [("C6", 4.0), ("C8", 8.0)] {
            let formula = cell(address).formula.as_ref().unwrap();
            assert_eq!(formula.kind, FormulaKind::Array);
            assert_eq!(formula.range.unwrap().to_string(), "C6:C8");
            assert_eq!(formula.cache.value, Some(CellValue::Number(value)));
        }
        if repeated {
            let c9 = cell("C9");
            assert_eq!(c9.binary_source, cell("C8").binary_source);
            assert_eq!(c9.formula.as_ref().unwrap().kind, FormulaKind::Unknown);
        }
        assert!(
            sheet
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "legacy_array_member_overridden")
        );
    }
}

#[test]
fn hancell_array_anchor_replacements_keep_unlinked_followers_and_saved_caches() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    for (name, repeated) in [
        ("array-anchor-formula.cell", false),
        ("array-anchor-value.cell", true),
    ] {
        let workbook = extract::extract_path(fixtures.join(name), &Limits::default()).unwrap();
        let sheet = &workbook.sheets[0];
        let cell = |address: &str| sheet.cell(address.parse().unwrap()).unwrap();
        let replacement = cell("C6");
        if repeated {
            assert_eq!(replacement.formula, None);
            assert_eq!(replacement.stored.value, Some(CellValue::Number(100.5)));
        } else {
            let formula = replacement.formula.as_ref().unwrap();
            assert_eq!(formula.kind, FormulaKind::Normal);
            assert_eq!(formula.derived_expression_text(), Some("100"));
        }
        let end = if repeated { 9 } else { 8 };
        for row in 7..=end {
            let stored = cell(&format!("C{row}"));
            let formula = stored.formula.as_ref().unwrap();
            let value = if repeated || row == 7 { 6.0 } else { 8.0 };
            assert_eq!(formula.cache.value, Some(CellValue::Number(value)));
            assert_eq!(formula.kind, FormulaKind::Unknown);
            assert_eq!(formula.range, None);
            assert_eq!(formula.attributes["binary_unlinked_group_anchor"], "C6");
            assert_eq!(formula.derived_expression_text(), None);
            if repeated {
                assert_eq!(stored.binary_source, cell("C7").binary_source);
            }
        }
        assert!(
            sheet
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "legacy_array_header_missing")
        );
    }
}

#[test]
fn hancell_data_tables_retain_explicit_formula_and_value_edits() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    for (name, value, formula_edit) in [
        ("table-edit-formula.cell", 965.0, true),
        ("table-edit-value.cell", 999.0, false),
    ] {
        let workbook = extract::extract_path(fixtures.join(name), &Limits::default()).unwrap();
        let sheet = &workbook.sheets[0];
        let cell = |address: &str| sheet.cell(address.parse().unwrap()).unwrap();
        let replacement = cell("E22");
        if formula_edit {
            let formula = replacement.formula.as_ref().unwrap();
            assert_eq!(formula.kind, FormulaKind::Normal);
            assert_eq!(formula.cache.value, Some(CellValue::Number(value)));
        } else {
            assert_eq!(replacement.formula, None);
            assert_eq!(replacement.stored.value, Some(CellValue::Number(value)));
        }
        for (address, amount) in [("E21", 42.0), ("F21", 43.0), ("F22", 53.0)] {
            let formula = cell(address).formula.as_ref().unwrap();
            assert_eq!(formula.kind, FormulaKind::DataTable);
            assert_eq!(formula.range.unwrap().to_string(), "E21:F22");
            assert_eq!(formula.cache.value, Some(CellValue::Number(amount)));
        }
        assert!(
            sheet
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "legacy_data_table_member_overridden")
        );
    }
}

#[test]
fn hancell_table_anchor_edit_retains_unlinked_table_results() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    for (name, expected, formula_edit) in [
        ("table-anchor-value.cell", 888.0, false),
        ("table-anchor-formula.cell", 942.0, true),
    ] {
        let workbook = extract::extract_path(fixtures.join(name), &Limits::default()).unwrap();
        let sheet = &workbook.sheets[0];
        let cell = |address: &str| sheet.cell(address.parse().unwrap()).unwrap();
        let replacement = cell("E21");
        if formula_edit {
            let formula = replacement.formula.as_ref().unwrap();
            assert_eq!(formula.kind, FormulaKind::Normal);
            assert_eq!(formula.cache.value, Some(CellValue::Number(expected)));
        } else {
            assert_eq!(replacement.formula, None);
            assert_eq!(replacement.stored.value, Some(CellValue::Number(expected)));
        }
        for (address, value) in [("F21", 43.0), ("E22", 52.0), ("F22", 53.0)] {
            let formula = cell(address).formula.as_ref().unwrap();
            assert_eq!(formula.kind, FormulaKind::Unknown);
            assert_eq!(formula.range, None);
            assert_eq!(formula.attributes["binary_unlinked_table_anchor"], "E21");
            assert_eq!(formula.cache.value, Some(CellValue::Number(value)));
            assert_eq!(formula.derived_expression_text(), None);
        }
        assert!(
            sheet
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "legacy_data_table_header_missing")
        );
    }
}

#[test]
fn hancell_repeated_array_text_keeps_the_group_anchor_at_each_member() {
    let file =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell/array-expressions.cell");
    let workbook = extract::extract_path(file, &Limits::default()).unwrap();
    let coverage = |feature| {
        workbook
            .coverage
            .iter()
            .find(|item| item.feature == feature)
            .unwrap()
    };
    let arrays = coverage("array_formulas");
    assert_eq!(arrays.status, CoverageStatus::Extracted);
    assert!(
        arrays.detail.as_ref().unwrap().starts_with(
            "6 physical formula cells and 12 repeated members linked to source groups; 18 derived expressions reconstructed"
        )
    );
    assert!(
        coverage("formula_metadata")
            .detail
            .as_ref()
            .unwrap()
            .starts_with("6 shared/array/data-table source records decoded")
    );
    let sheet = &workbook.sheets[0];
    for (column, text, value) in [
        ("C", "$F$2:$F$4*2", 4.0),
        ("D", "SUM($F$2:$F$4)", 9.0),
        ("E", "$F$2+$G$2", 7.0),
    ] {
        for first in [6, 14] {
            let source = format!("{column}{first}");
            for row in first + 1..=first + 2 {
                let address = format!("{column}{row}");
                let cell = sheet.cell(address.parse().unwrap()).unwrap();
                let formula = cell.formula.as_ref().unwrap();
                assert_eq!(formula.kind, FormulaKind::Array);
                assert_eq!(formula.cache.value, Some(CellValue::Number(value)));
                assert_eq!(formula.derived_expression_text(), Some(text), "{address}");
                let evidence = formula.derived_expression.as_ref().unwrap();
                assert_eq!(
                    evidence.provenance.method,
                    "cell8_repeated_array_token_decode"
                );
                assert_eq!(evidence.provenance.sources[0].range.to_string(), source);
            }
        }
        let outside = sheet.cell(format!("{column}9").parse().unwrap()).unwrap();
        let formula = outside.formula.as_ref().unwrap();
        assert_eq!(formula.kind, FormulaKind::Unknown);
        assert_eq!(formula.range, None);
        assert_eq!(formula.derived_expression_text(), Some(text));
    }
}

#[test]
fn hancell_array_text_and_typed_caches_survive_copy_without_assigning_outside_membership() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/hancell/array-typed-results.cell");
    let workbook = extract::extract_path(file, &Limits::default()).unwrap();
    assert_eq!(
        workbook.source.sha256.as_str(),
        "70af82c07c88137cae324be61588db62de7ad9ed46b127d6f178432e643d8a82"
    );
    let sheet = &workbook.sheets[0];
    for (column, expression, expected) in [
        ("C", "1/$G$2:$G$4", CellValue::Error("#DIV/0!".into())),
        ("D", "$F$2:$F$4>1", CellValue::Boolean(false)),
        (
            "E",
            r#"IF($F$2:$F$4>1,"Accept","Hold")"#,
            CellValue::String("Hold".into()),
        ),
    ] {
        for (first, last) in [(6, 9), (14, 16)] {
            let source_address = format!("{column}{first}");
            let source = sheet.cell(source_address.parse().unwrap()).unwrap();
            let original = source.formula.as_ref().unwrap();
            assert_eq!(original.cache.value.as_ref(), Some(&expected));
            for row in first + 1..=last {
                let dest = sheet
                    .cell(format!("{column}{row}").parse().unwrap())
                    .unwrap();
                let repeated = dest.formula.as_ref().unwrap();
                assert_eq!(dest.binary_source, source.binary_source);
                assert_eq!(repeated.cache, original.cache);
                assert_eq!(
                    repeated.attributes["binary_tokens_hex"],
                    original.attributes["binary_tokens_hex"]
                );
                assert_eq!(repeated.derived_expression_text(), Some(expression));
                let evidence = repeated.derived_expression.as_ref().unwrap();
                assert_eq!(
                    evidence.provenance.sources[0].range.to_string(),
                    source_address
                );
                if row == 9 {
                    assert_eq!(repeated.kind, FormulaKind::Unknown);
                    assert_eq!(repeated.range, None);
                } else {
                    assert_eq!(repeated.kind, FormulaKind::Array);
                    assert_eq!(repeated.range, original.range);
                }
            }
        }
    }
}

#[test]
fn hancell_saved_sparse_arrays_keep_anchors_literals_and_missing_cells_distinct() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    for (fixture, hash, literal) in [
        (
            "array-sparse-saved.cell",
            "e908f99c41a5928c72c4285bcd030567d12f55c423dda4454cef6fb7a9b154da",
            None,
        ),
        (
            "array-sparse-literal.cell",
            "eafb5b76819a8394d0a2cfb7326a5206b36d0120213f6bec7915ee05d0047007",
            Some(99.0),
        ),
    ] {
        let workbook = extract::extract_path(fixtures.join(fixture), &Limits::default()).unwrap();
        assert_eq!(workbook.source.sha256.as_str(), hash);
        let sheet = &workbook.sheets[0];
        for (column, expression, cache) in [
            ("C", "1/$G$2:$G$4", CellValue::Error("#DIV/0!".into())),
            ("D", "$F$2:$F$4>1", CellValue::Boolean(false)),
            (
                "E",
                r#"IF($F$2:$F$4>1,"Accept","Hold")"#,
                CellValue::String("Hold".into()),
            ),
        ] {
            for first in [6, 14] {
                let last = first + 2;
                let range = format!("{column}{first}:{column}{last}");
                let cell = |row| sheet.cell(format!("{column}{row}").parse().unwrap());
                let anchor = cell(first).unwrap();
                let formula = anchor.formula.as_ref().unwrap();
                assert_eq!(formula.kind, FormulaKind::Array);
                assert_eq!(formula.range.unwrap().to_string(), range);
                assert_eq!(formula.derived_expression_text(), Some(expression));
                assert_eq!(formula.cache.value.as_ref(), Some(&cache));
                assert!(anchor.binary_source.is_some());
                let replacement = literal.filter(|_| column == "C" && first == 6);
                for row in first + 1..=last {
                    if row == 7
                        && let Some(value) = replacement
                    {
                        let saved = cell(row).unwrap();
                        assert_eq!(saved.stored.value, Some(CellValue::Number(value)));
                        assert!(saved.formula.is_none());
                    } else {
                        assert!(cell(row).is_none(), "{fixture}: {column}{row}");
                    }
                }
                let missing = if replacement.is_some() { 1 } else { 2 };
                assert!(sheet.diagnostics.iter().any(|diagnostic| {
                    diagnostic.code == "legacy_array_saved_members_missing"
                        && diagnostic.message
                            == format!(
                                "Array formula {range} has no saved cell at {missing} of its 3 positions"
                            )
                }));
            }
        }
    }
}

#[test]
fn hancell_one_input_tables_preserve_the_input_axis_and_results() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    for (file, range, input, address, results) in [
        (
            "table-row-native.cell",
            "E21:F21",
            "binary_table_row_input",
            "J1",
            [("E21", 10.0), ("F21", 15.0)],
        ),
        (
            "table-column-native.cell",
            "E21:E22",
            "binary_table_column_input",
            "J2",
            [("E21", 28.0), ("E22", 35.0)],
        ),
    ] {
        let workbook = extract::extract_path(fixtures.join(file), &Limits::default()).unwrap();
        let sheet = &workbook.sheets[0];
        let cell = |name: &str| sheet.cell(name.parse().unwrap()).unwrap();
        let anchor = cell("E21").formula.as_ref().unwrap();
        assert_eq!(anchor.attributes[input], address);
        assert_eq!(anchor.attributes["binary_table_two_variable"], "false");
        for (cell_address, value) in results {
            let formula = cell(cell_address).formula.as_ref().unwrap();
            assert_eq!(formula.kind, FormulaKind::DataTable);
            assert_eq!(formula.range.unwrap().to_string(), range);
            assert_eq!(formula.cache.value, Some(CellValue::Number(value)));
        }
    }
}
