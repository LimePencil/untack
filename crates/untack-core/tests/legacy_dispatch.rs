//! Synthetic CFB/BIFF examples test the public dispatch, independently of the
//! separately acquired legacy documents (which are not redistributed).

use sha2::{Digest, Sha256};
use untack_core::{
    content, extract,
    limits::Limits,
    model::{CellValue, DetectedFormat},
    package::{PackageError, PackageFormat},
    query::{self, FindRequest, InspectRequest, QueryOptions, ReadRequest},
    tables::{self, FormulaView, MarkdownLimits},
};

const END: u32 = 0xffff_fffe;
const FREE: u32 = 0xffff_ffff;

fn put16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
}
fn put32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn put64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

fn record(bytes: &mut Vec<u8>, id: u16, payload: &[u8]) {
    bytes.extend_from_slice(&id.to_le_bytes());
    bytes.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    bytes.extend_from_slice(payload);
}

fn stream(cell8: bool, encrypted: bool) -> Vec<u8> {
    stream_with_formula(cell8, encrypted, false)
}

fn stream_with_formula(cell8: bool, encrypted: bool, formula: bool) -> Vec<u8> {
    let mut bof = vec![0; 16];
    put16(&mut bof, 0, if cell8 { 0x1001 } else { 0x0600 });
    put16(&mut bof, 2, 5);
    let mut bytes = Vec::new();
    record(&mut bytes, 0x0809, &bof);
    if encrypted {
        record(&mut bytes, 0x002f, &[0; 4]);
    }
    let bound_at = bytes.len() + 4;
    let mut bound = vec![0; 6];
    bound.extend_from_slice(if cell8 {
        &[1, 1, b'S', 0][..]
    } else {
        &[1, 0, b'S'][..]
    });
    record(&mut bytes, 0x0085, &bound);
    record(&mut bytes, 0x000a, &[]);
    let sheet_offset = bytes.len() as u32;
    put32(&mut bytes, bound_at, sheet_offset);
    put16(&mut bof, 2, 0x0010);
    record(&mut bytes, 0x0809, &bof);
    let mut number = vec![0; if cell8 { 8 } else { 6 }];
    // An actual sparse record at A4; no preceding rows are materialized.
    if cell8 {
        put32(&mut number, 0, 3);
    } else {
        put16(&mut number, 0, 3);
    }
    if formula {
        number.extend_from_slice(&3.0f64.to_le_bytes());
        number.extend_from_slice(&[0; 6]); // flags and reserved calculation bytes
        let tokens = [0x1e, 1, 0, 0x1e, 2, 0, 0x03]; // exact postfix: 1 2 +
        number.extend_from_slice(&(tokens.len() as u16).to_le_bytes());
        number.extend_from_slice(&tokens);
        record(&mut bytes, 0x0006, &number);
    } else {
        number.extend_from_slice(&42.5f64.to_le_bytes());
        record(&mut bytes, 0x0203, &number);
    }
    record(&mut bytes, 0x000a, &[]);
    bytes
}

fn entry(bytes: &mut [u8], at: usize, name: &str, kind: u8, start: u32, size: u64) {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    for (index, unit) in name.iter().enumerate() {
        put16(bytes, at + index * 2, *unit);
    }
    put16(bytes, at + 64, name.len() as u16 * 2);
    bytes[at + 66] = kind;
    bytes[at + 67] = 1;
    for field in [68, 72, 76] {
        put32(bytes, at + field, FREE);
    }
    put32(bytes, at + 116, start);
    put64(bytes, at + 120, size);
}

fn wrap(stream: &[u8]) -> Vec<u8> {
    assert!(stream.len() <= 512);
    let mut bytes = vec![0; 2560];
    bytes[..8].copy_from_slice(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1");
    put16(&mut bytes, 24, 0x003e);
    put16(&mut bytes, 26, 3);
    put16(&mut bytes, 28, 0xfffe);
    put16(&mut bytes, 30, 9);
    put16(&mut bytes, 32, 6);
    put32(&mut bytes, 44, 1);
    put32(&mut bytes, 48, 1);
    put32(&mut bytes, 56, 4096);
    put32(&mut bytes, 60, 3);
    put32(&mut bytes, 64, 1);
    put32(&mut bytes, 68, END);
    for at in (76..512).step_by(4) {
        put32(&mut bytes, at, FREE);
    }
    put32(&mut bytes, 76, 0);
    for at in (512..1024).step_by(4) {
        put32(&mut bytes, at, FREE);
    }
    put32(&mut bytes, 512, 0xffff_fffd);
    for id in 1..4 {
        put32(&mut bytes, 512 + id * 4, END);
    }
    let mini_count = stream.len().div_ceil(64);
    entry(
        &mut bytes,
        1024,
        "Root Entry",
        5,
        2,
        (mini_count * 64) as u64,
    );
    put32(&mut bytes, 1024 + 76, 1);
    entry(&mut bytes, 1152, "Workbook", 2, 0, stream.len() as u64);
    bytes[1536..1536 + stream.len()].copy_from_slice(stream);
    for at in (2048..2560).step_by(4) {
        put32(&mut bytes, at, FREE);
    }
    for id in 0..mini_count {
        put32(
            &mut bytes,
            2048 + id * 4,
            if id + 1 == mini_count {
                END
            } else {
                id as u32 + 1
            },
        );
    }
    bytes
}

#[test]
fn canonical_and_content_readers_dispatch_by_contents_and_hash_the_original_compound() {
    for cell8 in [false, true] {
        let bytes = wrap(&stream(cell8, false));
        let expected_hash = hex::encode(Sha256::digest(&bytes));
        let workbook = extract::extract_bytes(bytes.clone(), &Limits::default()).unwrap();
        assert_eq!(workbook.source.sha256.as_str(), expected_hash);
        assert_eq!(workbook.source.size_bytes, bytes.len() as u64);
        assert_eq!(
            workbook.format,
            if cell8 {
                DetectedFormat::HanCell2010Binary
            } else {
                DetectedFormat::Biff8Spreadsheet
            }
        );
        assert_eq!(workbook.sheets[0].cells.len(), 1);
        let cell = &workbook.sheets[0].cells[0];
        assert_eq!(cell.address.to_string(), "A4");
        assert_eq!(cell.stored.value, Some(CellValue::Number(42.5)));
        let evidence = cell.binary_source.as_ref().unwrap();
        assert_eq!(evidence.stream, "Workbook");
        assert_eq!(evidence.record_id, 0x0203);
        assert_eq!(&evidence.raw_hex[..4], "0302");
        let compact = content::extract_bytes(bytes, &Limits::default()).unwrap();
        assert_eq!(compact.workbook(), &workbook);
        assert_eq!(compact.report().backend, "sparse-legacy-records");
        assert_eq!(compact.report().calamine_values, 0);
        assert_eq!(compact.report().fallbacks.len(), 1);
    }
}

#[test]
fn canonical_path_recognizes_compound_bytes_under_a_misleading_extension() {
    let bytes = wrap(&stream(true, false));
    let path = std::env::temp_dir().join(format!(
        "untack-legacy-dispatch-{}.xlsx",
        std::process::id()
    ));
    std::fs::write(&path, &bytes).unwrap();
    let result = extract::extract_path(&path, &Limits::default());
    let content_result = content::extract_path(&path, &Limits::default());
    std::fs::remove_file(&path).unwrap();
    let workbook = result.unwrap();
    assert_eq!(workbook.format, DetectedFormat::HanCell2010Binary);
    assert_eq!(
        workbook.source.file_name.as_deref(),
        path.file_name().and_then(|s| s.to_str())
    );
    assert_eq!(content_result.unwrap().workbook(), &workbook);
}

#[test]
fn unsupported_biff_versions_and_filepass_remain_explicit_errors() {
    let bytes = wrap(&stream(false, true));
    let error = extract::extract_bytes(bytes, &Limits::default()).unwrap_err();
    assert!(error.to_string().contains("FILEPASS"));
    let mut unsupported = stream(false, false);
    put16(&mut unsupported, 4, 0x0700);
    let error = content::extract_bytes(wrap(&unsupported), &Limits::default()).unwrap_err();
    assert!(matches!(
        error,
        PackageError::UnsupportedFormat {
            format: PackageFormat::OleCompound,
            ..
        }
    ));
    assert!(error.to_string().contains("0x0700"));
}

#[test]
fn binary_postfix_formulas_keep_exact_tokens_and_label_derived_text_in_every_evidence_view() {
    for cell8 in [false, true] {
        let workbook = extract::extract_bytes(
            wrap(&stream_with_formula(cell8, false, true)),
            &Limits::default(),
        )
        .unwrap();
        let sheet = &workbook.sheets[0];
        let formula = sheet.cells[0].formula.as_ref().unwrap();
        assert!(formula.text.is_empty());
        assert_eq!(formula.attributes["binary_tokens_hex"], "1e01001e020003");
        assert_eq!(formula.derived_expression_text(), Some("1+2"));
        assert_eq!(
            formula
                .derived_expression
                .as_ref()
                .unwrap()
                .provenance
                .sources,
            [workbook.source_ref(&sheet.id, "A4".parse().unwrap())]
        );
        assert_eq!(formula.cache.value, Some(CellValue::Number(3.0)));
        let original = workbook.clone();
        let json = serde_json::to_value(&workbook).unwrap();
        assert_eq!(json["sheets"][0]["cells"][0]["formula"]["text"], "");
        assert_eq!(
            json["sheets"][0]["cells"][0]["formula"]["derived_expression"]["value"],
            "1+2"
        );

        let request = FindRequest {
            options: QueryOptions::default(),
            query: "1+2".into(),
            sheet: None,
            case_sensitive: true,
            include_formulas: false,
            context_radius: 0,
        };
        assert_eq!(
            query::find(&workbook, &request, &Limits::default())
                .unwrap()
                .total_items,
            0
        );
        let mut request = FindRequest {
            include_formulas: true,
            ..request
        };
        let found = query::find(&workbook, &request, &Limits::default()).unwrap();
        assert_eq!(found.total_items, 1);
        assert_eq!(
            found.items[0].data["matched_fields"],
            serde_json::json!(["formula.derived_expression.value"])
        );
        assert_eq!(
            found.items[0].source.sheet_id.as_deref(),
            Some(sheet.id.as_str())
        );
        assert_eq!(found.items[0].source.range.unwrap().to_string(), "A4");
        assert_eq!(found.items[0].data["cell"]["formula"]["text"], "");
        request.options.text_limit = 1;
        let windowed = query::find(&workbook, &request, &Limits::default()).unwrap();
        assert!(
            windowed.items[0]
                .text_windows
                .iter()
                .any(
                    |window| window.original_path == "/cell/formula/derived_expression/value"
                        && window.total_chars == 3
                )
        );

        let read = query::read(
            &workbook,
            &ReadRequest {
                cells_only: true,
                options: QueryOptions::default(),
                sheet: sheet.id.clone(),
                range: "A4".parse().unwrap(),
            },
            &Limits::default(),
        )
        .unwrap();
        let cell = read.items.iter().find(|item| item.kind == "cell").unwrap();
        assert_eq!(
            cell.data["formula"]["attributes"]["binary_tokens_hex"],
            "1e01001e020003"
        );
        assert_eq!(cell.data["formula"]["derived_expression"]["value"], "1+2");
        let inspect =
            query::inspect(&workbook, &InspectRequest::default(), &Limits::default()).unwrap();
        let preview = inspect
            .items
            .iter()
            .find(|item| item.kind == "preview_cell")
            .unwrap();
        assert_eq!(
            preview.data["formula"]["derived_expression"]["value"],
            "1+2"
        );

        let limits = MarkdownLimits::default();
        let evidence =
            tables::read_table(&workbook, &sheet.id, "A4".parse().unwrap(), &limits).unwrap();
        let html =
            tables::read_table_html(&workbook, &sheet.id, "A4".parse().unwrap(), &limits).unwrap();
        assert!(evidence.markdown.contains("## Binary formula evidence"));
        for document in [&evidence.markdown, &html.html] {
            assert!(document.contains("derived binary formula: 1+2"));
            assert!(document.contains("saved: 3"));
            assert!(document.contains("1e01001e020003"));
            assert!(
                quick_xml::escape::unescape(document)
                    .unwrap()
                    .contains("legacy_postfix_token_decode")
            );
        }
        assert!(html.html.contains("<details class=\"formula-evidence\">"));
        let saved = tables::read_table_html_with_formula_view(
            &workbook,
            &sheet.id,
            "A4".parse().unwrap(),
            &limits,
            FormulaView::SavedValues,
        )
        .unwrap();
        assert!(saved.html.contains("1e01001e020003"));
        assert!(saved.html.contains("<span class=\"value\">3</span>"));
        let clean = untack_core::export::markdown(&workbook, None, &Limits::default()).unwrap();
        assert!(clean.contains("3"));
        assert!(!clean.contains("1+2"));
        assert!(!clean.contains("1e01001e020003"));
        assert_eq!(workbook, original);
    }
}

#[test]
fn derived_binary_expression_text_obeys_table_cell_budgets() {
    let mut workbook = extract::extract_bytes(
        wrap(&stream_with_formula(true, false, true)),
        &Limits::default(),
    )
    .unwrap();
    workbook.sheets[0].cells[0]
        .formula
        .as_mut()
        .unwrap()
        .derived_expression
        .as_mut()
        .unwrap()
        .value = serde_json::Value::String("x".repeat(1024));
    let limits = MarkdownLimits {
        max_cell_bytes: 128,
        ..MarkdownLimits::default()
    };
    for view in [FormulaView::Evidence, FormulaView::SavedValues] {
        assert!(matches!(
            tables::read_table_html_with_formula_view(
                &workbook,
                "sheet1",
                "A4".parse().unwrap(),
                &limits,
                view
            ),
            Err(tables::TableError::HtmlBudget { .. })
        ));
    }
}
