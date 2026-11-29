//! Regressions reduced from original Apache POI and calamine XLSX fixtures.
//! The optional corpus test reads the pinned, unmodified public originals.

use std::{
    collections::BTreeMap,
    io::{Cursor, Write},
};
use untack_core::{
    content,
    extract::extract_bytes,
    limits::Limits,
    model::{CellValue, RawValue, Workbook},
    xml::parse_xml,
};
use zip::{ZipWriter, write::SimpleFileOptions};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn parts(body: &str) -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("[Content_Types].xml".into(), br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#.to_vec()),
        ("_rels/.rels".into(), format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="book" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#).into_bytes()),
        ("xl/workbook.xml".into(), format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Original" sheetId="1" r:id="sheet"/></sheets></workbook>"#).into_bytes()),
        ("xl/_rels/workbook.xml.rels".into(), format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="sheet" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="strings" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#).into_bytes()),
        ("xl/worksheets/sheet1.xml".into(), format!(r#"<worksheet xmlns="{MAIN}">{body}</worksheet>"#).into_bytes()),
        ("xl/sharedStrings.xml".into(), format!(r#"<sst xmlns="{MAIN}"><si><t>zero</t></si><si><t>one</t></si><si><t>two</t></si></sst>"#).into_bytes()),
    ])
}

fn zip(parts: BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in parts {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&body).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn workbook(body: &str) -> Workbook {
    extract_bytes(zip(parts(body)), &Limits::default()).unwrap()
}

#[test]
fn explicit_out_of_bounds_cells_and_merges_keep_valid_sheet_content() {
    let body = r#"<sheetData><row r="1"><c r="A1"><v>1</v></c><c r="A5000000000"><v>99</v></c><c><v>2</v></c><c r="XFE1"><v>99</v></c></row></sheetData><mergeCells count="3"><mergeCell ref="A1:B5000000000"/><mergeCell ref="B1:XFE1"/><mergeCell ref="XFE1:XFF1"/></mergeCells>"#;
    for book in [
        workbook(body),
        content::extract_saved_values_bytes(zip(parts(body)), &Limits::default())
            .unwrap()
            .workbook()
            .clone(),
    ] {
        let sheet = &book.sheets[0];
        assert_eq!(
            sheet
                .cells
                .iter()
                .map(|cell| cell.address.to_string())
                .collect::<Vec<_>>(),
            ["A1", "B1"]
        );
        assert_eq!(sheet.observed_bounds.unwrap().to_string(), "A1:B1");
        assert_eq!(
            sheet
                .merges
                .iter()
                .map(|merge| merge.range.to_string())
                .collect::<Vec<_>>(),
            ["A1:B1048576", "B1:XFD1"]
        );
        assert_eq!(
            sheet
                .diagnostics
                .iter()
                .map(|warning| warning.code.as_str())
                .collect::<Vec<_>>(),
            [
                "out_of_bounds_cell",
                "out_of_bounds_cell",
                "clipped_merge_range",
                "clipped_merge_range",
                "out_of_bounds_merge"
            ]
        );
    }

    let limits = Limits {
        max_cells: 3,
        ..Limits::default()
    };
    let error = extract_bytes(zip(parts(body)), &limits).unwrap_err();
    assert!(error.to_string().contains("cells"), "{error}");
}

#[test]
fn implicit_cells_follow_the_stored_column_after_skipped_explicit_references() {
    let body = r#"<sheetData>
      <row r="1"><c r="A1"><v>1</v></c><c r="XFE1"><v>90</v></c><c><v>91</v></c><c><v>92</v></c><c r="D1"><v>4</v></c><c><v>5</v></c></row>
      <row r="2"><c r="C5000000000"><v>93</v></c><c><v>6</v></c></row>
    </sheetData>"#;
    let input = zip(parts(body));
    let limits = Limits::default();
    let canonical = extract_bytes(input.clone(), &limits).unwrap();
    let compact = content::extract_saved_values_bytes(input.clone(), &limits).unwrap();
    for book in [&canonical, compact.workbook()] {
        let sheet = &book.sheets[0];
        assert_eq!(
            sheet
                .cells
                .iter()
                .map(|cell| (cell.address.to_string(), cell.stored.value.clone()))
                .collect::<Vec<_>>(),
            [("A1", 1.0), ("D1", 4.0), ("E1", 5.0), ("D2", 6.0)]
                .map(|(address, value)| (address.to_owned(), Some(CellValue::Number(value))))
        );
        assert_eq!(sheet.observed_bounds.unwrap().to_string(), "A1:E2");
        assert_eq!(
            sheet
                .diagnostics
                .iter()
                .filter(|warning| warning.code == "out_of_bounds_cell")
                .count(),
            4
        );
    }
    let limits = Limits {
        max_cells: 7,
        ..Limits::default()
    };
    assert!(matches!(
        extract_bytes(input, &limits),
        Err(untack_core::package::PackageError::Limit(limit)) if limit.resource == "cells"
    ));
}

#[test]
fn malformed_coordinate_syntax_does_not_trigger_bounds_recovery() {
    for body in [
        r#"<sheetData><row r="1"><c r="XFE?"/></row></sheetData>"#,
        r#"<mergeCells><mergeCell ref="A1:XFE0"/></mergeCells>"#,
        r#"<mergeCells><mergeCell ref="B2:A5000000000"/></mergeCells>"#,
    ] {
        let error = extract_bytes(zip(parts(body)), &Limits::default()).unwrap_err();
        assert!(
            error.to_string().contains("invalid cell"),
            "{body}: {error}"
        );
    }
}

#[test]
fn visible_only_evidence_skips_annotations_on_implicit_default_hidden_rows() {
    use untack_core::{
        chunks,
        query::{self, InspectRequest, QueryOptions, ReadRequest},
    };

    let limits = Limits::default();
    let scope = "A2:A4".parse().unwrap();
    for zero_height in [false, true] {
        let mut input = parts(&format!(
            r#"<sheetFormatPr defaultRowHeight="15" zeroHeight="{zero_height}"/><sheetData><row r="1"><c r="A1"><v>7</v></c></row><row r="3" hidden="0" ht="15" customHeight="1"/><row r="4" hidden="1"/></sheetData><hyperlinks><hyperlink ref="A2" location="A1"/></hyperlinks>"#
        ));
        input.insert(
            "xl/worksheets/_rels/sheet1.xml.rels".into(),
            format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="comments" Type="{REL}/comments" Target="../comments1.xml"/></Relationships>"#).into_bytes(),
        );
        input.insert(
            "xl/comments1.xml".into(),
            format!(r#"<comments xmlns="{MAIN}"><authors><author>Author</author></authors><commentList><comment ref="A2" authorId="0"><text><t>Implicit row</t></text></comment><comment ref="A3" authorId="0"><text><t>Explicit visible row</t></text></comment><comment ref="A4" authorId="0"><text><t>Explicit hidden row</t></text></comment></commentList></comments>"#).into_bytes(),
        );
        let book = extract_bytes(zip(input), &limits).unwrap();
        let sheet = &book.sheets[0];
        let chunk_records = |include_hidden| {
            let bytes = chunks::jsonl(
                &book,
                Some(&sheet.id),
                Some(scope),
                include_hidden,
                2048,
                &limits,
            )
            .unwrap();
            std::str::from_utf8(&bytes)
                .unwrap()
                .lines()
                .map(|line| {
                    let record: serde_json::Value = serde_json::from_str(line).unwrap();
                    (
                        record["address"].as_str().unwrap().to_owned(),
                        record["row_hidden"].as_bool().unwrap_or(false),
                    )
                })
                .collect::<Vec<_>>()
        };
        let expected = if zero_height {
            vec![("A3".to_owned(), false)]
        } else {
            vec![("A2".to_owned(), false), ("A3".to_owned(), false)]
        };
        assert_eq!(chunk_records(false), expected, "zeroHeight={zero_height}");
        assert_eq!(
            chunk_records(true),
            [
                ("A2".into(), zero_height),
                ("A3".into(), false),
                ("A4".into(), true)
            ]
        );
        assert_eq!(sheet.is_row_hidden(2), zero_height);
        assert!(!sheet.is_row_hidden(3));
        assert!(sheet.is_row_hidden(4));
        assert_eq!(sheet.rows.len(), 3);

        let options = QueryOptions {
            include_hidden: false,
            ..QueryOptions::default()
        };
        let read = query::read(
            &book,
            &ReadRequest {
                options: options.clone(),
                sheet: sheet.id.clone(),
                range: scope,
                cells_only: false,
            },
            &limits,
        )
        .unwrap();
        let annotation_sites: Vec<_> = read
            .items
            .iter()
            .filter(|item| matches!(item.kind.as_str(), "unattached_comment" | "hyperlink"))
            .map(|item| (item.kind.as_str(), item.source.range.unwrap().to_string()))
            .collect();
        if zero_height {
            assert_eq!(annotation_sites, [("unattached_comment", "A3".into())]);
        } else {
            assert_eq!(
                annotation_sites,
                [
                    ("hyperlink", "A2".into()),
                    ("unattached_comment", "A2".into()),
                    ("unattached_comment", "A3".into())
                ]
            );
        }
        let inspected = query::inspect(
            &book,
            &InspectRequest {
                options,
                preview_cells: 5,
            },
            &limits,
        )
        .unwrap();
        let sheet_item = inspected
            .items
            .iter()
            .find(|item| item.kind == "sheet")
            .unwrap();
        let canonical = serde_json::to_value(&book).unwrap();
        assert_eq!(
            canonical["sheets"][0]
                .get("rows_hidden_by_default")
                .and_then(serde_json::Value::as_bool),
            zero_height.then_some(true)
        );
        assert_eq!(
            sheet_item
                .data
                .get("rows_hidden_by_default")
                .and_then(serde_json::Value::as_bool),
            zero_height.then_some(true)
        );
    }
}

#[test]
fn omitted_row_indices_follow_effective_document_order_and_empty_rows() {
    let book = workbook(
        r#"<sheetData><row><c><v>1</v></c></row><row/><row><c><v>3</v></c></row><row r="8"><c><v>8</v></c></row><row><c><v>9</v></c></row><row r="4"><c><v>4</v></c></row><row><c><v>5</v></c></row></sheetData>"#,
    );
    let sheet = &book.sheets[0];
    assert_eq!(
        sheet.rows.iter().map(|r| r.row).collect::<Vec<_>>(),
        [1, 2, 3, 4, 5, 8, 9]
    );
    assert_eq!(
        sheet
            .cells
            .iter()
            .map(|c| c.address.to_string())
            .collect::<Vec<_>>(),
        ["A1", "A3", "A4", "A5", "A8", "A9"]
    );
    assert!(!sheet.rows[0].attributes.contains_key("r"));
    assert_eq!(sheet.observed_bounds.unwrap().to_string(), "A1:A9");
}

#[test]
fn compatibility_wrapped_rows_keep_their_place_between_streamed_rows() {
    let body = r#"<sheetData xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:future="urn:future"><row><c><v>1</v></c></row><mc:AlternateContent><mc:Choice Requires="future"><row r="99"><c><v>99</v></c></row></mc:Choice><mc:Fallback><row><c><v>2</v></c></row></mc:Fallback></mc:AlternateContent><row><c><v>3</v></c></row></sheetData>"#;
    let input = zip(parts(body));
    for book in [
        extract_bytes(input.clone(), &Limits::default()).unwrap(),
        content::extract_bytes(input, &Limits::default())
            .unwrap()
            .workbook()
            .clone(),
    ] {
        assert_eq!(
            book.sheets[0]
                .cells
                .iter()
                .map(|c| (c.address.to_string(), c.stored.value.clone()))
                .collect::<Vec<_>>(),
            [
                ("A1".into(), Some(CellValue::Number(1.0))),
                ("A2".into(), Some(CellValue::Number(2.0))),
                ("A3".into(), Some(CellValue::Number(3.0))),
            ]
        );
    }
}

#[test]
fn implicit_rows_still_enforce_bounds_duplicate_indices_and_containing_rows() {
    for (body, message) in [
        (
            r#"<row r="1048576"/><row><c/></row>"#,
            "row index out of bounds",
        ),
        (r#"<row r="2"/><row r="1"/><row/>"#, "duplicate row 2"),
        (r#"<row><c r="A7"/></row>"#, "outside containing row 1"),
    ] {
        let error = extract_bytes(
            zip(parts(&format!("<sheetData>{body}</sheetData>"))),
            &Limits::default(),
        )
        .unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }
    let limits = Limits {
        max_cells: 1,
        ..Limits::default()
    };
    assert!(
        extract_bytes(
            zip(parts(
                "<sheetData><row><c/></row><row><c/></row></sheetData>"
            )),
            &limits
        )
        .unwrap_err()
        .to_string()
        .contains("cells")
    );
}

#[test]
fn empty_shared_values_are_absent_and_never_resolve_to_index_zero() {
    let book = workbook(
        r#"<sheetData><row r="1"><c r="A1" t="s"><v/></c><c r="B1" t="s"/><c r="C1" t="s"><f>Example()</f><v/></c><c r="D1" t="s"><v>0</v></c></row></sheetData>"#,
    );
    let cells = &book.sheets[0].cells;
    assert_eq!(cells[0].stored.raw_value, RawValue::Empty);
    assert_eq!(cells[0].stored.value, None);
    assert_eq!(cells[1].stored.raw_value, RawValue::Missing);
    assert_eq!(cells[1].stored.value, None);
    let formula = cells[2].formula.as_ref().unwrap();
    assert_eq!(formula.cache.raw, RawValue::Empty);
    assert_eq!(formula.cache.value, None);
    assert_eq!(
        cells[3].stored.value,
        Some(CellValue::String("zero".into()))
    );
}

#[test]
fn scalar_whitespace_is_collapsed_without_changing_raw_value_or_string_text() {
    let book = workbook(
        r#"<sheetData><row r="1"><c r="A1" t="s"><v> 2&#xA;</v></c><c r="B1"><v>&#x9;1.25&#xA;</v></c><c r="C1" t="b"><v> true&#xD;</v></c><c r="D1" t="str"><v>  value  </v></c><c r="E1"><v>&#xA0;1&#xA0;</v></c></row></sheetData>"#,
    );
    let cells = &book.sheets[0].cells;
    assert_eq!(cells[0].stored.raw_value, RawValue::Text(" 2\n".into()));
    assert_eq!(cells[0].stored.value, Some(CellValue::String("two".into())));
    assert_eq!(cells[1].stored.raw_value, RawValue::Text("\t1.25\n".into()));
    assert_eq!(cells[1].stored.value, Some(CellValue::Number(1.25)));
    assert_eq!(cells[2].stored.value, Some(CellValue::Boolean(true)));
    assert_eq!(
        cells[3].stored.value,
        Some(CellValue::String("  value  ".into()))
    );
    assert!(matches!(
        cells[4].stored.value,
        Some(CellValue::Unsupported { .. })
    ));
}

#[test]
fn absent_inline_string_is_blank_and_stray_scalar_remains_explicit_evidence() {
    let book = workbook(
        r#"<sheetData><row r="1"><c r="A1" t="inlineStr"/><c r="B1" t="inlineStr"><is/></c><c r="C1" t="inlineStr"><v>scalar</v></c><c r="D1" t="inlineStr"><f>Example()</f><v>saved</v></c></row></sheetData>"#,
    );
    let sheet = &book.sheets[0];
    assert_eq!(sheet.cells[0].stored.value, None);
    assert_eq!(
        sheet.cells[1].stored.value,
        Some(CellValue::String(String::new()))
    );
    assert_eq!(
        sheet.cells[2].stored.value,
        Some(CellValue::Unsupported {
            storage_type: Some("inlineStr".into()),
            raw: Some("scalar".into())
        })
    );
    assert_eq!(
        sheet.cells[3].formula.as_ref().unwrap().cache.raw,
        RawValue::Text("saved".into())
    );
    assert_eq!(sheet.cells[3].formula.as_ref().unwrap().cache.value, None);
    assert!(
        sheet
            .diagnostics
            .iter()
            .any(|d| d.code == "inline_string_without_is")
    );
}

#[test]
fn invalid_boolean_text_is_retained_without_losing_other_cells_or_inventing_values() {
    let book = workbook(
        r#"<sheetData><row><c t="b"><v>00</v></c><c t="b"><v>banana</v></c><c t="b"><f>Example()</f><v>#REF!</v></c><c t="b"><v>1</v></c></row></sheetData>"#,
    );
    let sheet = &book.sheets[0];
    assert_eq!(sheet.cells[0].stored.raw_value, RawValue::Text("00".into()));
    assert_eq!(sheet.cells[0].stored.value, None);
    assert_eq!(
        sheet.cells[1].stored.raw_value,
        RawValue::Text("banana".into())
    );
    assert_eq!(sheet.cells[1].stored.value, None);
    assert_eq!(
        sheet.cells[2].formula.as_ref().unwrap().cache.raw,
        RawValue::Text("#REF!".into())
    );
    assert_eq!(sheet.cells[2].formula.as_ref().unwrap().cache.value, None);
    assert_eq!(sheet.cells[3].stored.value, Some(CellValue::Boolean(true)));
    assert_eq!(
        sheet
            .diagnostics
            .iter()
            .filter(|d| d.code == "invalid_boolean_value")
            .count(),
        3
    );
}

#[test]
fn invalid_style_attribute_is_retained_and_does_not_acquire_default_or_inherited_format() {
    let mut package = parts(
        r#"<cols><col min="1" max="2" style="1"/></cols><sheetData><row r="1" s="1" customFormat="1"><c r="A1" s=""><v>1</v></c><c r="B1" s="bogus"><v>2</v></c></row></sheetData>"#,
    );
    package.insert("xl/styles.xml".into(), format!(r#"<styleSheet xmlns="{MAIN}"><cellXfs><xf numFmtId="14"/><xf numFmtId="20"/></cellXfs></styleSheet>"#).into_bytes());
    let rels = String::from_utf8(package.remove("xl/_rels/workbook.xml.rels").unwrap()).unwrap().replace("</Relationships>", &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/></Relationships>"#));
    package.insert("xl/_rels/workbook.xml.rels".into(), rels.into_bytes());
    let book = extract_bytes(zip(package), &Limits::default()).unwrap();
    for (cell, original) in book.sheets[0].cells.iter().zip(["", "bogus"]) {
        let style = cell.style.as_ref().unwrap();
        assert_eq!(style.style_index_attribute.as_deref(), Some(original));
        assert_eq!(style.style_index, None);
        assert_eq!(style.number_format_id, None);
        assert_eq!(style.effective_number_format, None);
    }
}

#[test]
fn signed_zero_style_resolves_explicit_style_zero_without_a_diagnostic() {
    let mut package = parts(
        r#"<cols><col min="1" max="3" style="1"/></cols><sheetData><row r="1" s="1" customFormat="1"><c r="A1" s="-0"><v>1</v></c><c r="B1" s="&#x9; -000 &#xA;"><v>2</v></c><c r="C1" s="+00"><v>3</v></c></row></sheetData>"#,
    );
    package.insert("xl/styles.xml".into(), format!(r#"<styleSheet xmlns="{MAIN}"><cellXfs><xf numFmtId="14"/><xf numFmtId="20"/></cellXfs></styleSheet>"#).into_bytes());
    let rels = String::from_utf8(package.remove("xl/_rels/workbook.xml.rels").unwrap()).unwrap().replace("</Relationships>", &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/></Relationships>"#));
    package.insert("xl/_rels/workbook.xml.rels".into(), rels.into_bytes());
    let sheet = &extract_bytes(zip(package), &Limits::default())
        .unwrap()
        .sheets[0];
    for (cell, original) in sheet
        .cells
        .iter()
        .zip([Some("-0"), Some("\t -000 \n"), None])
    {
        let style = cell.style.as_ref().unwrap();
        assert_eq!(style.style_index, Some(0));
        assert_eq!(style.number_format_id, Some(14));
        assert_eq!(style.style_index_attribute.as_deref(), original);
    }
    assert!(
        !sheet
            .diagnostics
            .iter()
            .any(|entry| entry.code == "invalid_cell_style_attribute")
    );
}

#[test]
fn beta_spreadsheetml_uses_sst_item_records_and_reports_its_limited_projection() {
    let beta = untack_core::xml::BETA_SPREADSHEET_NS;
    let mut package = parts(
        r#"<sheetData><row r="1"><c r="A1" t="s"><v>2</v></c><c r="B1"><f>1+2</f><v>3</v></c></row></sheetData>"#,
    );
    for (name, bytes) in &mut package {
        if name.ends_with(".xml") {
            let text = String::from_utf8(bytes.clone())
                .unwrap()
                .replace(MAIN, beta);
            *bytes = if name == "xl/sharedStrings.xml" {
                text.replace("<si>", "<sstItem>")
                    .replace("</si>", "</sstItem>")
                    .into_bytes()
            } else {
                text.into_bytes()
            };
        }
    }
    let book = extract_bytes(zip(package), &Limits::default()).unwrap();
    assert_eq!(
        book.sheets[0].cells[0].stored.value,
        Some(CellValue::String("two".into()))
    );
    assert_eq!(
        book.sheets[0].cells[1]
            .formula
            .as_ref()
            .unwrap()
            .cache
            .value,
        Some(CellValue::Number(3.0))
    );
    assert!(
        book.diagnostics
            .iter()
            .any(|d| d.code == "pre_release_spreadsheetml")
    );
}

fn utf16(text: &str, little_endian: bool) -> Vec<u8> {
    let mut bytes = if little_endian {
        vec![0xff, 0xfe]
    } else {
        vec![0xfe, 0xff]
    };
    for unit in text.encode_utf16() {
        bytes.extend(if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        });
    }
    bytes
}

#[test]
fn utf16_parts_preserve_non_bmp_text_and_work_in_both_reader_paths() {
    for little_endian in [true, false] {
        let mut package = parts(
            r#"<sheetData><row><c t="inlineStr"><is><t>한글 😜 &amp; café</t></is></c></row></sheetData>"#,
        );
        for body in package.values_mut() {
            let text = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-16\"?>{}",
                std::str::from_utf8(body).unwrap()
            );
            *body = utf16(&text, little_endian);
        }
        let input = zip(package);
        let canonical = extract_bytes(input.clone(), &Limits::default()).unwrap();
        let compact = content::extract_bytes(input, &Limits::default()).unwrap();
        for book in [&canonical, compact.workbook()] {
            assert_eq!(
                book.sheets[0].cells[0].stored.value,
                Some(CellValue::String("한글 😜 & café".into()))
            );
        }
    }
}

#[test]
fn utf16_decoding_rejects_truncation_surrogate_errors_and_encoding_mismatches() {
    for bytes in [
        vec![0xff, 0xfe, b'<'],
        vec![0xff, 0xfe, 0x00, 0xd8],
        utf16("<?xml version=\"1.0\" encoding=\"UTF-8\"?><a/>", true),
        b"<?xml version=\"1.0\" encoding=\"UTF-16\"?><a/>".to_vec(),
    ] {
        assert!(parse_xml(&bytes, &Limits::default()).is_err());
    }
    let bytes = utf16("<a>한글 😜</a>", false);
    let limits = Limits {
        max_xml_part_bytes: bytes.len() as u64 - 1,
        ..Limits::default()
    };
    assert!(
        parse_xml(&bytes, &limits)
            .unwrap_err()
            .to_string()
            .contains("XML part bytes")
    );
}

#[test]
#[ignore = "requires the pinned unmodified public XLSX corpus in UNTACK_XLSX_CORPUS"]
fn original_public_fixtures_match_independently_recorded_values() {
    use sha2::{Digest, Sha256};
    let root = std::path::PathBuf::from(
        std::env::var_os("UNTACK_XLSX_CORPUS").expect("set UNTACK_XLSX_CORPUS"),
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("manifest.json")).unwrap()).unwrap();
    for (file, sheets, name, address, value) in [
        (
            "poi/InlineString.xlsx",
            1,
            "Sheet1",
            "A1",
            CellValue::String("😜more text".into()),
        ),
        (
            "poi/59746_NoRowNums.xlsx",
            1,
            "Features",
            "D2",
            CellValue::Number(644.24222),
        ),
        (
            "poi/56278.xlsx",
            10,
            "Market Rates",
            "A1",
            CellValue::String("Market Rates".into()),
        ),
        (
            "calamine/issue_261.xlsx",
            1,
            "Some Sheet",
            "A1",
            CellValue::String("String Value 32".into()),
        ),
        (
            "poi/bug69769.xlsx",
            1,
            "Tabelle1",
            "B2",
            CellValue::String("Mustermann".into()),
        ),
        (
            "calamine/empty_shared_string_value.xlsx",
            1,
            "Sheet1",
            "B3",
            CellValue::String("Berlin".into()),
        ),
        (
            "calamine/pivots.xlsx",
            6,
            "PivotSheet1",
            "A4",
            CellValue::String("yellow".into()),
        ),
    ] {
        let bytes = std::fs::read(root.join(file)).unwrap();
        let entry = manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == file)
            .unwrap();
        assert_eq!(
            hex::encode(Sha256::digest(&bytes)),
            entry["sha256"].as_str().unwrap(),
            "{file}"
        );
        let book = extract_bytes(bytes, &Limits::default()).unwrap();
        assert_eq!(book.sheets.len(), sheets, "{file}");
        let sheet = book.sheets.iter().find(|s| s.name == name).unwrap();
        assert_eq!(
            sheet.cell(address.parse().unwrap()).unwrap().stored.value,
            Some(value),
            "{file} {name}!{address}"
        );
    }
}
