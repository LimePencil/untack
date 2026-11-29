use std::path::Path;
use untack_core::{
    export, extract,
    limits::Limits,
    model::{CacheFreshness, CellValue},
};

#[test]
fn redistributable_legacy_examples_keep_values_strings_and_inert_macro_expressions() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/legacy");
    for name in ["cell8.cell", "biff8.nxl", "continued-string.nxl"] {
        let workbook = extract::extract_path(directory.join(name), &Limits::default()).unwrap();
        assert_eq!(workbook.sheets.len(), 1);
        let sheet = &workbook.sheets[0];
        assert_eq!(sheet.name, "S");
        assert_eq!(sheet.cells.len(), 3);
        assert_eq!(sheet.cells[0].stored.value, Some(CellValue::Number(0.0)));
        let expected = if name == "continued-string.nxl" {
            CellValue::String("A가B".into())
        } else {
            CellValue::Number(5.0)
        };
        assert_eq!(
            sheet.cells[1].formula.as_ref().unwrap().cache.value,
            Some(expected)
        );
        let macro_formula = sheet.cells[2].formula.as_ref().unwrap();
        assert_eq!(
            macro_formula.derived_expression_text(),
            Some("WORKBOOK.PREV()")
        );
        assert!(macro_formula.text.is_empty());
        assert_eq!(macro_formula.cache.freshness, CacheFreshness::Unknown);
        assert_eq!(
            macro_formula.cache.value,
            Some(CellValue::Error("#N/A".into()))
        );
        let md = export::markdown(&workbook, None, &Limits::default()).unwrap();
        assert!(md.contains("#N/A"));
        assert!(!md.contains("WORKBOOK.PREV"));
    }
}
