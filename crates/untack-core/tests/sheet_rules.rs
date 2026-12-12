use std::io::{Cursor, Read, Write};
use untack_core::{
    extract::extract_bytes,
    limits::Limits,
    model::{CoverageStatus, Workbook},
};

fn package(rules: &str) -> Vec<u8> {
    let mut source = zip::ZipArchive::new(Cursor::new(include_bytes!(
        "../../../fixtures/synthetic/cell-semantics.cell"
    )))
    .unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..source.len() {
        let mut file = source.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        if name == "xl/worksheets/sheet1.xml" {
            bytes = format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><v>7</v></c></row></sheetData>{rules}</worksheet>"#).into_bytes();
        }
        output
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        output.write_all(&bytes).unwrap();
    }
    output.finish().unwrap().into_inner()
}

fn status(workbook: &Workbook, feature: &str) -> CoverageStatus {
    workbook
        .coverage
        .iter()
        .find(|item| item.feature == feature)
        .unwrap()
        .status
}

#[test]
fn validation_preserves_observed_flags_messages_list_quotes_and_empty_formulas() {
    let workbook = extract_bytes(package(
        r#"<dataValidations disablePrompts="1" xWindow="002" yWindow="3" count="2"><dataValidation type="list" errorStyle="warning" imeMode="hiragana" allowBlank="0" showDropDown="1" showInputMessage="false" showErrorMessage="true" errorTitle="Invalid" error="A&amp;B" promptTitle="Pick" prompt="_x0041_" sqref="A1 B2:C3"><formula1>"One,Two,Three"</formula1></dataValidation><dataValidation type="custom" sqref="D4"><formula1/><formula2/></dataValidation></dataValidations>"#,
    ), &Limits::default()).unwrap();
    let validations = workbook.sheets[0].data_validations.as_ref().unwrap();
    assert_eq!(validations.disable_prompts, Some(true));
    assert_eq!(validations.x_window, Some(2));
    assert_eq!(validations.attributes["xWindow"], "002");
    assert_eq!(validations.declared_count, Some(2));
    let first = &validations.rules[0];
    assert_eq!(first.validation_type.as_deref(), Some("list"));
    assert_eq!(first.error_style.as_deref(), Some("warning"));
    assert_eq!(first.ime_mode.as_deref(), Some("hiragana"));
    assert_eq!(first.allow_blank, Some(false));
    assert_eq!(first.show_drop_down, Some(true));
    assert_eq!(first.show_input_message, Some(false));
    assert_eq!(first.show_error_message, Some(true));
    assert_eq!(first.error.as_deref(), Some("A&B"));
    assert_eq!(first.prompt.as_deref(), Some("_x0041_"));
    assert_eq!(first.formula1.as_deref(), Some("\"One,Two,Three\""));
    assert_eq!(first.formula2, None);
    assert_eq!(validations.rules[1].formula1.as_deref(), Some(""));
    assert_eq!(validations.rules[1].formula2.as_deref(), Some(""));
    assert_eq!(validations.rules[1].allow_blank, None);
    assert_eq!(
        status(&workbook, "data_validation"),
        CoverageStatus::Extracted
    );
}

#[test]
fn metadata_and_text_limits_bound_rules_without_counting_covered_cells() {
    let bytes = package(
        r#"<dataValidations count="1"><dataValidation type="whole" sqref="A1:XFD1048576"><formula1>1</formula1></dataValidation></dataValidations>"#,
    );
    let mut limits = Limits {
        max_metadata_items: 0,
        ..Limits::default()
    };
    assert!(
        extract_bytes(bytes.clone(), &limits)
            .unwrap_err()
            .to_string()
            .contains("metadata items")
    );
    limits.max_metadata_items = 2;
    assert!(
        extract_bytes(bytes.clone(), &limits)
            .unwrap_err()
            .to_string()
            .contains("metadata items")
    );
    limits.max_metadata_items = 100;
    limits.max_cells = 1;
    assert_eq!(
        extract_bytes(bytes, &limits).unwrap().sheets[0].cells.len(),
        1
    );
    let bytes = package(&format!(
        "<dataValidations count=\"1\"><dataValidation sqref=\"A1\"><formula1>{}</formula1></dataValidation></dataValidations>",
        "x".repeat(2048)
    ));
    limits.max_string_bytes = 1024;
    let error = extract_bytes(bytes, &limits).unwrap_err().to_string();
    assert!(
        error.contains("string bytes") || error.contains("XML text bytes"),
        "{error}"
    );
    limits.max_string_bytes = 8 * 1024 * 1024;
    limits.max_decoded_text_bytes = 3000;
    extract_bytes(package(""), &limits).unwrap();
    let bytes = package(&format!(
        "<dataValidations><dataValidation sqref=\"A1\"><formula1>{}</formula1></dataValidation></dataValidations>",
        "x".repeat(4096)
    ));
    let error = extract_bytes(bytes, &limits).unwrap_err().to_string();
    assert!(error.contains("decoded model text bytes"), "{error}");
}

#[test]
fn absent_metadata_is_backwards_compatible() {
    let workbook = extract_bytes(package(""), &Limits::default()).unwrap();
    let json = serde_json::to_value(&workbook).unwrap();
    assert!(json["sheets"][0].get("conditional_formattings").is_none());
    assert!(json["sheets"][0].get("data_validations").is_none());
    assert!(json["styles"].get("differential_formats").is_none());
    assert_eq!(serde_json::from_value::<Workbook>(json).unwrap(), workbook);
}

const X14_NS: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const XM_NS: &str = "http://schemas.microsoft.com/office/excel/2006/main";

fn extension_body(payload: &str) -> String {
    format!(
        r#"<extLst><ext uri="{{78C0D931-6437-407d-A8EE-F0AAD7539E65}}" xmlns:x14="{X14_NS}" xmlns:xm="{XM_NS}">{payload}</ext></extLst>"#
    )
}

#[test]
fn x14_validation_uses_nested_xm_formulas_and_ranges_without_inventing_defaults() {
    let extra = extension_body(
        r#"<x14:dataValidations disablePrompts="0" xWindow="0012" yWindow="34" count="2"><x14:dataValidation type="list" allowBlank="1" showDropDown="0" showInputMessage="1" showErrorMessage="1" promptTitle="Pick" error="Invalid"><x14:formula1><xm:f>Sheet2!$A$1:$A$3</xm:f></x14:formula1><xm:sqref>A1 C2:C3</xm:sqref></x14:dataValidation><x14:dataValidation type="custom"><x14:formula1><xm:f/></x14:formula1><x14:formula2><xm:f>#REF!</xm:f></x14:formula2><xm:sqref>#REF! XFE1</xm:sqref></x14:dataValidation></x14:dataValidations>"#,
    );
    let book = extract_bytes(package(&extra), &Limits::default()).unwrap();
    let extension = &book.sheets[0].data_validation_extensions[0];
    assert_eq!(extension.source_namespace, X14_NS);
    let container = &extension.validations;
    assert_eq!(container.disable_prompts, Some(false));
    assert_eq!(container.x_window, Some(12));
    assert_eq!(container.attributes["xWindow"], "0012");
    assert_eq!(container.declared_count, Some(2));
    assert_eq!(
        container.rules[0].formula1.as_deref(),
        Some("Sheet2!$A$1:$A$3")
    );
    assert_eq!(container.rules[0].formula2, None);
    assert_eq!(
        container.rules[0].references.ranges,
        ["A1".parse().unwrap(), "C2:C3".parse().unwrap()]
    );
    assert_eq!(container.rules[0].allow_blank, Some(true));
    assert_eq!(container.rules[0].show_drop_down, Some(false));
    assert_eq!(container.rules[0].prompt_title.as_deref(), Some("Pick"));
    assert_eq!(container.rules[1].formula1.as_deref(), Some(""));
    assert_eq!(container.rules[1].formula2.as_deref(), Some("#REF!"));
    assert_eq!(
        container.rules[1].references.invalid_references,
        ["#REF!", "XFE1"]
    );
    assert_eq!(container.rules[1].allow_blank, None);
    assert!(book.sheets[0].data_validations.is_none());
    assert_eq!(
        status(&book, "data_validation_extensions"),
        CoverageStatus::Extracted
    );
    assert_eq!(
        untack_core::model::sheet_rule_counts(&book.sheets[0]).logical_validation_rules,
        Some(2)
    );
}
