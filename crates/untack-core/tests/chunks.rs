use serde_json::Value;
use std::{num::NonZeroU64, path::Path};
use untack_core::{
    address::{CellAddress, CellRange},
    chunks::{
        ChunkError, ChunkOptions, ChunkPageError, ChunkPageRequest, ChunkPager, ChunkSelection,
        jsonl, jsonl_with_options, jsonl_with_pictures, page_json, page_json_with_pictures,
    },
    extract,
    limits::Limits,
    model::{
        CachedResult, Cell, CellFormat, CellStorageType, CellStyle, CellValue, ColumnMetadata,
        Comment, DateSystem, DetectedFormat, DrawingText, ExtractionStatus, ExtractorInfo,
        FileHash, Formula, MergedRange, NumberFormatOrigin, RawValue, RowMetadata, Sheet,
        SheetImage, SheetVisibility, SourceFile, StoredCell, UnattachedComment, Workbook,
    },
    query::ResponseStatus,
};

fn workbook() -> Workbook {
    Workbook::new(
        SourceFile {
            sha256: FileHash::parse(&"a".repeat(64)).unwrap(),
            size_bytes: 5,
            file_name: Some("workbook.cell".into()),
        },
        DetectedFormat::OoxmlSpreadsheet,
        ExtractorInfo {
            name: "test".into(),
            version: "1".into(),
            backend: "test".into(),
            backend_version: "1".into(),
        },
    )
}

fn addr(address: &str) -> CellAddress {
    address.parse().unwrap()
}

fn range(range: &str) -> CellRange {
    range.parse().unwrap()
}

fn string(address: &str, value: &str) -> Cell {
    Cell::new(
        addr(address),
        StoredCell {
            storage_type: CellStorageType::String,
            raw_value: RawValue::from_present_text(value),
            value: Some(CellValue::String(value.into())),
            ..StoredCell::default()
        },
    )
}

fn number(address: &str, value: f64, raw: &str) -> Cell {
    Cell::new(
        addr(address),
        StoredCell {
            storage_type: CellStorageType::Number,
            raw_value: RawValue::from_present_text(raw),
            value: Some(CellValue::Number(value)),
            ..StoredCell::default()
        },
    )
}

fn records(output: &[u8]) -> Vec<Value> {
    std::str::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn span_text<'a>(record: &'a Value, span: &Value) -> &'a str {
    let offsets = span["text_bytes"].as_array().unwrap();
    let first = offsets[0].as_u64().unwrap() as usize;
    let end = offsets[1].as_u64().unwrap() as usize;
    &record["text"].as_str().unwrap()[first..end]
}

#[test]
fn picture_chunks_preserve_unicode_fields_and_omit_duplicate_text() {
    let mut workbook = workbook();
    let mut sheet = Sheet::new("report", "Report", 1, "sheet");
    sheet.images = vec![
        SheetImage {
            id: "image1".into(),
            name: Some("표🙂".into()),
            description: Some("표🙂".into()),
            anchor: Some(range("A1:B2")),
            drawing_part: "drawing".into(),
            ..SheetImage::default()
        },
        SheetImage {
            id: "image2".into(),
            description: Some("설명🙂".into()),
            drawing_part: "drawing".into(),
            ..SheetImage::default()
        },
        SheetImage {
            id: "image3".into(),
            name: Some("   ".into()),
            ..SheetImage::default()
        },
        SheetImage {
            id: "image4".into(),
            name: Some("hidden".into()),
            hidden: Some(true),
            ..SheetImage::default()
        },
    ];
    workbook.sheets.push(sheet);
    let limits = Limits::default();
    let whole =
        records(&jsonl_with_pictures(&workbook, Some("report"), None, false, 4, &limits).unwrap());
    let fragments = whole
        .iter()
        .map(|part| {
            (
                part["image_id"].as_str().unwrap(),
                part["text_field"].as_str().unwrap(),
                part["text"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        fragments,
        [
            ("image1", "name", "표"),
            ("image1", "name", "🙂"),
            ("image2", "description", "설"),
            ("image2", "description", "명"),
            ("image2", "description", "🙂"),
        ]
    );
    assert_eq!(
        whole[1]["fragment"],
        serde_json::json!({"start_byte": 3, "end_byte": 7, "total_bytes": 7})
    );
    assert!(whole[2].get("anchor").is_none());
    let range_only = records(
        &jsonl_with_pictures(
            &workbook,
            Some("report"),
            Some(range("B2")),
            false,
            4,
            &limits,
        )
        .unwrap(),
    );
    assert_eq!(range_only, whole[..2]);
}

#[test]
fn sparse_rows_have_exact_spans_and_stable_sheet_order() {
    let mut workbook = workbook();
    workbook.extraction_status = ExtractionStatus::Partial;
    let mut earlier = Sheet::new("sheet!id", "Sales", 1, "first");
    earlier.cells = vec![
        string("XFD1048576", "Last"),
        number("F7", 12.5, "12.50"),
        string("B7", "공급액"),
        Cell::new(addr("C7"), StoredCell::default()),
        string("D9", "second row"),
    ];
    let mut later = Sheet::new("different", "Sales", 2, "second");
    later.cells.push(string("A1", "Other sheet"));
    workbook.sheets = vec![later, earlier];

    let limits = Limits::default();
    let output = jsonl(&workbook, None, None, true, 512, &limits).unwrap();
    assert_eq!(
        output,
        jsonl(&workbook, None, None, true, 512, &limits).unwrap()
    );
    let records = records(&output);
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["sheet_id"], "sheet!id");
    assert_eq!(records[1]["sheet_id"], "different");
    for record in &records {
        assert_eq!(record["schema_version"], 1);
        assert_eq!(record["sheet_name"], "Sales");
        assert_eq!(record["file_hash"], workbook.source.sha256.as_str());
        assert_eq!(record["extraction_status"], "partial");
    }
    assert_eq!(records[0]["text"], "공급액\t12.50\nsecond row\nLast");
    let cells = records[0]["cells"].as_array().unwrap();
    let citations: Vec<_> = cells
        .iter()
        .map(|span| {
            (
                span["address"].as_str().unwrap(),
                span_text(&records[0], span),
            )
        })
        .collect();
    assert_eq!(
        citations,
        [
            ("B7", "공급액"),
            ("F7", "12.50"),
            ("D9", "second row"),
            ("XFD1048576", "Last"),
        ]
    );
    assert_eq!(cells[1]["value_kind"], "number");
    assert!(cells[0].get("row_hidden").is_none());
    assert!(cells[0].get("value_kind").is_none());
}

#[test]
fn chunks_split_unicode_at_byte_boundaries_and_cite_repeated_row_context() {
    let mut workbook = workbook();
    let mut sheet = Sheet::new("sheet", "Sales", 1, "part");
    let long = "서울🙂\n값\tA日本語🙂서울";
    sheet.cells = vec![
        string("A7", "Tag"),
        string("C7", long),
        string("A8", "Other"),
    ];
    workbook.sheets.push(sheet);

    for chunk_bytes in [4, 5, 7, 12, 17, 21, 512] {
        let output = jsonl(&workbook, None, None, true, chunk_bytes, &Limits::default()).unwrap();
        let mut recovered = String::new();
        let mut repeated_label = false;
        for record in records(&output) {
            assert!(record["text"].as_str().unwrap().len() <= chunk_bytes as usize);
            for span in record["cells"].as_array().unwrap() {
                let text = span_text(&record, span);
                match span["address"].as_str().unwrap() {
                    "A7" => {
                        assert_eq!(text, "Tag");
                        repeated_label |= span["context"] == true;
                    }
                    "C7" => {
                        if let Some(fragment) = span.get("fragment") {
                            assert_eq!(fragment["start_byte"], recovered.len());
                            assert_eq!(fragment["end_byte"], recovered.len() + text.len());
                            assert_eq!(fragment["total_bytes"], long.len());
                        }
                        recovered.push_str(text);
                    }
                    "A8" => (),
                    unexpected => panic!("unexpected cell {unexpected}"),
                }
            }
        }
        assert_eq!(recovered, long);
        assert_eq!(repeated_label, matches!(chunk_bytes, 12 | 17));
    }
}

#[test]
fn visibility_and_range_filter_before_selecting_row_context() {
    let mut workbook = workbook();
    let mut sheet = Sheet::new("sheet", "Visible", 1, "part");
    sheet.cells = vec![
        string("A1", "SECRET-LABEL"),
        string("B1", "public row"),
        string("C1", "surviving value"),
        string("B2", "HIDDEN-ROW"),
    ];
    sheet.rows.push(RowMetadata {
        row: 2,
        hidden: true,
        ..RowMetadata::default()
    });
    sheet.columns.push(ColumnMetadata {
        first: 1,
        last: 1,
        hidden: true,
        ..ColumnMetadata::default()
    });
    let mut hidden = Sheet::new("hidden", "Hidden", 2, "hidden-part");
    hidden.visibility = SheetVisibility::VeryHidden;
    hidden.cells.push(string("A1", "HIDDEN-SHEET"));
    workbook.sheets = vec![sheet, hidden];

    let limits = Limits::default();
    let all = records(&jsonl(&workbook, None, None, true, 512, &limits).unwrap());
    assert_eq!(all[0]["cells"][0]["column_hidden"], true);
    assert_eq!(all[0]["cells"][3]["row_hidden"], true);
    assert_eq!(all[1]["sheet_visibility"], "very_hidden");
    let visible = records(&jsonl(&workbook, None, None, false, 512, &limits).unwrap());
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0]["text"], "public row\tsurviving value");
    let mut pager = ChunkPager::new(&workbook);
    for (include_hidden, expected) in [(true, &all), (false, &visible), (true, &all)] {
        let page = pager
            .page(
                ChunkSelection {
                    sheet_id: None,
                    range: None,
                    include_hidden,
                    chunk_bytes: 512,
                },
                ChunkPageRequest {
                    page_size: NonZeroU64::new(10).unwrap(),
                    continuation: None,
                },
                &limits,
            )
            .unwrap();
        assert_eq!(page.response_status, ResponseStatus::Complete);
        let envelope: Value = serde_json::from_slice(&page.bytes).unwrap();
        assert_eq!(envelope["records"].as_array().unwrap(), expected);
    }
    let selected = records(
        &jsonl(
            &workbook,
            Some("sheet"),
            Some(range("C1:C4")),
            true,
            512,
            &limits,
        )
        .unwrap(),
    );
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["text"], "surviving value");
    assert_eq!(selected[0]["cells"][0]["address"], "C1");
    assert!(
        jsonl(&workbook, Some("hidden"), None, false, 512, &limits)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn numeric_evidence_preserves_saved_decimals_and_never_invents_units() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Numbers", 1, "part");
    for (at, raw, code) in [
        ("A1", "0.270000", "0%"),
        ("B1", "1.2151377758182438E-5", "0.00000%"),
        ("C1", "3.5033523881166032E-9", "0.00000%"),
        ("D1", "45", "#,##0\"km\""),
        ("E1", "1000", "[$¥-411]#,##0"),
        ("F1", "1234567", "#,,\"백만원\""),
        ("G1", "0.5", "0\"%\""),
        ("H1", "33", "#,##0\"[bogus]\""),
    ] {
        let mut c = number(at, raw.parse().unwrap(), raw);
        c.style = Some(CellStyle {
            number_format_id: Some(165),
            number_format_code: Some(code.into()),
            number_format_origin: NumberFormatOrigin::Custom,
            ..Default::default()
        });
        sheet.cells.push(c);
    }
    book.sheets.push(sheet);
    let mut docs = contextual_records(&book, 512);
    let row = &mut docs[0];
    let text = row.as_object_mut().unwrap().remove("context_text").unwrap();
    let text = text.as_str().unwrap();
    assert!(
        text.contains("[display] A1=27% B1=0.00122% C1=0.00000%(rounded from nonzero)"),
        "{text}"
    );
    assert!(text.contains("[unit] D1=km") && text.contains("[currency symbol] E1=¥"));
    assert!(text.contains("[display scale] F1=/1000000(백만원)"));
    assert!(!text.contains("G1=50%") && !text.contains("[bogus]"));
    assert_eq!(span_text(row, &row["cells"][1]), "1.2151377758182438E-5");
    let plain = jsonl(&book, None, None, false, 512, &Limits::default()).unwrap();
    assert_eq!(docs, records(&plain));
}

fn cached_sum(at: &str, expression: &str, raw: &str) -> Cell {
    let value = raw.parse().unwrap();
    let mut c = number(at, value, raw);
    c.formula = Some(Box::new(Formula {
        text: expression.to_owned(),
        cache: CachedResult {
            raw: RawValue::Text(raw.to_owned()),
            value: Some(CellValue::Number(value)),
            ..Default::default()
        },
        ..Default::default()
    }));
    c
}

#[test]
fn visible_sum_ranges_cite_overlap_without_recalculating_or_exposing_other_formulas() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Totals", 1, "part");
    sheet.cells = vec![
        number("A1", 1., "1"),
        number("B1", 2., "2"),
        cached_sum("C1", "SUM(A1:B1)", "3"),
        cached_sum("D1", "SUM($A$1:C1)", "99"),
        cached_sum("E1", "SUM(A1:B1)+SECRET()", "0"),
        cached_sum("F1", "SUM(Private!A1:B1)", "0"),
        cached_sum("G1", "SUM(A1:XFD1048576)", "0"),
        cached_sum("H1", "SUM(H1:I1)", "0"),
    ];
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 512);
    let text = docs[0]["context_text"].as_str().unwrap();
    assert!(
        text.contains("[saved formula] C1=SUM(A1:B1) D1=SUM($A$1:C1) [includes C1 and its inputs]"),
        "{text}"
    );
    assert!(text.contains("[formula cache]99") && text.contains("[cache freshness unknown]"));
    assert_eq!(text.matches("SUM(").count(), 2);
    assert!(!text.contains("Private") && !text.contains("SECRET"));
    assert!(!docs[0]["text"].as_str().unwrap().contains("SUM("));
    let split = contextual_records(&book, 4);
    assert!(split.iter().all(|r| {
        !r["context_text"]
            .as_str()
            .unwrap()
            .contains("[saved formula]")
    }));
    book.sheets[0].columns.push(ColumnMetadata {
        first: 2,
        last: 2,
        hidden: true,
        ..Default::default()
    });
    let hidden = contextual_records(&book, 512);
    assert!(
        !hidden[0]["context_text"]
            .as_str()
            .unwrap()
            .contains("[saved formula]")
    );
}

#[test]
fn hidden_rows_break_sum_evidence_and_mixed_caches_do_not_imply_verification() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Totals", 1, "part");
    let mut verified = cached_sum("A3", "SUM(A1:A2)", "3");
    verified.formula.as_mut().unwrap().cache.freshness =
        untack_core::model::CacheFreshness::IndependentlyVerified;
    sheet.cells = vec![
        number("A1", 1., "1"),
        number("A2", 2., "2"),
        verified,
        cached_sum("A4", "SUM(A1:A3)", "6"),
    ];
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 512);
    let text = docs[0]["context_text"].as_str().unwrap();
    assert!(text.contains("[mixed cache freshness]"), "{text}");
    assert!(text.contains("A4=SUM(A1:A3) [includes A3 and its inputs]"));
    book.sheets[0].rows.push(RowMetadata {
        row: 2,
        hidden: true,
        ..RowMetadata::default()
    });
    let hidden = contextual_records(&book, 512);
    let text = hidden[0]["context_text"].as_str().unwrap();
    assert!(!text.contains("[saved formula]"), "{text}");
}

#[test]
fn numeric_fragments_and_disabled_styles_do_not_generate_displays() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Styles", 1, "part");
    for at in ["A1", "B1"] {
        let mut c = number(at, 0.123456, "0.123456");
        c.style = Some(CellStyle {
            number_format_id: Some(9),
            apply_number_format: Some(at == "A1"),
            ..Default::default()
        });
        sheet.cells.push(c);
    }
    book.sheets.push(sheet);
    let split = contextual_records(&book, 4);
    assert!(
        split
            .iter()
            .all(|r| !r["context_text"].as_str().unwrap().contains("[display]"))
    );
    let docs = contextual_records(&book, 512);
    let text = docs[0]["context_text"].as_str().unwrap();
    assert!(text.ends_with("[display] A1=12%"), "{text}");
}

#[test]
fn numeric_hint_limit_never_truncates_a_value_or_part_of_a_hint() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Rates", 1, "part");
    for row in 1..=300 {
        let mut c = number(&format!("A{row}"), 0.1, "0.1");
        c.style = Some(CellStyle {
            number_format_id: Some(10),
            ..Default::default()
        });
        sheet.cells.push(c);
    }
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 4096);
    let text = docs[0]["context_text"].as_str().unwrap();
    assert!(text.contains("A300\t[percent fraction]0.1"));
    assert!(text.ends_with("10.00%\n[more numeric hints omitted]"));
    assert_eq!(docs[0]["cells"].as_array().unwrap().len(), 300);
}

#[test]
fn saved_formula_states_and_formatted_dates_remain_distinct() {
    let mut workbook = workbook();
    workbook.date_system = DateSystem::Excel1900;
    let mut sheet = Sheet::new("sheet", "Dates", 1, "part");
    let mut missing = string("A1", "ignored");
    missing.formula = Some(Box::new(Formula {
        text: "secret_formula_expression()".into(),
        ..Formula::default()
    }));
    let mut empty = string("B1", "ignored");
    empty.formula = Some(Box::new(Formula {
        cache: CachedResult::present_empty(Some(CellValue::String(String::new()))),
        ..Formula::default()
    }));
    let mut error = string("C1", "ignored");
    error.formula = Some(Box::new(Formula {
        cache: CachedResult {
            raw: RawValue::Text("#N/A".into()),
            value: Some(CellValue::Error("#N/A".into())),
            ..CachedResult::default()
        },
        ..Formula::default()
    }));
    let mut date = number("D1", 45292.0, "45292.0");
    date.style = Some(CellStyle {
        number_format_id: Some(14),
        number_format_origin: NumberFormatOrigin::BuiltIn,
        ..CellStyle::default()
    });
    let mut percentage = number("E1", 0.14, "0.14");
    percentage.style = Some(CellStyle {
        number_format_id: Some(10),
        number_format_code: Some("0.00%".into()),
        number_format_origin: NumberFormatOrigin::BuiltIn,
        ..CellStyle::default()
    });
    let empty_error = Cell::new(
        addr("F1"),
        StoredCell {
            storage_type: CellStorageType::Error,
            raw_value: RawValue::Empty,
            value: Some(CellValue::Error(String::new())),
            ..StoredCell::default()
        },
    );
    sheet.cells = vec![missing, empty, error, date, percentage, empty_error];
    workbook.sheets.push(sheet);

    let output = jsonl(&workbook, None, None, true, 512, &Limits::default()).unwrap();
    let records = records(&output);
    let record = &records[0];
    let cells = record["cells"].as_array().unwrap();
    assert_eq!(
        record["text"],
        "[missing saved result]\t[empty saved result]\t#N/A\t2024-01-01\t0.14\t[empty error]"
    );
    assert_eq!(cells[0]["formula_cache"]["state"], "missing");
    assert_eq!(cells[1]["formula_cache"]["state"], "empty");
    assert_eq!(cells[2]["formula_cache"]["freshness"], "unknown");
    assert_eq!(cells[2]["value_kind"], "error");
    assert_eq!(cells[3]["saved_number"], "45292.0");
    assert_eq!(cells[3]["number_format"]["id"], 14);
    assert_eq!(cells[4]["number_format"]["code"], "0.00%");
    assert_eq!(cells[5]["value_kind"], "error");
    let context = contextual_records(&workbook, 512);
    let text = context[0]["context_text"].as_str().unwrap();
    assert!(
        text.contains("[formula cache][missing saved result]")
            && text.contains("[formula cache][empty saved result]")
    );
    assert!(text.contains("[date/time]2024-01-01") && text.contains("[percent fraction]0.14"));
}

#[test]
fn annotations_cite_real_parts_and_keep_their_original_anchor_or_absence() {
    let mut workbook = workbook();
    let mut sheet = Sheet::new("sheet", "Labels", 1, "sheet-part");
    let note = Comment {
        author: Some("Author".into()),
        text: "메모🙂".into(),
        rich_text: None,
        source_part: "comments-part".into(),
    };
    let mut attached = string("B1", "Data");
    attached.comments.push(note.clone());
    sheet.cells.push(attached);
    sheet.unattached_comments.push(UnattachedComment {
        address: addr("D6"),
        comment: note,
    });
    sheet.drawing_text = vec![
        DrawingText {
            hidden: Some(false),
            name: None,
            anchor: Some(range("D6:E7")),
            paragraphs: vec!["도형🙂".into()],
            source_part: "drawing-part".into(),
        },
        DrawingText {
            hidden: None,
            name: None,
            anchor: None,
            paragraphs: vec!["Unanchored".into()],
            source_part: "drawing-part".into(),
        },
        DrawingText {
            hidden: Some(true),
            name: None,
            anchor: None,
            paragraphs: vec!["Secret".into()],
            source_part: "drawing-part".into(),
        },
    ];
    workbook.sheets.push(sheet);
    let limits = Limits::default();
    let selected = records(
        &jsonl(
            &workbook,
            Some("sheet"),
            Some(range("D6")),
            false,
            4,
            &limits,
        )
        .unwrap(),
    );
    assert!(
        selected
            .iter()
            .all(|record| record["text"].as_str().unwrap().len() <= 4)
    );
    let mut comment = String::new();
    let mut drawing = String::new();
    for record in &selected {
        assert!(record.get("cells").is_none());
        match record["kind"].as_str().unwrap() {
            "comment" => {
                assert_eq!(record["address"], "D6");
                assert_eq!(record["source_part"], "comments-part");
                assert_eq!(record["fragment"]["start_byte"], comment.len());
                comment.push_str(record["text"].as_str().unwrap());
            }
            "drawing" => {
                assert_eq!(record["anchor"], "D6:E7");
                assert_eq!(record["source_part"], "drawing-part");
                assert_eq!(record["fragment"]["start_byte"], drawing.len());
                drawing.push_str(record["text"].as_str().unwrap());
            }
            other => panic!("unexpected annotation kind {other}"),
        }
    }
    assert_eq!(comment, "메모🙂");
    assert_eq!(drawing, "도형🙂");
    let full = records(&jsonl(&workbook, None, None, false, 512, &limits).unwrap());
    assert_eq!(full[1]["address"], "B1");
    let unanchored = full
        .iter()
        .find(|record| record["text"] == "Unanchored")
        .unwrap();
    assert!(unanchored.get("address").is_none() && unanchored.get("anchor").is_none());
    assert!(full.iter().all(|record| record["text"] != "Secret"));

    let selection = ChunkSelection {
        sheet_id: Some("sheet"),
        range: None,
        include_hidden: false,
        chunk_bytes: 4,
    };
    let full = records(&jsonl(&workbook, Some("sheet"), None, false, 4, &limits).unwrap());
    let mut continuation = None;
    for (index, expected) in full.iter().enumerate() {
        let page = page_json(
            &workbook,
            selection,
            ChunkPageRequest {
                page_size: NonZeroU64::MIN,
                continuation: continuation.as_deref(),
            },
            &limits,
        )
        .unwrap();
        let envelope: Value = serde_json::from_slice(&page.bytes).unwrap();
        assert_eq!(
            envelope["records"].as_array().unwrap(),
            std::slice::from_ref(expected)
        );
        continuation = envelope["continuation"].as_str().map(str::to_owned);
        if index + 1 == full.len() {
            assert!(continuation.is_none());
            assert_eq!(page.response_status, ResponseStatus::Complete);
        } else {
            assert!(continuation.is_some());
            assert_eq!(page.response_status, ResponseStatus::Truncated);
        }
    }
}

#[test]
fn a_resumed_value_row_still_emits_earlier_annotations_then_pictures() {
    let mut workbook = workbook();
    let mut sheet = Sheet::new("sheet", "Labels", 1, "sheet-part");
    let mut attached = string("B1", "Data");
    attached.comments.push(Comment {
        author: None,
        text: "Earlier".into(),
        rich_text: None,
        source_part: "comments-part".into(),
    });
    sheet.cells = vec![
        string("B2", "🦊🦊x"),
        string("A3", "last"),
        attached,
        string("A2", "K"),
    ];
    sheet.images.push(SheetImage {
        id: "image1".into(),
        name: Some("Picture".into()),
        anchor: Some(range("B1")),
        drawing_part: "drawing-part".into(),
        ..SheetImage::default()
    });
    workbook.sheets.push(sheet);
    let selection = ChunkSelection {
        sheet_id: Some("sheet"),
        range: Some(range("A1:B3")),
        include_hidden: true,
        chunk_bytes: 8,
    };
    let limits = Limits::default();
    let mut pager = ChunkPager::new(&workbook);
    let first = pager
        .page_with_pictures(
            selection,
            ChunkPageRequest {
                page_size: NonZeroU64::MIN,
                continuation: None,
            },
            &limits,
        )
        .unwrap();
    let first: Value = serde_json::from_slice(&first.bytes).unwrap();
    assert_eq!(first["records"][0]["text"], "Data");
    let request = ChunkPageRequest {
        page_size: NonZeroU64::new(10).unwrap(),
        continuation: first["continuation"].as_str(),
    };
    assert!(request.continuation.is_some());
    let resumed = pager
        .page_with_pictures(selection, request, &limits)
        .unwrap();
    assert_eq!(
        resumed.bytes,
        page_json_with_pictures(&workbook, selection, request, &limits)
            .unwrap()
            .bytes
    );
    let resumed: Value = serde_json::from_slice(&resumed.bytes).unwrap();
    let records = resumed["records"].as_array().unwrap();
    assert_eq!(records[records.len() - 2]["address"], "B1");
    assert_eq!(records.last().unwrap()["image_id"], "image1");
}

#[test]
fn contextual_pages_keep_headers_within_the_selected_sheet_and_range() {
    let mut book = workbook();
    for (order, name, label) in [(1, "costs", "Price"), (2, "hours", "Duration")] {
        let mut sheet = Sheet::new(name, name, order, name);
        sheet.cells = vec![
            string("A1", "Item"),
            string("B1", label),
            string("A2", "Fee"),
            number("B2", 12., "12"),
            string("A3", "Tax"),
            number("B3", 10., "10"),
        ];
        sheet.rows.push(RowMetadata {
            row: 3,
            hidden: true,
            ..Default::default()
        });
        book.sheets.push(sheet);
    }
    let mut pager = ChunkPager::new(&book);
    let options = ChunkOptions {
        with_context: true,
        ..Default::default()
    };
    for (sheet, bounds, include_hidden, expected_header) in [
        ("costs", None, false, Some("Price")),
        ("costs", Some(range("A2:B3")), false, None),
        ("hours", None, true, Some("Duration")),
        ("costs", None, true, Some("Price")),
        ("costs", None, false, Some("Price")),
    ] {
        let page = pager
            .page_with_options(
                ChunkSelection {
                    sheet_id: Some(sheet),
                    range: bounds,
                    include_hidden,
                    chunk_bytes: 8,
                },
                ChunkPageRequest {
                    page_size: NonZeroU64::new(10).unwrap(),
                    continuation: None,
                },
                &Limits::default(),
                options,
            )
            .unwrap();
        let body: Value = serde_json::from_slice(&page.bytes).unwrap();
        let records = body["records"].as_array().unwrap();
        let fee = records.iter().find(|r| r["text"] == "Fee\t12").unwrap();
        let context = fee["context_text"].as_str().unwrap();
        for label in ["Price", "Duration"] {
            assert_eq!(
                context.contains(label),
                expected_header == Some(label),
                "{context}"
            );
        }
        assert_eq!(
            records.iter().any(|r| r["text"] == "Tax\t10"),
            include_hidden
        );
    }
}

#[test]
fn annotation_pages_survive_byte_rollbacks_across_sheet_boundaries() {
    let mut book = workbook();
    for (order, id) in [(1, "first"), (2, "second")] {
        let mut sheet = Sheet::new(id, id, order, id);
        let mut cell = string("A1", "Cell");
        cell.comments.push(Comment {
            text: "메모🙂".into(),
            source_part: "comments".into(),
            author: None,
            rich_text: None,
        });
        sheet.cells = vec![string("B2", "Next"), cell];
        sheet.images.push(SheetImage {
            id: "img".into(),
            name: Some("Icon".into()),
            description: Some("Map".into()),
            drawing_part: "drawing".into(),
            ..Default::default()
        });
        book.sheets.push(sheet);
    }
    let selection = ChunkSelection {
        sheet_id: None,
        range: None,
        include_hidden: false,
        chunk_bytes: 4,
    };
    let options = ChunkOptions {
        with_context: true,
        include_pictures: true,
    };
    let limits = Limits::default();
    let stream = records(&jsonl_with_options(&book, selection, &limits, options).unwrap());
    let mut pager = ChunkPager::new(&book);
    let mut token = None;
    for expected in &stream {
        let request = ChunkPageRequest {
            page_size: NonZeroU64::MIN,
            continuation: token.as_deref(),
        };
        let reference = ChunkPager::new(&book)
            .page_with_options(selection, request, &limits, options)
            .unwrap();
        let page = pager
            .page_with_options(
                selection,
                ChunkPageRequest {
                    page_size: NonZeroU64::new(8).unwrap(),
                    ..request
                },
                &Limits {
                    max_output_bytes: reference.bytes.len() as u64,
                    ..limits.clone()
                },
                options,
            )
            .unwrap();
        assert_eq!(page.bytes, reference.bytes);
        let body: Value = serde_json::from_slice(&page.bytes).unwrap();
        assert_eq!(
            body["records"].as_array().unwrap(),
            std::slice::from_ref(expected)
        );
        token = body["continuation"].as_str().map(str::to_owned);
    }
    assert!(token.is_none());
}

#[test]
fn split_rows_keep_context_and_order_after_a_page_rolls_back() {
    let mut workbook = workbook();
    let mut sheet = Sheet::new("sheet", "Labels", 1, "sheet-part");
    sheet.cells = vec![
        string("B3", &"🚀가".repeat(11)),
        string("A1", "previous"),
        string("A3", "L"),
        string("B2", &"🦊한".repeat(10)),
        string("A2", "K"),
    ];
    workbook.sheets.push(sheet);
    let selection = ChunkSelection {
        sheet_id: Some("sheet"),
        range: Some(range("A1:B3")),
        include_hidden: false,
        chunk_bytes: 24,
    };
    let limits = Limits::default();
    let stream = records(
        &jsonl(
            &workbook,
            selection.sheet_id,
            selection.range,
            selection.include_hidden,
            selection.chunk_bytes,
            &limits,
        )
        .unwrap(),
    );
    let row_three = stream
        .iter()
        .position(|record| record["cells"][0]["address"] == "A3")
        .unwrap();
    assert!(row_three > 2);
    assert_eq!(stream[row_three - 1]["cells"][0]["context"], true);
    let request = |size| ChunkPageRequest {
        page_size: NonZeroU64::new(size).unwrap(),
        continuation: None,
    };
    let kept = page_json(&workbook, selection, request(row_three as u64 - 1), &limits).unwrap();
    let through_second_row =
        page_json(&workbook, selection, request(row_three as u64), &limits).unwrap();
    let rollback_limit = Limits {
        max_output_bytes: through_second_row.bytes.len() as u64 - 1,
        ..limits.clone()
    };
    let mut pager = ChunkPager::new(&workbook);
    let rolled_back = pager.page(selection, request(20), &rollback_limit).unwrap();
    assert_eq!(rolled_back.bytes, kept.bytes);
    let first: Value = serde_json::from_slice(&rolled_back.bytes).unwrap();
    let first_token = first["continuation"].as_str().unwrap();
    let mut token = Some(first_token.to_owned());
    let mut collected = first["records"].as_array().unwrap().clone();
    for size in [1, 2, 3].into_iter().cycle() {
        let Some(continuation) = token.as_deref() else {
            break;
        };
        let request = ChunkPageRequest {
            continuation: Some(continuation),
            ..request(size)
        };
        let reference = page_json(&workbook, selection, request, &limits).unwrap();
        let exact_limit = Limits {
            max_output_bytes: reference.bytes.len() as u64,
            ..limits.clone()
        };
        let page = pager.page(selection, request, &exact_limit).unwrap();
        assert_eq!(page.bytes, reference.bytes);
        if continuation == first_token {
            let retried = pager.page(selection, request, &exact_limit).unwrap();
            assert_eq!(retried.bytes, page.bytes);
        }
        let envelope: Value = serde_json::from_slice(&page.bytes).unwrap();
        collected.extend_from_slice(envelope["records"].as_array().unwrap());
        assert!(collected.len() <= stream.len());
        token = envelope["continuation"].as_str().map(str::to_owned);
    }
    assert_eq!(collected, stream);
}

#[test]
fn binary_drawing_cursor_revision_leaves_other_formats_resumable() {
    let mut workbook = workbook();
    let mut sheet = Sheet::new("sheet", "Labels", 1, "sheet-part");
    sheet.cells = vec![string("A1", "first"), string("A2", "later")];
    workbook.sheets.push(sheet);
    let selection = ChunkSelection {
        sheet_id: None,
        range: None,
        include_hidden: true,
        chunk_bytes: 5,
    };
    let previous = format!(
        "c1.{}.7d92a596873738b58165bbd6b6b2885423e9543bcde8c4e8fe3c1def08590099.0000000000000001",
        workbook.source.sha256,
    );
    let request = ChunkPageRequest {
        page_size: NonZeroU64::MIN,
        continuation: Some(&previous),
    };
    let limits = Limits::default();
    for format in [
        DetectedFormat::OoxmlSpreadsheet,
        DetectedFormat::BiffSpreadsheet,
    ] {
        workbook.format = format;
        let page = page_json(&workbook, selection, request, &limits).unwrap();
        let envelope: Value = serde_json::from_slice(&page.bytes).unwrap();
        assert_eq!(envelope["records"][0]["text"], "later");
    }
    for format in [
        DetectedFormat::HanCell2010Binary,
        DetectedFormat::Biff8Spreadsheet,
    ] {
        workbook.format = format;
        assert!(matches!(
            page_json(&workbook, selection, request, &limits),
            Err(ChunkPageError::ChangedRequest)
        ));
    }
}

#[test]
fn complete_stream_respects_exact_serialized_budget() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/synthetic/agent-report.cell");
    let mut limits = Limits::default();
    let workbook = extract::extract_path(path, &limits).unwrap();
    let output = jsonl(&workbook, None, None, true, 64, &limits).unwrap();
    assert_eq!(output.last(), Some(&b'\n'));
    let records = records(&output);
    assert!(records.len() > 1);
    assert!(
        records
            .iter()
            .all(|line| line["file_hash"] == workbook.source.sha256.as_str())
    );

    limits.max_output_bytes = output.len() as u64;
    assert_eq!(
        jsonl(&workbook, None, None, true, 64, &limits).unwrap(),
        output
    );
    limits.max_output_bytes -= 1;
    assert!(matches!(
        jsonl(&workbook, None, None, true, 64, &limits),
        Err(ChunkError::Limit(error)) if error.resource == "chunk output bytes"
    ));
    limits.max_output_bytes -= 1;
    assert!(matches!(
        jsonl(&workbook, None, None, true, 64, &limits),
        Err(ChunkError::Limit(error)) if error.actual == output.len() as u64 - 1
    ));
    assert!(matches!(
        jsonl(&workbook, None, None, true, 3, &limits),
        Err(ChunkError::ChunkTooSmall)
    ));
    limits.max_processing_millis = 0;
    assert!(matches!(
        jsonl(&workbook, None, None, true, 64, &limits),
        Err(ChunkError::Limit(error)) if error.resource == "processing milliseconds"
    ));
}

#[test]
fn large_chunk_size_still_checks_budget_while_collecting_spans() {
    let mut workbook = workbook();
    let mut sheet = Sheet::new("sheet", "Sparse", 1, "part");
    for row in 1..=1_000 {
        sheet.cells.push(string(&format!("A{row}"), "x"));
    }
    workbook.sheets.push(sheet);
    let limits = Limits {
        max_output_bytes: 64,
        ..Limits::default()
    };
    let error = jsonl(&workbook, None, None, true, u64::MAX, &limits).unwrap_err();
    assert!(matches!(error, ChunkError::Limit(error) if error.resource == "chunk output bytes"));
}

#[test]
fn pages_use_exact_budgets_and_replay_past_oversized_records() {
    let mut workbook = workbook();
    let giant = "\n\"\\🙂".repeat(1_024);
    for (index, text) in ["first", "second", &giant, "last"].into_iter().enumerate() {
        let mut sheet = Sheet::new(format!("sheet{index}"), "Test", index as u32, "part");
        sheet.cells.push(string("A1", text));
        workbook.sheets.push(sheet);
    }
    let selection = ChunkSelection {
        sheet_id: None,
        range: None,
        include_hidden: true,
        chunk_bytes: 64 * 1024,
    };
    let page = |size, continuation, max_output_bytes| {
        page_json(
            &workbook,
            selection,
            ChunkPageRequest {
                page_size: NonZeroU64::new(size).unwrap(),
                continuation,
            },
            &Limits {
                max_output_bytes,
                ..Limits::default()
            },
        )
    };
    let normal_limit = Limits::default().max_output_bytes;
    let first = page(1, None, normal_limit).unwrap();
    assert_eq!(first.bytes.last(), Some(&b'\n'));
    let first_value: Value = serde_json::from_slice(&first.bytes).unwrap();
    assert_eq!(first_value["records"][0]["text"], "first");

    let at_limit = page(4, None, first.bytes.len() as u64).unwrap();
    assert_eq!(at_limit.bytes, first.bytes);
    assert!(matches!(
        page(4, None, first.bytes.len() as u64 - 1),
        Err(ChunkPageError::OutputLimit(_))
    ));
    assert!(matches!(
        page(1, None, first.bytes.len() as u64 - 1),
        Err(ChunkPageError::OutputLimit(_))
    ));

    let two = page(2, None, normal_limit).unwrap();
    let rollback_limit = two.bytes.len() as u64 - 1;
    assert_eq!(page(2, None, rollback_limit).unwrap().bytes, first.bytes);
    assert_eq!(page(4, None, rollback_limit).unwrap().bytes, first.bytes);

    let mut pager = ChunkPager::new(&workbook);
    let rolled_back = pager
        .page(
            selection,
            ChunkPageRequest {
                page_size: NonZeroU64::new(4).unwrap(),
                continuation: None,
            },
            &Limits {
                max_output_bytes: rollback_limit,
                ..Limits::default()
            },
        )
        .unwrap();
    assert_eq!(rolled_back.bytes, first.bytes);
    let continuation = first_value["continuation"].as_str().unwrap();
    let uppercase = format!("c1.{}", continuation[3..].to_ascii_uppercase());
    let request = ChunkPageRequest {
        page_size: NonZeroU64::MIN,
        continuation: Some(&uppercase),
    };
    assert!(matches!(
        pager.page(selection, request, &Limits { max_processing_millis: 0, ..Limits::default() }),
        Err(ChunkPageError::Chunk(ChunkError::Limit(error))) if error.resource == "processing milliseconds"
    ));
    let resumed = pager.page(selection, request, &Limits::default()).unwrap();
    assert_eq!(
        resumed.bytes,
        page(1, Some(&uppercase), normal_limit).unwrap().bytes
    );

    let through_giant = page(3, None, normal_limit).unwrap();
    let through_giant: Value = serde_json::from_slice(&through_giant.bytes).unwrap();
    assert_eq!(through_giant["records"][2]["text"], giant);
    let continuation = through_giant["continuation"].as_str();
    assert!(continuation.is_some());
    let last = page(1, continuation, normal_limit).unwrap();
    let last_value: Value = serde_json::from_slice(&last.bytes).unwrap();
    assert_eq!(last_value["records"][0]["text"], "last");
    assert_eq!(last_value["records"].as_array().unwrap().len(), 1);
    assert!(last_value["continuation"].is_null());
    assert_eq!(last.response_status, ResponseStatus::Complete);
    assert_eq!(
        page(1, continuation, last.bytes.len() as u64)
            .unwrap()
            .bytes,
        last.bytes
    );
    assert!(matches!(
        page(1, continuation, last.bytes.len() as u64 - 1),
        Err(ChunkPageError::OutputLimit(_))
    ));
}

#[test]
fn previous_chunk_presentation_continuation_requires_restart() {
    let mut workbook = workbook();
    let mut sheet = Sheet::new("sheet", "Labels", 1, "sheet-part");
    sheet.cells = vec![string("A1", "first"), string("A2", "later")];
    workbook.sheets.push(sheet);
    let selection = ChunkSelection {
        sheet_id: None,
        range: None,
        include_hidden: true,
        chunk_bytes: 5,
    };
    for (with_context, previous_hash) in [
        (
            false,
            "2d51e0e602d9ecba14770b14feaeb42867c2034e6aa1761f1fe4d223601452fe",
        ),
        (
            false,
            "a6d7fed0158cc69a50181a61707db5c517dfa1a2ee90a5b5e3f397e025043a6f",
        ),
        (
            true,
            "f487f9a69f4f0ead277f59f937c0d70ce6bdc344731635bdbe6953623b51cc1d",
        ),
        (
            true,
            "cfd14f35b7142e28adcfc08f6c22dd5ded12fd23d505301275cf4f7d488a4024",
        ),
        (
            true,
            "402e449c93a463edc524e2fa8feaab0eee8998fe23925f776e803a3b73a21667",
        ),
    ] {
        let previous = format!(
            "c1.{}.{previous_hash}.0000000000000001",
            workbook.source.sha256
        );
        assert!(matches!(
            ChunkPager::new(&workbook).page_with_options(
                selection,
                ChunkPageRequest {
                    page_size: NonZeroU64::MIN,
                    continuation: Some(&previous),
                },
                &Limits::default(),
                ChunkOptions {
                    with_context,
                    ..Default::default()
                },
            ),
            Err(ChunkPageError::ChangedRequest)
        ));
    }
}

fn contextual_records(book: &Workbook, chunk_bytes: u64) -> Vec<Value> {
    let bytes = jsonl_with_options(
        book,
        ChunkSelection {
            sheet_id: None,
            range: None,
            include_hidden: false,
            chunk_bytes,
        },
        &Limits::default(),
        ChunkOptions {
            with_context: true,
            ..Default::default()
        },
    )
    .unwrap();
    records(&bytes)
}

#[test]
fn wide_numeric_rows_headers_and_sparse_ratings_keep_their_coordinates() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Stats", 1, "part");
    for (column, value) in ('B'..='I').zip(["Year", "A", "B", "C", "D", "E", "F", "G"]) {
        sheet.cells.push(string(&format!("{column}1"), value));
    }
    sheet.cells.push(string("B2", "Year one"));
    for (column, value) in ('C'..='I').zip(1..=7) {
        sheet.cells.push(number(
            &format!("{column}2"),
            value as f64,
            &value.to_string(),
        ));
    }
    sheet
        .cells
        .extend([string("B3", "Score"), string("C3", "★"), string("E3", "☆")]);
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 512);
    let text = docs[0]["context_text"].as_str().unwrap();
    assert!(text.contains("B1=Year\tC1=A"), "{text}");
    assert!(text.contains("G2=5\tH2=6\tI2=7"), "{text}");
    assert!(
        text.contains("C3=\"★\"\nE3\t\"☆\"") && !text.contains("D3="),
        "{text}"
    );
    assert!(
        docs[0]["text"]
            .as_str()
            .unwrap()
            .contains("Year one\t1\t2\t3\t4\t5\t6\t7")
    );
}

#[test]
fn adjacent_literal_and_cached_numbers_keep_their_own_addresses_in_both_orders() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Subtotals", 1, "part");
    let cached = |address| {
        let mut cell = number(address, 1., "1");
        cell.formula = Some(Box::new(Formula {
            cache: CachedResult {
                raw: RawValue::Text("7".into()),
                value: Some(CellValue::Number(7.)),
                ..Default::default()
            },
            ..Default::default()
        }));
        cell
    };
    sheet.cells = vec![
        number("D1", 2., "2"),
        cached("E1"),
        cached("D2"),
        number("E2", 3., "3"),
        number("D3", 4., "4"),
        number("E3", 5., "5"),
    ];
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 512);
    let text = docs[0]["context_text"].as_str().unwrap();
    assert!(
        text.contains("D1=[literal number]2\tE1=[formula cache]7"),
        "{text}"
    );
    assert!(
        text.contains("D2=[formula cache]7\tE2=[literal number]3"),
        "{text}"
    );
    assert!(text.contains("D3:E3\t4\t5"), "{text}");
}

#[test]
fn sparse_links_bound_header_copies_and_stop_at_the_hint_budget() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Ledger", 1, "part");
    let long = "A".repeat(40);
    sheet.cells = vec![
        string("A1", "Day"),
        string("B1", "East"),
        string("C1", &long),
        string("A2", "Day1"),
        number("B2", 4., "4"),
        number("C2", 5., "5"),
    ];
    for row in 3..=150 {
        sheet.cells.push(string(&format!("A{row}"), "X"));
        sheet.cells.push(number(&format!("C{row}"), 8., "8"));
    }
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 4096);
    let text = docs[0]["context_text"].as_str().unwrap();
    assert_eq!(text.matches(&long).count(), 1);
    assert!(
        text.contains("[header?] (source cell C1)\n[value] 8 (source cell C3)"),
        "{text}"
    );
    assert_eq!(text.matches("[more labels omitted]").count(), 1);
    assert!(text.ends_with("C150\t8"), "{text}");
}

#[test]
fn duplicate_column_names_do_not_become_sparse_pairs() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Ledger", 1, "part");
    sheet.cells = vec![
        string("A1", "Month"),
        string("B1", "Amount"),
        string("C1", "Amount"),
        string("A2", "May"),
        number("B2", 10., "10"),
        number("C2", 20., "20"),
        string("A3", "June"),
        number("C3", 30., "30"),
    ];
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 512);
    let text = docs[0]["context_text"].as_str().unwrap();
    assert!(
        text.contains("C3\t30") && !text.contains("[header?"),
        "{text}"
    );
}

#[test]
fn month_and_payment_have_separate_sources_even_when_the_heading_is_on_another_page() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Dues", 1, "part");
    sheet.cells = vec![
        string("B3", "Member"),
        string("C3", "1월"),
        string("D3", "2월"),
        string("E3", "3월"),
        string("B4", "Ada"),
        number("C4", 10., "10"),
        number("D4", 11., "11"),
        number("E4", 12., "12"),
        string("B5", "Lee"),
        number("C5", 17., "17"),
        number("E5", 23., "23"),
    ];
    book.sheets.push(sheet);
    for limit in [12, 512] {
        let docs = contextual_records(&book, limit);
        let row = docs
            .iter()
            .find(|doc| {
                doc["cells"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["address"] == "E5")
            })
            .unwrap();
        let context = row["context_text"].as_str().unwrap();
        assert!(
            context.contains("[header?] \"3월\" (source cell E3)\n[value] 23 (source cell E5)"),
            "{context}"
        );
        let cells = row["cells"].as_array().unwrap();
        assert_eq!(cells.iter().any(|c| c["address"] == "E3"), limit == 512);
        assert!(!cells.iter().any(|c| c["address"] == "D5"));
        assert_eq!(span_text(row, cells.last().unwrap()), "23");
    }
}

#[test]
fn delimited_context_keeps_first_row_text_with_its_column_and_selection() {
    let book = extract::extract_delimited_bytes(
        "claim_id,출장지,amount_krw\n00047,서울,15800\n00051,부산,27500"
            .as_bytes()
            .to_vec(),
        &Limits::default(),
        extract::DelimitedFormat::Csv,
    )
    .unwrap();
    let rows = contextual_records(&book, 7);
    let amount = rows
        .iter()
        .find(|record| record["text"] == "27500")
        .unwrap();
    assert_eq!(
        amount["context_text"],
        "sheet \"CSV\"\nfirst row C1=\"amount_krw\"\nC3\t\"27500\""
    );
    assert_eq!(amount["cells"][0]["address"], "C3");
    assert_eq!(amount["cells"][0]["text_bytes"], serde_json::json!([0, 5]));
    assert_eq!(amount["cells"].as_array().unwrap().len(), 1);
    assert!(
        !rows[0]["context_text"]
            .as_str()
            .unwrap()
            .contains("first row")
    );

    let selected = |bounds| {
        records(
            &jsonl_with_options(
                &book,
                ChunkSelection {
                    sheet_id: Some("csv:1"),
                    range: Some(range(bounds)),
                    include_hidden: false,
                    chunk_bytes: 8,
                },
                &Limits::default(),
                ChunkOptions {
                    with_context: true,
                    ..Default::default()
                },
            )
            .unwrap(),
        )
    };
    let city = selected("B1:B3");
    let last = city.last().unwrap()["context_text"].as_str().unwrap();
    assert!(last.contains("first row B1=\"출장지\""));
    assert!(!last.contains("claim_id"));
    assert!(!last.contains("amount_krw"));
    for record in selected("A2:C3") {
        assert!(
            !record["context_text"]
                .as_str()
                .unwrap()
                .contains("first row")
        );
    }
}

#[test]
fn sparse_amounts_link_only_to_visible_headers_in_their_panel() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Ledger", 1, "part");
    sheet.cells = vec![
        string("A1", "Month"),
        string("B1", "Alex"),
        string("C1", "Blair"),
        string("A2", "May"),
        number("B2", 10., "10"),
        number("C2", 20., "20"),
        string("A3", "June"),
        number("C3", 30., "30"),
        string("A4", "July"),
        number("C4", 40., "40"),
    ];
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 512);
    let text = docs[0]["context_text"].as_str().unwrap();
    assert!(
        text.contains("[header?] \"Blair\" (source cell C1)\n[value] 30 (source cell C3)"),
        "{text}"
    );
    assert_eq!(text.matches("[header?").count(), 2);
    assert!(!docs[0]["text"].as_str().unwrap().contains("[header?"));
    let clipped = jsonl_with_options(
        &book,
        ChunkSelection {
            sheet_id: Some("sheet"),
            range: Some(range("A2:C4")),
            include_hidden: false,
            chunk_bytes: 512,
        },
        &Limits::default(),
        ChunkOptions {
            with_context: true,
            ..Default::default()
        },
    )
    .unwrap();
    let clipped = std::str::from_utf8(&clipped).unwrap();
    assert!(!clipped.contains("Blair") && !clipped.contains("[header?"));
    book.sheets[0].rows.push(RowMetadata {
        row: 1,
        hidden: true,
        ..Default::default()
    });
    let hidden = contextual_records(&book, 512);
    let hidden = hidden[0]["context_text"].as_str().unwrap();
    assert!(
        !hidden.contains("Blair") && !hidden.contains("[header?"),
        "{hidden}"
    );
}

#[test]
fn title_units_keep_the_source_and_do_not_rescale_mixed_rows() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Sales", 1, "part");
    sheet.merges.push(MergedRange::new(range("A1:C1")));
    sheet.cells = vec![
        string("A1", "매출 현황표(단위:천)"),
        string("A3", "Period"),
        string("B3", "East"),
        string("C3", "West"),
        string("A4", "Sales"),
        number("B4", 45., "45"),
        number("C4", 40., "40"),
        string("A5", "Ratio"),
        number("B5", 0.5, "0.5"),
        number("C5", 0.25, "0.25"),
    ];
    book.sheets.push(sheet);
    for size in [512, 20] {
        let docs = contextual_records(&book, size);
        let text = docs
            .iter()
            .find(|r| r["text"].as_str().unwrap().contains("45"))
            .unwrap()["context_text"]
            .as_str()
            .unwrap();
        assert!(text.contains("[title unit A1=\"천\"]"), "{text}");
        assert_eq!(text.matches("매출 현황표").count(), 1);
        assert!(text.contains("45") && !text.contains("45000"));
    }
    book.sheets[0].cells[0] = string("A1", "Sales (2025)");
    assert!(!format!("{:?}", contextual_records(&book, 512)).contains("[title unit"));
    book.sheets[0].cells[0] = string("A1", "Sales (Unit: USD)");
    book.sheets[0].rows.push(RowMetadata {
        row: 1,
        hidden: true,
        ..Default::default()
    });
    assert!(!format!("{:?}", contextual_records(&book, 512)).contains("USD"));
}

#[test]
fn vertical_merge_cites_its_anchor_only_on_relevant_rows_and_inside_selection() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Categories", 1, "part");
    sheet.merges.push(MergedRange::new(range("B2:B3")));
    sheet.cells = vec![
        string("A1", "ID"),
        string("B1", "Type"),
        string("C1", "Count"),
        number("A2", 1., "1"),
        string("B2", "GroupAlpha"),
        number("C2", 7., "7"),
        number("A3", 2., "2"),
        number("C3", 8888., "8888"),
        number("A4", 3., "3"),
        string("B4", "Other"),
        number("C4", 9999., "9999"),
    ];
    book.sheets.push(sheet);
    let local = contextual_records(&book, 512);
    let local = local[0]["context_text"].as_str().unwrap();
    assert!(local.contains("merge anchor B2 through row 3"), "{local}");
    assert!(local.contains("A2=1\tB2=GroupAlpha\tC2=7"), "{local}");
    assert_eq!(local.matches("GroupAlpha").count(), 1);
    let docs = contextual_records(&book, 10);
    let ctx = |value: &str| {
        docs.iter()
            .find(|r| r["text"].as_str().unwrap().contains(value))
            .unwrap()["context_text"]
            .as_str()
            .unwrap()
    };
    let row = ctx("8888");
    assert!(
        row.contains("[header?] \"Type\" (source cell B1)\n[merged label] \"GroupAlpha\" (source cell B2) through row 3")
            && !row.contains("\nB3=")
            && !row.contains("\tB3="),
        "{row}"
    );
    assert!(!ctx("9999").contains("GroupAlpha"));
    let selected = jsonl_with_options(
        &book,
        ChunkSelection {
            sheet_id: Some("sheet"),
            range: Some(range("A3:C4")),
            include_hidden: false,
            chunk_bytes: 10,
        },
        &Limits::default(),
        ChunkOptions {
            with_context: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        !std::str::from_utf8(&selected)
            .unwrap()
            .contains("GroupAlpha")
    );
    book.sheets[0].rows.push(RowMetadata {
        row: 2,
        hidden: true,
        ..Default::default()
    });
    assert!(!format!("{:?}", contextual_records(&book, 10)).contains("GroupAlpha"));
}

#[test]
fn merged_month_links_the_correct_rows_but_never_invents_cells() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Sales", 1, "part");
    for group in ["B14:B15", "B16:B18", "B19:B20"] {
        sheet.merges.push(MergedRange::new(range(group)));
    }
    sheet.cells = vec![
        string("B13", "Month"),
        string("C13", "Region"),
        string("D13", "Sales"),
        string("B14", "March"),
        string("C14", "Main"),
        number("D14", 100., "100"),
        string("C15", "Branch"),
        string("B16", "April"),
        string("C16", "Main"),
        number("D16", 4000., "4000"),
        string("C17", "Branch"),
        string("C18", "Overseas"),
        number("D18", 250., "250"),
        string("B19", "May"),
        string("C19", "Branch"),
        number("D19", 5000., "5000"),
        string("C20", "Overseas"),
    ];
    book.sheets.push(sheet);
    let mut docs = contextual_records(&book, 512);
    let text = docs[0]
        .as_object_mut()
        .unwrap()
        .remove("context_text")
        .unwrap();
    let text = text.as_str().unwrap();
    assert!(text.contains("[merged label B14] C15=Branch"), "{text}");
    assert!(text.contains("[merged label B16] C17=Branch"), "{text}");
    assert!(
        text.contains("[merged label B16] C18=Overseas\tD18=250"),
        "{text}"
    );
    assert!(text.contains("[merged label B19] C20=Overseas"), "{text}");
    assert_eq!(text.matches("[merged label ").count(), 4);
    assert_eq!(text.matches("April").count(), 1);
    assert!(!text.contains("B18="));
    let plain = jsonl(&book, None, None, false, 512, &Limits::default()).unwrap();
    assert_eq!(docs, records(&plain));
    let split = contextual_records(&book, 15);
    let split_text = split
        .iter()
        .find(|r| r["text"].as_str().unwrap().contains("Overseas"))
        .unwrap()["context_text"]
        .as_str()
        .unwrap();
    assert!(
        split_text.contains("[header?] \"Month\" (source cell B13)\n[merged label] \"April\" (source cell B16) through row 18"),
        "{split_text}"
    );
    assert!(
        split_text.contains("[merged label B16] C18=Overseas"),
        "{split_text}"
    );
    book.sheets[0].rows.push(RowMetadata {
        row: 16,
        hidden: true,
        ..Default::default()
    });
    let hidden = contextual_records(&book, 512);
    let text = hidden[0]["context_text"].as_str().unwrap();
    assert!(!text.contains("April") && !text.contains("[merged label B16]"));
}

#[test]
fn continuation_cites_the_group_and_heading_once_and_respects_selection() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Activities", 1, "part");
    sheet.merges.push(MergedRange::new(range("A2:A5")));
    sheet.cells = vec![
        string("A1", "Category"),
        string("B1", "Program"),
        string("C1", "Count"),
        string("A2", "Activities next year\nProposed"),
        string("B2", "Art"),
        number("C2", 7., "7"),
        string("B3", "Design"),
        number("C3", 6., "6"),
        string("B4", "Dance"),
        number("C4", 3., "3"),
        string("B5", "Golf"),
        number("C5", 1., "1"),
    ];
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 16);
    let last = docs.last().unwrap();
    let text = last["context_text"].as_str().unwrap();
    assert!(
        text.contains("[header?] \"Category\" (source cell A1)"),
        "{text}"
    );
    assert!(
        text.contains(
            "[merged label] \"Activities next year\\nProposed\" (source cell A2) through row 5"
        ),
        "{text}"
    );
    assert_eq!(text.matches("Activities next year").count(), 1);
    assert_eq!(text.matches("Category").count(), 1);
    assert!(
        !last["text"]
            .as_str()
            .unwrap()
            .contains("Activities next year")
    );
    let selected = jsonl_with_options(
        &book,
        ChunkSelection {
            sheet_id: Some("sheet"),
            range: Some(range("A2:C5")),
            include_hidden: false,
            chunk_bytes: 16,
        },
        &Limits::default(),
        ChunkOptions {
            with_context: true,
            ..Default::default()
        },
    )
    .unwrap();
    let clipped = records(&selected);
    let text = clipped.last().unwrap()["context_text"].as_str().unwrap();
    assert!(!text.contains("Category") && !text.contains("source cell A1"));
    assert!(
        text.contains("anchor A2=\"Activities next year\\nProposed\" through row 5"),
        "{text}"
    );
    book.sheets[0].rows.push(RowMetadata {
        row: 1,
        hidden: true,
        ..Default::default()
    });
    let hidden = contextual_records(&book, 16);
    assert!(
        hidden
            .iter()
            .all(|r| !r["context_text"].as_str().unwrap().contains("Category"))
    );
}

#[test]
fn clipped_multi_column_heading_cannot_become_a_group_header() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Regions", 1, "part");
    sheet.merges = vec![
        MergedRange::new(range("B1:C1")),
        MergedRange::new(range("B2:B4")),
    ];
    sheet.cells = vec![
        string("A1", "Count"),
        string("B1", "Details"),
        number("A2", 2., "2"),
        string("B2", "North"),
        string("C2", "Art"),
        number("A3", 12345., "12345"),
        string("C3", "Dance"),
        number("A4", 4., "4"),
        string("C4", "Design"),
        number("A5", 5., "5"),
        string("B5", "West"),
        string("C5", "Golf"),
    ];
    book.sheets.push(sheet);
    let bytes = jsonl_with_options(
        &book,
        ChunkSelection {
            sheet_id: Some("sheet"),
            range: Some(range("A1:B5")),
            include_hidden: false,
            chunk_bytes: 5,
        },
        &Limits::default(),
        ChunkOptions {
            with_context: true,
            ..Default::default()
        },
    )
    .unwrap();
    let docs = records(&bytes);
    let ctx = |value: &str| {
        docs.iter()
            .find(|r| r["text"].as_str().unwrap().contains(value))
            .unwrap()["context_text"]
            .as_str()
            .unwrap()
    };
    assert!(ctx("North").contains("B1=\"Details\""), "{}", ctx("North"));
    let text = ctx("12345");
    assert!(text.contains("anchor B2=\"North\" through row 4"), "{text}");
    assert!(
        !text.contains("Details") && !text.contains("source cell B1"),
        "{text}"
    );
}

#[test]
fn merged_row_links_stop_at_gaps_fragments_and_the_label_budget() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Teams", 1, "part");
    sheet.merges.push(MergedRange::new(range("A2:A180")));
    sheet.cells = vec![
        string("A1", "Group"),
        string("B1", "Name"),
        string("C1", "Count"),
        string("A2", "East"),
        string("B2", "Lead"),
        number("C2", 1., "1"),
        string("C3", "Gap"),
    ];
    for row in 4..=180 {
        sheet.cells.push(string(&format!("B{row}"), "Member"));
        sheet.cells.push(number(&format!("C{row}"), 2., "2"));
    }
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 4096);
    let text = docs[0]["context_text"].as_str().unwrap();
    assert!(text.contains("\nC3\tGap"), "{text}");
    assert!(text.contains("[merged label A2] B4=Member\tC4=2"));
    assert!(text.contains("[more labels omitted]"));
    assert_eq!(text.matches("Member").count(), 177);
    assert!(text.contains("B180:C180\tMember\t2"));
    let split = contextual_records(&book, 4);
    assert!(split.iter().all(|r| {
        !r["context_text"]
            .as_str()
            .unwrap()
            .contains("[merged label ")
    }));
}

#[test]
fn oversized_sheet_limits_hints_without_dropping_later_values() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Stats", 1, "part");
    sheet.cells = vec![
        string("A1", "Year"),
        string("B1", "Price change"),
        number("A2", 2015., "2015"),
        number("B2", 0.007, "0.007"),
        number("B130", 9999., "9999"),
    ];
    // Formatting-only records count against whole-sheet discovery.
    sheet.cells.extend(
        (131..100_132).map(|row| Cell::new(addr(&format!("A{row}")), StoredCell::default())),
    );
    book.sheets.push(sheet);
    assert!(untack_core::tables::suggest_tables(&book, &Default::default()).is_err());
    let docs = contextual_records(&book, 12);
    let find = |s: &str| {
        docs.iter()
            .find(|r| r["text"].as_str().unwrap().contains(s))
            .unwrap()["context_text"]
            .as_str()
            .unwrap()
    };
    assert!(find("0.007").contains("B1=\"Price change\""));
    assert!(find("9999").contains("[table hints limited to A1:DX128]"));
    assert!(!find("9999").contains("Price change"));
}

#[test]
fn neighbouring_values_do_not_bridge_a_break_in_the_local_table() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Panels", 1, "part");
    sheet.cells = vec![
        string("A1", "Key"),
        string("B1", "Value"),
        string("D1", "Country"),
        string("E1", "Population"),
        number("A2", 1., "1"),
        number("B2", 2., "2"),
        string("D2", "US"),
        number("E2", 3., "3"),
        number("A3", 4., "4"),
        number("B3", 5., "5"),
        number("A4", 6., "6"),
        number("B4", 7., "7"),
        string("D4", "Sport"),
        string("E4", "Medals"),
        number("A5", 8., "8"),
        number("B5", 9., "9"),
        string("D5", "Ski"),
        number("E5", 1234., "1234"),
    ];
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 12);
    let last = docs.last().unwrap()["context_text"].as_str().unwrap();
    assert!(
        last.contains("E4=\"Medals\"") && !last.contains("Population"),
        "{last}"
    );
}

#[test]
fn a_split_first_row_only_suppresses_labels_present_in_full() {
    let book = extract::extract_delimited_bytes(
        b"full_name,amount_krw,id\nA,22,3\nB,44,4".to_vec(),
        &Limits::default(),
        extract::DelimitedFormat::Csv,
    )
    .unwrap();
    let rows = contextual_records(&book, 12);
    let record = rows.iter().find(|r| r["text"] == "id\nA\t22\t3").unwrap();
    let context = record["context_text"].as_str().unwrap();
    assert!(context.contains("first row A1=\"full_name\" B1=\"amount_krw\""));
    assert!(!context.contains("C1=\"id\""));
    assert!(context.contains("C1\tid"));
}

#[test]
fn delimited_hints_skip_numbers_control_characters_and_unbounded_text() {
    let input = format!(
        "007\t\"two\nlines\"\t{}\tTitle\na\tb\tc\td",
        "x".repeat(129)
    );
    let book = extract::extract_delimited_bytes(
        input.into_bytes(),
        &Limits::default(),
        extract::DelimitedFormat::Tsv,
    )
    .unwrap();
    let rows = contextual_records(&book, 12);
    let last = rows.last().unwrap();
    assert_eq!(last["text"], "a\tb\tc\td");
    assert_eq!(
        last["context_text"],
        "sheet \"TSV\"\nfirst row D1=\"Title\"\nA2:D2\ta\tb\tc\td"
    );
}

#[test]
fn vertical_form_context_follows_the_adjacent_value_across_fragments() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Form", 1, "part");
    sheet.cells = vec![
        string("A1", "Staff count"),
        number("B1", 20., "20"),
        string("A2", "Opening balance"),
        number("B2", 10., "10"),
        string("A3", "Rent in dollars"),
        number("B3", 300000., "300000"),
        number("C3", 12345678901234., "12345678901234"),
    ];
    book.sheets.push(sheet);
    for size in [5, 11, 16] {
        let mut docs = contextual_records(&book, size);
        for doc in &mut docs {
            let context = doc.as_object_mut().unwrap().remove("context_text").unwrap();
            let text = context.as_str().unwrap();
            let cells = doc["cells"].as_array().unwrap();
            let rent = cells.iter().any(|c| c["address"] == "B3");
            assert_eq!(text.contains("A3=\"Rent in dollars\""), rent, "{text}");
            if rent {
                assert!(
                    !text.contains("Staff") && !text.contains("Opening"),
                    "{text}"
                );
            }
        }
        assert_eq!(
            docs,
            records(&jsonl(&book, None, None, false, size, &Limits::default()).unwrap())
        );
    }
    book.sheets[0].columns.push(ColumnMetadata {
        first: 1,
        last: 1,
        hidden: true,
        ..Default::default()
    });
    let visible = contextual_records(&book, 16);
    assert!(!visible.is_empty() && !format!("{visible:?}").contains("Rent"));
}

#[test]
fn alternating_form_context_stops_at_hidden_and_repeated_headers() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Accounts", 1, "part");
    sheet.cells = vec![
        string("A1", "Region"),
        string("B1", "Staff"),
        string("A2", "London"),
        number("B2", 20., "20"),
        string("A3", "Expense"),
        string("B3", "Budget"),
        string("A4", "Payroll"),
        number("B4", 1100., "1100"),
        string("A5", "Currency"),
        string("B5", "Percent"),
        string("A6", "USD"),
        number("B6", 87., "87"),
        string("A7", "Region"),
        string("B7", "Staff"),
        string("A8", "Berlin"),
        number("B8", 46., "46"),
    ];
    book.sheets.push(sheet);
    let mut two_panels = book.clone();
    two_panels.sheets[0].cells.truncate(8);
    let docs = contextual_records(&two_panels, 16);
    let last = docs.last().unwrap()["context_text"].as_str().unwrap();
    assert!(last.contains("Budget") && !last.contains("Staff"), "{last}");
    for hidden in [false, true] {
        if hidden {
            book.sheets[0].rows.push(RowMetadata {
                row: 3,
                hidden: true,
                ..Default::default()
            });
        }
        let docs = contextual_records(&book, 16);
        for (value, expected) in [
            ("London", "Staff"),
            ("Payroll", if hidden { "" } else { "Budget" }),
            ("USD", "Percent"),
            ("Berlin", "Staff"),
        ] {
            let text = docs
                .iter()
                .find(|doc| doc["text"].as_str().unwrap().contains(value))
                .unwrap()["context_text"]
                .as_str()
                .unwrap();
            for label in ["Staff", "Budget", "Percent"] {
                assert_eq!(text.contains(label), expected == label, "{text}");
            }
        }
    }
}

#[test]
fn one_text_record_in_a_numeric_column_cannot_replace_the_table_headings() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Accounts", 1, "part");
    sheet.cells = vec![
        string("A1", "Customer"),
        string("B1", "Balance"),
        string("A2", "Alice"),
        number("B2", 1500., "1500"),
        string("A3", "Bob"),
        string("B3", "Pending"),
        string("A4", "Carlos"),
        number("B4", 5500., "5500"),
        string("A5", "Danielle"),
        number("B5", 3500., "3500"),
    ];
    book.sheets.push(sheet);
    let rows = contextual_records(&book, 16);
    for record in rows.iter().skip(1) {
        let context = record["context_text"].as_str().unwrap();
        assert!(
            context.contains("A1=\"Customer\" B1=\"Balance\""),
            "{context}"
        );
        assert!(!context.contains("A3=\"Bob\""), "{context}");
        assert!(!context.contains("B3=\"Pending\""), "{context}");
    }
}

#[test]
fn percent_context_requires_an_unambiguous_number_format() {
    for (id, code, expected) in [
        (167, "0.0%", true),
        (168, "0.000%", true),
        (169, "0%", true),
        (170, r#"0.0"%""#, false),
        (171, r"0.0\%", false),
        (172, "0.0%;0", false),
        (173, "0%%", false),
        (10, "0.0", false),
    ] {
        let mut book = workbook();
        let mut sheet = Sheet::new("sheet", "Values", 1, "part");
        let mut cell = number("A1", 0.25, "0.25");
        cell.style = Some(CellStyle {
            number_format_id: Some(id),
            number_format_code: Some(code.into()),
            number_format_origin: NumberFormatOrigin::Custom,
            ..CellStyle::default()
        });
        sheet.cells.push(cell);
        book.sheets.push(sheet);
        let docs = contextual_records(&book, 16);
        let text = docs[0]["context_text"].as_str().unwrap();
        assert_eq!(
            text.contains("[percent fraction]0.25"),
            expected,
            "{code} {text}"
        );
        assert_eq!(docs[0]["text"], "0.25");
        assert_eq!(docs[0]["cells"][0]["number_format"]["code"], code);
    }
}

#[test]
fn unresolved_legacy_format_ids_do_not_imply_ooxml_percentages() {
    let mut book = workbook();
    book.format = DetectedFormat::BiffSpreadsheet;
    let mut sheet = Sheet::new("sheet", "Rates", 1, "part");
    for (address, id) in [("A1", 9), ("B1", 10)] {
        let mut cell = number(address, 0.25, "0.25");
        cell.style = Some(CellStyle {
            number_format_id: Some(id),
            ..Default::default()
        });
        sheet.cells.push(cell);
    }
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 64);
    let text = docs[0]["context_text"].as_str().unwrap();
    assert!(!text.contains("[percent fraction]") && !text.contains("[display]"));
    assert_eq!(docs[0]["cells"][0]["number_format"]["id"], 9);
    assert_eq!(docs[0]["cells"][1]["number_format"]["id"], 10);
}

#[test]
fn unresolved_style_inheritance_keeps_percent_evidence_without_interpreting_it() {
    let mut book = workbook();
    book.styles.cell_style_formats.push(CellFormat {
        number_format_id: Some(2),
        ..Default::default()
    });
    let mut sheet = Sheet::new("sheet", "Rates", 1, "part");
    for (address, base, apply) in [("A1", 0, None), ("B1", 0, Some(true)), ("C1", 42, None)] {
        let mut cell = number(address, 0.25, "0.25");
        cell.style = Some(CellStyle {
            number_format_id: Some(167),
            number_format_code: Some("0.0%".into()),
            number_format_origin: NumberFormatOrigin::Custom,
            xf_id: Some(base),
            apply_number_format: apply,
            ..Default::default()
        });
        sheet.cells.push(cell);
    }
    book.sheets.push(sheet);
    let records = contextual_records(&book, 32);
    assert!(
        records[0]["context_text"]
            .as_str()
            .unwrap()
            .ends_with("0.25\t[percent fraction]0.25\t0.25\n[display] B1=25.0%")
    );
    for span in records[0]["cells"].as_array().unwrap() {
        assert_eq!(
            span["number_format"],
            serde_json::json!({"id":167, "code":"0.0%"})
        );
    }
}

#[test]
fn table_context_keeps_spaced_titles_and_never_restores_a_hidden_header() {
    let mut book = workbook();
    book.extraction_status = ExtractionStatus::Partial;
    let mut sheet = Sheet::new("sheet", "Report", 1, "part");
    sheet.cells = vec![
        string("A1", "Quarterly report"),
        string("A3", "Item"),
        string("B3", "Price"),
        string("C3", "Secret"),
        string("A4", "001"),
        number("B4", 0.0, "0.00"),
        number("C4", 5.0, "5"),
        string("A5", "true"),
        number("B5", 2.0, "2"),
        number("C5", 7.0, "7"),
    ];
    sheet.columns.push(ColumnMetadata {
        first: 3,
        last: 3,
        hidden: true,
        ..Default::default()
    });
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 14);
    let row = docs
        .iter()
        .map(|d| d["context_text"].as_str().unwrap())
        .find(|t| t.contains("A4:B4"))
        .unwrap();
    assert!(
        row.contains("[partial extraction]") && row.contains("A1=\"Quarterly report\""),
        "{row}"
    );
    assert!(
        row.contains("B3=\"Price\"") && row.contains("\"001\"\t0.00"),
        "{row}"
    );
    assert!(!row.contains("Secret"));
    assert!(
        docs.iter()
            .any(|d| d["context_text"].as_str().unwrap().contains("\"true\""))
    );
    book.sheets[0].rows.push(RowMetadata {
        row: 1,
        hidden: true,
        ..Default::default()
    });
    assert!(!format!("{:?}", contextual_records(&book, 14)).contains("Quarterly report"));
}

#[test]
fn inference_limits_never_clip_the_underlying_values() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Report", 1, "part");
    sheet.cells = vec![
        string("A1", "Name"),
        string("B1", &"X".repeat(1100)),
        string("A2", "Line"),
        number("B2", 10.0, "10"),
        string("A3", "Line"),
        number("B3", 20.0, "20"),
    ];
    book.sheets.push(sheet);
    for (len, marker) in [
        (1100, "[more labels omitted]"),
        (4100, "[table hints unavailable]"),
    ] {
        book.sheets[0].cells[1] = string("B1", &"X".repeat(len));
        let docs = contextual_records(&book, 32);
        let last = docs.last().unwrap()["context_text"].as_str().unwrap();
        assert!(
            last.contains(marker) && last.contains("A3:B3\tLine\t20"),
            "{last}"
        );
        assert_eq!(
            docs.iter()
                .map(|d| d["text"].as_str().unwrap().matches('X').count())
                .sum::<usize>(),
            len
        );
    }
}

#[test]
fn context_keeps_parent_years_when_total_is_a_column_heading() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Years", 1, "part");
    sheet.merges = vec![
        MergedRange::new(range("B1:C1")),
        MergedRange::new(range("D1:E1")),
    ];
    sheet.cells = vec![
        string("A1", "구분"),
        string("B1", "2013년"),
        string("D1", "2014년"),
        string("F1", "총계"),
        string("B2", "상반기"),
        string("C2", "하반기"),
        string("D2", "상반기"),
        string("E2", "하반기"),
        string("A3", "부산"),
        number("B3", 1., "1"),
        number("C3", 2., "2"),
        number("D3", 3., "3"),
        number("E3", 4., "4"),
        number("F3", 10., "10"),
    ];
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 28);
    let last = docs.last().unwrap()["context_text"].as_str().unwrap();
    for hint in [
        "B1:C1=\"2013년\"",
        "C2=\"하반기\" D1:E1=\"2014년\"",
        "D1:E1=\"2014년\"",
        "C2=\"하반기\"",
        "E2=\"하반기\"",
        "F1=\"총계\"",
        "C3=2",
        "E3=4",
    ] {
        assert!(last.contains(hint), "{last}");
    }
    let bytes = jsonl_with_options(
        &book,
        ChunkSelection {
            sheet_id: Some("sheet"),
            range: Some(range("E1:F3")),
            include_hidden: false,
            chunk_bytes: 12,
        },
        &Limits::default(),
        ChunkOptions {
            with_context: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(!std::str::from_utf8(&bytes).unwrap().contains("2014년"));
}

#[test]
fn a_header_tail_cannot_replace_the_column_name_for_following_values() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Receipts", 1, "part");
    sheet.cells = vec![
        string("A1", "X"),
        string("B1", "LongHeaderRevenue"),
        string("A2", "A"),
        number("B2", 97., "97"),
        string("A3", "B"),
        number("B3", 33., "33"),
        string("A4", "X"),
        string("B4", "LongHeaderRevenue"),
        string("A5", "A"),
        number("B5", 11., "11"),
        string("A6", "B"),
        number("B6", 22., "22"),
    ];
    book.sheets.push(sheet);
    let passages = contextual_records(&book, 16);
    for address in ["B2", "B5"] {
        let record = passages
            .iter()
            .find(|record| {
                record["cells"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|cell| cell["address"] == address)
            })
            .unwrap();
        assert!(record["text"].as_str().unwrap().contains("nue\n"));
        assert!(
            record["context_text"]
                .as_str()
                .unwrap()
                .contains("B1=\"LongHeaderRevenue\""),
            "{record}"
        );
    }
}

#[test]
fn context_deduplicates_units_and_same_panel_repeated_headings() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Prices", 1, "part");
    sheet.cells = vec![
        string("A1", "Code"),
        string("B1", "금액(원)"),
        string("A2", "first long item"),
        number("B2", 5., "5"),
        string("A3", "Code"),
        string("B3", "금액(원)"),
        string("A4", "next"),
        number("B4", 6., "6"),
    ];
    book.sheets.push(sheet);
    let docs = contextual_records(&book, 27);
    for r in &docs {
        let text = r["context_text"].as_str().unwrap();
        assert_eq!(text.matches("금액(원)").count(), 1, "{text}");
    }
    assert!(docs.iter().any(|r| {
        r["context_text"]
            .as_str()
            .unwrap()
            .contains("B1=\"금액(원)\"")
    }));
    let last = docs.last().unwrap()["context_text"].as_str().unwrap();
    assert!(last.contains("A3:B3") && !last.contains("B1="), "{last}");
}

#[test]
fn addresses_pin_checkmarks_and_parallel_text_quantities_without_changing_source() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Sales", 1, "part");
    sheet.cells = vec![
        string("G5", "신품"),
        string("H5", "중고품"),
        string("I5", "폐품"),
        string("H6", "○"),
        string("E7", "개"),
        number("F7", 1., "1"),
        string("G7", "○"),
        string("B8", "물품"),
        string("C8", "3개"),
        string("D8", "5개"),
        string("E8", "7개"),
    ];
    book.sheets.push(sheet);
    let mut docs = contextual_records(&book, 512);
    let rich = docs[0]
        .as_object_mut()
        .unwrap()
        .remove("context_text")
        .unwrap();
    let text = rich.as_str().unwrap();
    assert!(
        text.contains("G7=\"○\"") && text.contains("D8=\"5개\""),
        "{text}"
    );
    assert_eq!(
        docs,
        records(&jsonl(&book, None, None, false, 512, &Limits::default()).unwrap())
    );
}

#[test]
fn total_or_note_rows_without_column_evidence_do_not_become_headers() {
    for marker in ["총계", "Note: forecast", "단위: 원"] {
        let mut book = workbook();
        let mut sheet = Sheet::new("sheet", "Costs", 1, "part");
        sheet.cells = vec![
            string("A1", marker),
            string("B1", "Summary"),
            string("C1", "Other"),
            string("A2", "Name"),
            string("B2", "Cost"),
            string("C2", "Area"),
            string("A3", "a"),
            number("B3", 123., "123"),
            string("C3", "east"),
        ];
        book.sheets.push(sheet);
        let docs = contextual_records(&book, 14);
        let row = docs.last().unwrap()["context_text"].as_str().unwrap();
        assert!(
            row.contains("B2=\"Cost\"") && !row.contains("B1=\"Summary\""),
            "{row}"
        );
    }
}

#[test]
fn annotation_pages_resume_inside_each_source_and_utf8_field() {
    let mut book = workbook();
    let mut sheet = Sheet::new("sheet", "Labels", 1, "part");
    let comment = |text: &str| Comment {
        text: text.into(),
        author: None,
        source_part: "notes".into(),
        rich_text: None,
    };
    let mut first = Cell::new(addr("B2"), StoredCell::default());
    first.comments = vec![comment("첫🙂"), comment("  "), comment("둘🙂")];
    let mut second = Cell::new(addr("B2"), StoredCell::default());
    second.comments.push(comment("셋🙂"));
    sheet.cells = vec![first, string("A1", "prefix"), second];
    for text in ["넷🙂", "다섯🙂"] {
        sheet.unattached_comments.push(UnattachedComment {
            address: addr("B2"),
            comment: comment(text),
        });
    }
    for text in ["여섯🙂", "일곱🙂"] {
        sheet.threaded_comments.push(
            serde_json::from_value(serde_json::json!({
                "source_part": "thread", "relationship_id": "r1", "range": "B2",
                "text": text, "mentions": [], "attributes": {}, "properties": []
            }))
            .unwrap(),
        );
    }
    let anchor = Some(range("A1:C3"));
    for (bounds, text) in [(None, "free🙂"), (anchor, "shape🙂")] {
        sheet.drawing_text.push(DrawingText {
            hidden: None,
            name: None,
            anchor: bounds,
            paragraphs: vec![text.into(), " ".into(), "next🙂".into()],
            source_part: "drawing".into(),
        });
    }
    for (name, description) in [("name🙂", "desc🙂"), ("same🙂", "same🙂")] {
        sheet.images.push(SheetImage {
            id: name.into(),
            name: Some(name.into()),
            description: Some(description.into()),
            drawing_part: "drawing".into(),
            anchor,
            ..Default::default()
        });
    }
    book.sheets.push(sheet);
    let limits = Limits::default();
    let options = ChunkOptions {
        with_context: true,
        include_pictures: true,
    };
    let mut pager = ChunkPager::new(&book);
    for bounds in [None, Some(range("B2"))] {
        let selection = ChunkSelection {
            sheet_id: Some("sheet"),
            range: bounds,
            include_hidden: false,
            chunk_bytes: 4,
        };
        let stream = records(&jsonl_with_options(&book, selection, &limits, options).unwrap());
        let mut token = None;
        let mut annotations = String::new();
        for record in stream {
            let request = ChunkPageRequest {
                page_size: NonZeroU64::MIN,
                continuation: token.as_deref(),
            };
            let page = pager
                .page_with_options(selection, request, &limits, options)
                .unwrap();
            let body: Value = serde_json::from_slice(&page.bytes).unwrap();
            assert_eq!(body["records"][0], record);
            if record.get("cells").is_none() {
                annotations.push_str(record["text"].as_str().unwrap());
            }
            token = body["continuation"].as_str().map(str::to_owned);
        }
        assert!(token.is_none());
        let free = if bounds.is_none() {
            "free🙂next🙂"
        } else {
            ""
        };
        assert_eq!(
            annotations,
            format!("첫🙂둘🙂셋🙂넷🙂다섯🙂여섯🙂일곱🙂{free}shape🙂next🙂name🙂desc🙂same🙂")
        );
    }
}
