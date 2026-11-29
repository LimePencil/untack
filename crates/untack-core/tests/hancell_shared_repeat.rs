use std::path::Path;
use untack_core::{
    extract,
    limits::Limits,
    model::{CellValue, FormulaKind, Workbook},
};

fn saved_workbook(file: &str) -> Workbook {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/hancell");
    extract::extract_path(directory.join(file), &Limits::default()).unwrap()
}

#[test]
fn hancell_shared_repeat_displays_the_requested_coordinate_and_keeps_the_saved_source_cache() {
    let workbook = saved_workbook("shared-references.cell");
    let sheet = workbook
        .sheets
        .iter()
        .find(|s| s.name == "Formula Context")
        .unwrap();
    let cell = |address: &str| sheet.cell(address.parse().unwrap()).unwrap();

    for (column, expressions, cached) in [
        ("C", ["ROW()", "ROW()", "ROW()"], 6.0),
        ("D", ["COLUMN()", "COLUMN()", "COLUMN()"], 4.0),
        ("E", ["A3", "A4", "A5"], 10.0),
        ("F", ["$A$2", "$A$2", "$A$2"], 10.0),
        ("G", ["$A3", "$A4", "$A5"], 10.0),
        ("H", ["A$2", "A$2", "A$2"], 10.0),
        ("I", ["SUM(A3:A5)", "SUM(A4:A6)", "SUM(A5:A7)"], 128.0),
    ] {
        let physical = cell(&format!("{column}6"));
        assert_eq!(physical.formula.as_ref().unwrap().kind, FormulaKind::Shared);
        for (i, expression) in expressions.iter().enumerate() {
            let address = format!("{column}{}", i + 7);
            let repeated = cell(&address);
            let formula = repeated.formula.as_ref().unwrap();
            assert_eq!(formula.kind, FormulaKind::Unknown);
            assert_eq!(formula.range, None);
            assert_eq!(formula.cache.value, Some(CellValue::Number(cached)));
            assert_eq!(repeated.binary_source, physical.binary_source);
            assert_eq!(
                formula.derived_expression_text(),
                Some(*expression),
                "{address}"
            );
            let derived = formula.derived_expression.as_ref().unwrap();
            assert_eq!(
                derived.provenance.method,
                "cell8_repeated_shared_a1_token_decode"
            );
            assert_eq!(
                derived.provenance.sources[0].range.start(),
                physical.address
            );
            assert_eq!(derived.provenance.sources.len(), 1);
        }
    }
}

#[test]
fn hancell_shared_followers_keep_distinct_physical_and_group_citations() {
    let edited = saved_workbook("shared-edited.cell");
    let sheet = edited
        .sheets
        .iter()
        .find(|s| s.name == "Formula Context")
        .unwrap();
    let follower = sheet.cell("E8".parse().unwrap()).unwrap();
    let repeated = sheet.cell("E9".parse().unwrap()).unwrap();
    assert_eq!(repeated.binary_source, follower.binary_source);
    let formula = repeated.formula.as_ref().unwrap();
    assert_eq!(formula.cache.value, Some(CellValue::Number(91.0)));
    assert_eq!(formula.derived_expression_text(), Some("A5"));
    let derived = formula.derived_expression.as_ref().unwrap();
    let citations = derived
        .provenance
        .sources
        .iter()
        .map(|source| source.range.to_string())
        .collect::<Vec<_>>();
    assert_eq!(citations, ["E8", "E6"]);

    let physical = saved_workbook("shared-physical.cell");
    let sheet = physical
        .sheets
        .iter()
        .find(|s| s.name == "Formula Context")
        .unwrap();
    for (row, cache) in [10.0, 27.0, 91.0, 201.0].into_iter().enumerate() {
        let cell = sheet
            .cell(format!("E{}", 6 + row).parse().unwrap())
            .unwrap();
        let formula = cell.formula.as_ref().unwrap();
        assert_eq!(formula.kind, FormulaKind::Shared);
        assert_eq!(formula.cache.value, Some(CellValue::Number(cache)));
        assert!(cell.derived.is_empty());
    }
}
