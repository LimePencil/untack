use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use untack_core::{
    address::MAX_COLUMNS,
    extract::{self, DelimitedFormat, extract_delimited_bytes},
    limits::Limits,
    model::{
        CellStorageType, CellValue, DetectedFormat, ExtractionStatus, RawValue, SheetVisibility,
        Workbook,
    },
    package::PackageError,
    spreadsheet::{self, OpenOptions, Selection},
};

fn csv(input: &str) -> Workbook {
    extract_delimited_bytes(
        input.as_bytes().to_vec(),
        &Limits::default(),
        DelimitedFormat::Csv,
    )
    .unwrap()
}

#[test]
fn csv_preserves_literal_values_and_logical_coordinates_with_the_original_hash() {
    let input = "\u{feff}id,도시,note\r\n001,\"서울, 한국\",\"line1\r\nline2 \"\"가\"\"\"\n=1+1,TRUE, 42 \r+0002,007";
    let book = csv(input);
    assert!(extract::extract_bytes(input.as_bytes().to_vec(), &Limits::default()).is_err());
    assert_eq!(
        book.source.sha256.as_str(),
        hex::encode(Sha256::digest(input.as_bytes()))
    );
    assert_eq!(book.source.size_bytes, input.len() as u64);
    assert!(book.source.file_name.is_none());
    assert_eq!(book.format, DetectedFormat::Csv);
    assert_eq!(
        book.extraction_status,
        ExtractionStatus::CompleteForSupportedScope
    );
    assert_eq!(book.sheets.len(), 1);
    let sheet = &book.sheets[0];
    assert_eq!(sheet.id, "csv:1");
    assert_eq!(sheet.name, "CSV");
    assert_eq!(sheet.visibility, SheetVisibility::Visible);
    assert_eq!(sheet.observed_bounds.unwrap().to_string(), "A1:C4");
    assert_eq!(sheet.cells.len(), 11);
    for (address, expected) in [
        ("A1", "id"),
        ("B1", "도시"),
        ("A2", "001"),
        ("B2", "서울, 한국"),
        ("C2", "line1\r\nline2 \"가\""),
        ("A3", "=1+1"),
        ("B3", "TRUE"),
        ("C3", " 42 "),
        ("A4", "+0002"),
        ("B4", "007"),
    ] {
        let cell = sheet.cell(address.parse().unwrap()).unwrap();
        assert_eq!(cell.stored.storage_type, CellStorageType::String);
        assert_eq!(cell.stored.raw_value.as_text(), Some(expected));
        assert_eq!(cell.stored.value, Some(CellValue::String(expected.into())));
        assert!(cell.formula.is_none());
    }
    let restored: Workbook = serde_json::from_slice(&serde_json::to_vec(&book).unwrap()).unwrap();
    assert_eq!(book, restored);
}

#[test]
fn records_distinguish_explicit_empty_fields_missing_fields_and_final_newlines() {
    for input in ["", "\u{feff}"] {
        let book = csv(input);
        assert!(book.sheets[0].cells.is_empty());
        assert!(book.sheets[0].observed_bounds.is_none());
    }
    let book = csv(",,\r\n\n\"\",a\rshort\nend,");
    let sheet = &book.sheets[0];
    assert_eq!(sheet.cells.len(), 9);
    for address in ["A1", "B1", "C1", "A2", "A3", "B5"] {
        let cell = sheet.cell(address.parse().unwrap()).unwrap();
        assert_eq!(cell.stored.raw_value, RawValue::Empty);
        assert_eq!(cell.stored.value, Some(CellValue::String(String::new())));
    }
    for address in ["B2", "C3", "B4", "C5", "A6"] {
        assert!(sheet.cell(address.parse().unwrap()).is_none());
    }
    assert_eq!(csv("ok\n").sheets[0].cells.len(), 1);
}

#[test]
fn reject_invalid_text_and_ambiguous_quote_syntax_even_in_later_rows() {
    for invalid in [
        b"x,\xff".as_slice(),
        b"one\n\"abc\0\"",
        b"\"bad",
        b"x\"y",
        b"a,\"x\" ",
        b"\"ok\"\r\n\"bad\"tail",
        b"\"\"\"",
    ] {
        assert!(matches!(
            extract_delimited_bytes(invalid.to_vec(), &Limits::default(), DelimitedFormat::Csv),
            Err(PackageError::MalformedPackage(_))
        ));
    }
}

#[test]
fn budgets_cover_the_original_input_each_decoded_copy_and_every_field() {
    let input = format!("\"{}\",", "\"\"".repeat(48));
    let limits = Limits {
        max_input_bytes: input.len() as u64,
        max_part_bytes: input.len() as u64,
        max_sheets: 1,
        max_cells: 2,
        max_string_bytes: 48,
        ..Limits::default()
    };
    let parse = |limits: &Limits| {
        extract_delimited_bytes(input.as_bytes().to_vec(), limits, DelimitedFormat::Csv)
    };
    assert_eq!(
        parse(&limits).unwrap().sheets[0].cells[0].stored.raw_value,
        RawValue::Text("\"".repeat(48))
    );
    for (name, ceiling, resource) in [
        ("max_input_bytes", limits.max_input_bytes - 1, "input bytes"),
        ("max_part_bytes", limits.max_part_bytes - 1, "part bytes"),
        ("max_sheets", 0, "sheets"),
        ("max_cells", 1, "cells"),
        ("max_metadata_items", 0, "metadata items"),
        ("max_string_bytes", 47, "individual string bytes"),
        ("max_decoded_text_bytes", 95, "decoded model text bytes"),
        ("max_processing_millis", 0, "processing milliseconds"),
    ] {
        let mut options = serde_json::to_value(&limits).unwrap();
        options[name] = json!(ceiling);
        let tightened = serde_json::from_value(options).unwrap();
        let PackageError::Limit(error) = parse(&tightened).unwrap_err() else {
            panic!("missing {resource} limit");
        };
        assert_eq!(error.resource, resource);
    }
    let too_wide = vec![b','; MAX_COLUMNS as usize];
    assert!(extract_delimited_bytes(too_wide, &Limits::default(), DelimitedFormat::Csv).is_err());
}

#[test]
fn compact_tsv_selects_the_only_sheet_without_changing_its_identity() {
    let input = "name\tvalue\n\"x\ty\"\tA,B\n\t";
    for (indices, selected) in [
        (None, true),
        (Some(vec![7, 0, 0]), true),
        (Some(vec![]), false),
        (Some(vec![1]), false),
    ] {
        let limits = Limits {
            max_cells: if selected { 6 } else { 0 },
            ..Limits::default()
        };
        let options = OpenOptions {
            sheet_indices: indices,
            ..OpenOptions::default()
        };
        let snapshot = spreadsheet::extract_delimited_bytes_with_options(
            input.as_bytes().to_vec(),
            &limits,
            DelimitedFormat::Tsv,
            options,
        )
        .unwrap();
        let projection: Value = serde_json::from_slice(
            &snapshot
                .bounded_json(Selection::default(), &limits)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(projection["format"], "tsv");
        assert_eq!(
            projection["file_hash"],
            hex::encode(Sha256::digest(input.as_bytes()))
        );
        assert_eq!(projection["sheet_count"], 1);
        let sheet = &projection["sheets"][0];
        assert_eq!(sheet["id"], "tsv:1");
        if selected {
            assert_eq!(sheet["cells"][2], json!([2, 1, "x\ty"]));
            assert_eq!(sheet["cells"][3], json!([2, 2, "A,B"]));
            assert_eq!(sheet["cells"][5], json!([3, 2, ""]));
        } else {
            assert_eq!(sheet["cells"], json!([]));
            assert!(sheet["observed_bounds"].is_null());
        }
    }
}
