use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    io::{Cursor, Read, Write},
    num::{NonZeroU32, NonZeroU64},
};
use untack_core::{
    chunks::{ChunkError, ChunkOptions, ChunkPageError},
    extract,
    limits::Limits,
    package::PackageError,
    query,
    spreadsheet::{self, OpenOptions, ProjectionError, ProjectionMode, Selection, Spreadsheet},
    xml::XmlError,
};

fn projection(book: &Spreadsheet, selection: Selection) -> Value {
    serde_json::from_slice(&book.bounded_json(selection, &Limits::default()).unwrap()).unwrap()
}

#[test]
fn compact_pages_keep_multibyte_fragments_labels_and_exact_output_limits() {
    let input = format!(
        "sku,name,note\nTag,{},tail\n,short,다음",
        "한🚀ab".repeat(18)
    );
    let limits = Limits::default();
    let mut book = spreadsheet::extract_delimited_bytes_with_options(
        input.into_bytes(),
        &limits,
        extract::DelimitedFormat::Csv,
        OpenOptions::default(),
    )
    .unwrap();
    let request = spreadsheet::ChunkRequest {
        sheet_index: Some(0),
        range: None,
        include_hidden: false,
        chunk_bytes: 12,
        options: ChunkOptions {
            with_context: true,
            include_pictures: false,
        },
    };
    let stream = book.chunks_jsonl(request, &limits).unwrap();
    let records: Vec<Value> = serde_json::Deserializer::from_slice(&stream)
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(records.iter().any(|r| r["cells"][0]["context"] == true));
    let size = NonZeroU64::MIN;
    let first = book.start_chunk_pages(request, size, &limits).unwrap();
    let mut budget = limits.clone();
    budget.max_output_bytes = first.bytes.len() as u64 - 1;
    assert!(matches!(
        book.start_chunk_pages(request, size, &budget),
        Err(ChunkPageError::OutputLimit(_))
    ));
    assert!(book.next_chunk_page().unwrap().is_none());
    budget.max_output_bytes += 1;
    assert_eq!(
        book.start_chunk_pages(request, size, &budget)
            .unwrap()
            .bytes,
        first.bytes
    );
    book.cancel_chunk_pages();
    assert!(book.next_chunk_page().unwrap().is_none());
    let mut page = book.start_chunk_pages(request, size, &limits).unwrap();
    for (index, record) in records.iter().enumerate() {
        let more = index + 1 < records.len();
        assert_eq!(page.bytes.last(), Some(&b'\n'));
        assert_eq!(
            serde_json::from_slice::<Value>(&page.bytes).unwrap(),
            json!({"records":[record], "more":more})
        );
        if more {
            page = book.next_chunk_page().unwrap().unwrap();
        }
    }
    assert!(book.next_chunk_page().unwrap().is_none());
    assert_eq!(book.chunks_jsonl(request, &limits).unwrap(), stream);
}

fn replace_parts(input: &[u8], replacements: &[(&str, &str)]) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(input)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let name = part.name().unwrap().into_owned();
        output
            .start_file(&name, zip::write::SimpleFileOptions::default())
            .unwrap();
        if let Some((_, text)) = replacements.iter().find(|(path, _)| *path == name) {
            output.write_all(text.as_bytes()).unwrap();
        } else {
            let mut bytes = Vec::new();
            part.read_to_end(&mut bytes).unwrap();
            output.write_all(&bytes).unwrap();
        }
    }
    output.finish().unwrap().into_inner()
}

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const SHEET_BODY: &str = r#"<sheetData><row r="1"><c r="A1"><v>7</v></c></row></sheetData>"#;

fn ooxml_with_sheet_bodies<'a>(sheets: impl IntoIterator<Item = Option<&'a str>>) -> Vec<u8> {
    ooxml_with_parts(sheets, &[])
}

fn ooxml_with_parts<'a>(
    sheets: impl IntoIterator<Item = Option<&'a str>>,
    parts: &[(&str, &str)],
) -> Vec<u8> {
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PACKAGE_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let mut workbook = format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets>"#);
    let mut relationships = format!(r#"<Relationships xmlns="{PACKAGE_REL}">"#);
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut add = |path: &str, data: &str| {
        archive
            .start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        archive.write_all(data.as_bytes()).unwrap();
    };
    for (index, body) in sheets.into_iter().enumerate() {
        let id = index + 1;
        let target = format!("worksheets/source{id}.xml");
        write!(
            workbook,
            r#"<sheet name="Sheet{id}" sheetId="{id}" r:id="sheet{id}"/>"#
        )
        .unwrap();
        write!(
            relationships,
            r#"<Relationship Id="sheet{id}" Type="{REL}/worksheet" Target="{target}"/>"#
        )
        .unwrap();
        if let Some(body) = body {
            add(
                &format!("xl/{target}"),
                &format!(r#"<worksheet xmlns="{MAIN}">{body}</worksheet>"#),
            );
        }
    }
    workbook.push_str("</sheets></workbook>");
    relationships.push_str("</Relationships>");
    add("xl/workbook.xml", &workbook);
    add("xl/_rels/workbook.xml.rels", &relationships);
    add(
        "_rels/.rels",
        &format!(
            r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="book" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
        ),
    );
    add(
        "[Content_Types].xml",
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#,
    );
    for (path, data) in parts {
        add(path, data);
    }
    archive.finish().unwrap().into_inner()
}

#[test]
fn snapshot_chunks_cite_selected_cells_and_preserve_recovery_slots() {
    let sparse = r#"<cols><col min="202" max="202" hidden="1"/></cols><sheetData>
        <row r="10001">
            <c r="GS10001" t="inlineStr"><is><t>금액 🚀</t></is></c>
            <c r="GT10001"><v>5</v></c>
        </row>
        <row r="10002" hidden="1"><c r="GS10002"><v>9</v></c></row>
    </sheetData>"#;
    let input = ooxml_with_sheet_bodies([Some(SHEET_BODY), None, Some(sparse)]);
    let hash = hex::encode(Sha256::digest(&input));
    let limits = Limits::default();
    let book = spreadsheet::extract_bytes_with_options(
        input,
        &limits,
        OpenOptions {
            recover_sheets: true,
            sheet_indices: Some(vec![1, 2]),
            ..OpenOptions::default()
        },
    )
    .unwrap();
    let chunks = |index, range, limits: &Limits| {
        book.chunks_jsonl(
            spreadsheet::ChunkRequest {
                sheet_index: index,
                range,
                include_hidden: false,
                chunk_bytes: 2048,
                options: ChunkOptions::default(),
            },
            limits,
        )
    };
    let bytes = chunks(None, None, &limits).unwrap();
    let record: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(record["file_hash"], hash);
    assert_eq!(record["extraction_status"], "partial");
    assert_eq!(record["sheet_id"], "sheet:3");
    assert_eq!(record["text"], "금액 🚀");
    assert_eq!(record["cells"][0]["address"], "GS10001");
    assert_eq!(
        record["cells"][0]["text_bytes"],
        json!([0, "금액 🚀".len()])
    );
    assert!(chunks(Some(0), None, &limits).unwrap().is_empty());
    assert!(chunks(Some(1), None, &limits).unwrap().is_empty());
    assert!(matches!(
        chunks(Some(3), None, &limits),
        Err(ChunkError::UnknownSheet(_))
    ));
    let range = Some("GS10001".parse().unwrap());
    assert!(matches!(
        chunks(None, range, &limits),
        Err(ChunkError::RangeRequiresSheet)
    ));
    let mut budget = limits;
    budget.max_output_bytes = bytes.len() as u64 - 1;
    assert!(
        chunks(Some(2), range, &budget)
            .unwrap_err()
            .is_output_limit()
    );
    budget.max_output_bytes += 1;
    assert_eq!(chunks(Some(2), range, &budget).unwrap(), bytes);
}

#[test]
fn sheet_limit_bounds_extraction_before_the_canonical_sheet_ceiling() {
    let input = ooxml_with_sheet_bodies(std::iter::repeat_n(Some(SHEET_BODY), 257));
    let limits = Limits::default();
    assert!(matches!(
        spreadsheet::extract_bytes(input.clone(), &limits, false),
        Err(PackageError::Limit(error)) if error.resource == "sheets"
    ));
    let options = OpenOptions {
        sheet_limit: NonZeroU32::new(100),
        ..OpenOptions::default()
    };
    let expected_hash = hex::encode(Sha256::digest(&input));
    let book = spreadsheet::extract_bytes_with_options(input, &limits, options.clone()).unwrap();
    let view = projection(&book, Selection::default());
    assert_eq!(view["file_hash"], expected_hash);
    assert_eq!(view["sheet_count"], 100);
    assert_eq!(view["sheets"].as_array().unwrap().len(), 100);
    assert_eq!(view["sheets"][99]["cells"][0][2], "7");
    assert_eq!(view["sheets"][99]["order"], 99);
    assert!(view["diagnostics"].as_array().unwrap().iter().any(|value| {
        value["code"] == "sheet_limit_reached"
            && value["message"].as_str().unwrap().contains("of 257")
    }));

    // The unselected part would fail if the package inventory parsed it again.
    let outside = ooxml_with_sheet_bodies([Some(SHEET_BODY), Some("</bogus>")]);
    let book = spreadsheet::extract_bytes_with_options(
        outside,
        &Limits {
            max_cells: 1,
            ..limits
        },
        OpenOptions {
            sheet_limit: NonZeroU32::new(1),
            ..options
        },
    )
    .unwrap();
    assert_eq!(projection(&book, Selection::default())["sheet_count"], 1);
}

#[test]
fn recovery_keeps_failed_slots_and_does_not_publish_partly_parsed_rows() {
    for (middle, code) in [
        (None, "missing_worksheet_part"),
        (
            Some(r#"<sheetData><row r="1"><c r="A1"><v>99</v></c></row></broken>"#),
            "malformed_worksheet_part",
        ),
        (
            Some(
                r#"<sheetData><row r="1"><c r="A1"><v>99</v></c></row></sheetData><mergeCells><mergeCell ref="A1:XFE0"/></mergeCells>"#,
            ),
            "malformed_worksheet_part",
        ),
        (
            Some(
                r#"<sheetData><row r="1"><c r="A1"><v>99</v></c></row></sheetData><hyperlinks/><hyperlinks/>"#,
            ),
            "malformed_worksheet_part",
        ),
    ] {
        let input = ooxml_with_sheet_bodies([Some(SHEET_BODY), middle, Some(SHEET_BODY)]);
        let limits = Limits::default();
        assert!(extract::extract_bytes(input.clone(), &limits).is_err());
        assert!(spreadsheet::extract_bytes(input.clone(), &limits, false).is_err());
        let expected_hash = hex::encode(Sha256::digest(&input));
        let book = spreadsheet::extract_bytes_with_options(
            input,
            &limits,
            OpenOptions {
                recover_sheets: true,
                ..OpenOptions::default()
            },
        )
        .unwrap();
        let view = projection(&book, Selection::default());
        assert_eq!(view["file_hash"], expected_hash);
        assert_eq!(view["sheet_count"], 3);
        assert_eq!(view["extraction_status"], "partial");
        assert_eq!(view["sheets"][1]["name"], "Sheet2");
        assert_eq!(view["sheets"][1]["order"], 1);
        assert_eq!(view["sheets"][1]["cells"], json!([]));
        assert!(view["sheets"][1]["observed_bounds"].is_null());
        assert_eq!(view["sheets"][1]["diagnostics"][0]["code"], code);
        let third = projection(
            &book,
            Selection {
                sheet_index: Some(2),
                ..Selection::default()
            },
        );
        assert_eq!(third["sheets"][0]["cells"][0][2], "7");
        assert_eq!(third["sheets"][0]["order"], 2);
    }
}

#[test]
fn recovering_only_unavailable_selected_sheets_keeps_their_slots() {
    const CORE: &str = r#"<coreProperties xmlns="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Budget</dc:title></coreProperties>"#;
    let limits = Limits::default();
    for (body, code) in [
        (None, "missing_worksheet_part"),
        (Some("</broken>"), "malformed_worksheet_part"),
    ] {
        let input = ooxml_with_parts([Some(SHEET_BODY), body], &[("docProps/core.xml", CORE)]);
        let book = spreadsheet::extract_bytes_with_options(
            input,
            &limits,
            OpenOptions {
                recover_sheets: true,
                sheet_indices: Some(vec![1]),
                ..OpenOptions::default()
            },
        )
        .unwrap();
        let view = projection(&book, Selection::default());
        assert_eq!(view["sheet_count"], 2);
        assert_eq!(view["core_properties"]["title"], "Budget");
        assert_eq!(view["extraction_status"], "partial");
        assert_eq!(view["sheets"][0]["cells"], json!([]));
        assert_eq!(view["sheets"][1]["order"], 1);
        assert_eq!(view["sheets"][1]["cells"], json!([]));
        assert_eq!(view["sheets"][1]["diagnostics"][0]["code"], code);
    }
}

#[test]
fn recovering_workbook_prefixed_sheet_targets_prefers_the_relative_part() {
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    const FALLBACK_TARGET: &str = "xl/worksheets/source1.xml";
    const STANDARD_TARGET: &str = "xl/xl/worksheets/source1.xml";
    const RECOVERY: &str = "recovered_worksheet_target";
    let limits = Limits::default();
    let rels = format!(
        r#"<Relationships xmlns="{PACKAGE}"><Relationship Id="sheet1" Type="{REL}/worksheet" Target="{FALLBACK_TARGET}"/><Relationship Id="sheet2" Type="{REL}/worksheet" Target="worksheets/source2.xml"/></Relationships>"#,
    );
    let standard_sheet = format!(
        r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1"><v>42</v></c></row></sheetData></worksheet>"#,
    );
    let standard_parts = [(STANDARD_TARGET, standard_sheet.as_str())];
    let read = |first_body, parts: &[(&str, &str)], sheet_indices| {
        let original = ooxml_with_parts([first_body, Some(SHEET_BODY)], parts);
        let input = replace_parts(&original, &[("xl/_rels/workbook.xml.rels", &rels)]);
        let book = spreadsheet::extract_bytes_with_options(
            input,
            &limits,
            OpenOptions {
                recover_sheets: true,
                sheet_indices,
                ..OpenOptions::default()
            },
        )
        .unwrap();
        projection(&book, Selection::default())
    };
    let recovered = read(Some(SHEET_BODY), &[], Some(vec![0, 1]));
    assert_eq!(recovered["sheets"][0]["cells"][0][2], "7");
    let warning = &recovered["sheets"][0]["diagnostics"][0];
    assert_eq!(warning["code"], RECOVERY);
    assert_eq!(warning["severity"], "warning");
    assert_eq!(warning["part"], FALLBACK_TARGET);
    assert_eq!(recovered["extraction_status"], "partial");

    let competing = read(Some(SHEET_BODY), &standard_parts, None);
    assert_eq!(competing["sheets"][0]["cells"][0][2], "42");
    assert_eq!(competing["sheets"][0]["diagnostics"], json!([]));

    let intact = read(None, &standard_parts, None);
    assert_eq!(intact["sheets"][0]["cells"][0][2], "42");
    assert_eq!(intact["sheets"][0]["diagnostics"], json!([]));
    assert_eq!(intact["extraction_status"], "complete_for_supported_scope");

    let skipped = read(Some(SHEET_BODY), &[], Some(vec![1]));
    assert_eq!(skipped["sheets"][0]["cells"], json!([]));
    assert_eq!(skipped["sheets"][0]["diagnostics"], json!([]));
    assert_eq!(skipped["sheets"][1]["cells"][0][2], "7");
    assert_eq!(skipped["extraction_status"], "complete_for_supported_scope");
}

#[test]
fn prefixed_sheet_recovery_never_borrows_another_sheets_part() {
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    const STANDARD: &str = "worksheets/sheet1.xml";
    const PREFIXED: &str = "xl/worksheets/sheet1.xml";
    let limits = Limits::default();
    let part = format!(r#"<worksheet xmlns="{MAIN}">{SHEET_BODY}</worksheet>"#);
    for (first_target, second_target, owner) in [
        (Some(STANDARD), PREFIXED, Some(0)),
        (Some(PREFIXED), STANDARD, Some(1)),
        (Some(PREFIXED), PREFIXED, None),
        (None, PREFIXED, None),
    ] {
        let original = ooxml_with_parts([None, None], &[("xl/worksheets/sheet1.xml", &part)]);
        let first = first_target.map_or_else(String::new, |target| {
            format!(r#"<Relationship Id="sheet1" Type="{REL}/worksheet" Target="{target}"/>"#)
        });
        let rels = format!(
            r#"<Relationships xmlns="{PACKAGE}">{first}<Relationship Id="sheet2" Type="{REL}/worksheet" Target="{second_target}"/></Relationships>"#,
        );
        let input = replace_parts(&original, &[("xl/_rels/workbook.xml.rels", &rels)]);
        for indices in [None, Some(vec![0]), Some(vec![1])] {
            let expected = owner.filter(|owner| {
                indices
                    .as_ref()
                    .is_none_or(|indices| indices.contains(owner))
            });
            let result = spreadsheet::extract_bytes_with_options(
                input.clone(),
                &limits,
                OpenOptions {
                    recover_sheets: true,
                    sheet_indices: indices.clone(),
                    ..OpenOptions::default()
                },
            );
            if indices.is_none() && owner.is_none() {
                assert!(matches!(
                    result,
                    Err(PackageError::MissingPart(_) | PackageError::MalformedPackage(_))
                ));
                continue;
            }
            let view = projection(&result.unwrap(), Selection::default());
            assert_eq!(view["sheet_count"], 2);
            for index in 0..2 {
                let sheet = &view["sheets"][index];
                if expected == Some(index as u32) {
                    assert_eq!(sheet["cells"][0][2], "7");
                } else {
                    assert_eq!(sheet["cells"], json!([]));
                    if indices
                        .as_ref()
                        .is_none_or(|indices| indices.contains(&(index as u32)))
                    {
                        assert!(sheet["diagnostics"].as_array().unwrap().iter().any(
                            |diagnostic| {
                                matches!(
                                    diagnostic["code"].as_str(),
                                    Some("missing_worksheet_part" | "missing_worksheet_binding")
                                )
                            }
                        ));
                    }
                }
            }
        }
    }
}

#[test]
fn missing_sheet_bindings_use_unclaimed_matching_canonical_parts() {
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let limits = Limits::default();
    for (attribute, link, id, first_target, expected) in [
        ("", true, 2, "source1", Some("84")),
        (r#"r:id="missing""#, true, 2, "source1", Some("84")),
        (r#"r:id="sheet2""#, false, 2, "source1", Some("84")),
        (r#"r:id="missing""#, true, 3, "source1", None),
        (r#"r:id="missing""#, true, 2, "sheet2", None),
    ] {
        let worksheet = format!(
            r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1"><v>84</v></c></row></sheetData></worksheet>"#
        );
        let input = ooxml_with_parts(
            [Some(SHEET_BODY), None],
            &[("xl/worksheets/sheet2.xml", &worksheet)],
        );
        let workbook = format!(
            r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="First" sheetId="1" r:id="sheet1"/><sheet name="Second" sheetId="{id}" {attribute}/></sheets></workbook>"#,
        );
        let second_link = if link {
            format!(
                r#"<Relationship Id="sheet2" Type="{REL}/worksheet" Target="worksheets/sheet2.xml"/>"#
            )
        } else {
            String::new()
        };
        let relationships = format!(
            r#"<Relationships xmlns="{PACKAGE}"><Relationship Id="sheet1" Type="{REL}/worksheet" Target="worksheets/{first_target}.xml"/>{second_link}</Relationships>"#,
        );
        let input = replace_parts(
            &input,
            &[
                ("xl/workbook.xml", &workbook),
                ("xl/_rels/workbook.xml.rels", &relationships),
            ],
        );
        assert!(spreadsheet::extract_bytes(input.clone(), &limits, false).is_err());
        for indices in [None, Some(vec![1])] {
            let book = spreadsheet::extract_bytes_with_options(
                input.clone(),
                &limits,
                OpenOptions {
                    recover_sheets: true,
                    sheet_indices: indices,
                    ..OpenOptions::default()
                },
            )
            .unwrap();
            let view = projection(&book, Selection::default());
            let selected = &view["sheets"][1];
            assert_eq!(view["sheet_count"], 2);
            assert_eq!(selected["order"], 1);
            if let Some(value) = expected {
                assert_eq!(selected["cells"][0][2], value);
            } else {
                assert_eq!(selected["cells"], json!([]));
                assert_eq!(
                    selected["diagnostics"][0]["code"],
                    "missing_worksheet_binding"
                );
            }
        }
    }
}

#[test]
fn missing_or_malformed_optional_sheet_parts_leave_readable_sheets() {
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let limits = Limits::default();
    for (kind, target) in [
        ("styles", "styles.xml"),
        ("sharedStrings", "sharedStrings.xml"),
        ("chartsheet", "chartsheets/chart.xml"),
    ] {
        let (id, sheets, code) = if kind == "chartsheet" {
            (
                "sheet2",
                vec![Some(SHEET_BODY), None],
                "unavailable_chartsheet_part",
            )
        } else {
            (
                "optional",
                vec![Some(SHEET_BODY)],
                "unavailable_workbook_resource",
            )
        };
        for malformed_part in [false, true] {
            let path = format!("xl/{target}");
            let parts = if malformed_part {
                vec![(path.as_str(), "<broken")]
            } else {
                Vec::new()
            };
            let original = ooxml_with_parts(sheets.iter().copied(), &parts);
            let relationships = format!(
                r#"<Relationships xmlns="{PACKAGE}"><Relationship Id="sheet1" Type="{REL}/worksheet" Target="worksheets/source1.xml"/><Relationship Id="{id}" Type="{REL}/{kind}" Target="{target}"/></Relationships>"#,
            );
            let input = replace_parts(&original, &[("xl/_rels/workbook.xml.rels", &relationships)]);
            assert!(spreadsheet::extract_bytes(input.clone(), &limits, false).is_err());
            let book = spreadsheet::extract_bytes_with_options(
                input,
                &limits,
                OpenOptions {
                    recover_sheets: true,
                    ..OpenOptions::default()
                },
            )
            .unwrap();
            let view = projection(&book, Selection::default());
            assert_eq!(view["sheets"][0]["cells"][0][2], "7");
            let diagnostics = if kind == "chartsheet" {
                &view["sheets"][1]["diagnostics"]
            } else {
                &view["diagnostics"]
            };
            assert!(
                diagnostics
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["code"] == code)
            );
        }
    }
}

#[test]
fn duplicate_optional_workbook_relationships_do_not_block_cells() {
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let limits = Limits::default();
    for kind in ["styles", "sharedStrings"] {
        let original = ooxml_with_parts(
            [Some(SHEET_BODY)],
            &[("xl/first.xml", "<broken"), ("xl/second.xml", "<broken")],
        );
        let relationships = format!(
            r#"<Relationships xmlns="{PACKAGE}"><Relationship Id="sheet1" Type="{REL}/worksheet" Target="worksheets/source1.xml"/><Relationship Id="first" Type="{REL}/{kind}" Target="first.xml"/><Relationship Id="second" Type="{REL}/{kind}" Target="second.xml"/></Relationships>"#,
        );
        let input = replace_parts(&original, &[("xl/_rels/workbook.xml.rels", &relationships)]);
        assert!(spreadsheet::extract_bytes(input.clone(), &limits, false).is_err());
        let book = spreadsheet::extract_bytes_with_options(
            input,
            &limits,
            OpenOptions {
                recover_sheets: true,
                ..OpenOptions::default()
            },
        )
        .unwrap();
        let view = projection(&book, Selection::default());
        assert_eq!(view["sheets"][0]["cells"][0][2], "7", "{kind}");
        assert_eq!(
            view["diagnostics"][0]["code"],
            "unavailable_workbook_resource"
        );
    }
}

#[test]
fn shared_string_cells_without_an_index_keep_empty_values() {
    let input = ooxml_with_sheet_bodies([Some(
        r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Visible</t></is></c><c r="B1" t="s"/><c r="C1" t="s"><v/></c></row></sheetData>"#,
    )]);
    let limits = Limits::default();
    let workbook = extract::extract_bytes(input.clone(), &limits).unwrap();
    let markdown = untack_core::export::markdown(&workbook, None, &limits).unwrap();
    assert_eq!(markdown.trim(), "## Sheet1\n\nVisible");
    let book = spreadsheet::extract_bytes(input, &limits, false).unwrap();
    let view = projection(&book, Selection::default());
    assert_eq!(view["sheets"][0]["cells"], json!([[1, 1, "Visible"]]));
}

#[test]
fn recovery_keeps_cells_without_following_external_sheet_or_comment_bindings() {
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let workbook_rels = format!(
        r#"<Relationships xmlns="{PACKAGE}"><Relationship Id="sheet1" Type="{REL}/worksheet" Target="worksheets/source1.xml"/><Relationship Id="sheet2" Type="{REL}/worksheet" TargetMode="External" Target="urn:unavailable-sheet"/></Relationships>"#,
    );
    let comment_rels = format!(
        r#"<Relationships xmlns="{PACKAGE}"><Relationship Id="note" Type="{REL}/comments" TargetMode="External" Target="urn:unavailable-notes"/></Relationships>"#,
    );
    let input = ooxml_with_parts(
        [Some(SHEET_BODY), None],
        &[("xl/worksheets/_rels/source1.xml.rels", &comment_rels)],
    );
    let input = replace_parts(&input, &[("xl/_rels/workbook.xml.rels", &workbook_rels)]);
    let limits = Limits::default();
    assert!(spreadsheet::extract_bytes(input.clone(), &limits, false).is_err());
    let book = spreadsheet::extract_bytes_with_options(
        input,
        &limits,
        OpenOptions {
            recover_sheets: true,
            ..OpenOptions::default()
        },
    )
    .unwrap();
    let view = projection(&book, Selection::default());
    assert_eq!(view["sheets"][0]["cells"][0][2], "7");
    assert_eq!(
        view["sheets"][0]["diagnostics"][0]["code"],
        "unavailable_sheet_comments"
    );
    assert_eq!(view["sheets"][1]["cells"], json!([]));
    assert_eq!(
        view["sheets"][1]["diagnostics"][0]["code"],
        "missing_worksheet_binding"
    );
}

#[test]
fn recovery_reports_bad_optional_dependencies_only_for_readable_owners() {
    const RELATIONSHIPS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="note" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="../comments1.xml"/></Relationships>"#;
    let parts = [
        ("xl/worksheets/_rels/source1.xml.rels", RELATIONSHIPS),
        ("xl/comments1.xml", "<comments>"),
        ("xl/worksheets/_rels/source2.xml.rels", RELATIONSHIPS),
    ];
    let options = OpenOptions {
        recover_sheets: true,
        ..OpenOptions::default()
    };
    let limits = Limits::default();
    let sheets = [Some("</broken>"), Some(SHEET_BODY)];

    let input = ooxml_with_parts(sheets, &parts[..2]);
    let book = spreadsheet::extract_bytes_with_options(input, &limits, options.clone()).unwrap();
    let view = projection(&book, Selection::default());
    assert_eq!(view["extraction_status"], "partial");
    assert_eq!(
        view["sheets"][0]["diagnostics"][0]["code"],
        "malformed_worksheet_part"
    );
    assert_eq!(view["sheets"][0]["cells"], json!([]));
    assert_eq!(view["sheets"][1]["cells"][0][2], "7");

    let shared = ooxml_with_parts(sheets, &parts);
    let book = spreadsheet::extract_bytes_with_options(shared, &limits, options).unwrap();
    let view = projection(&book, Selection::default());
    assert_eq!(view["sheets"][1]["cells"][0][2], "7");
    assert_eq!(
        view["sheets"][1]["diagnostics"][0]["code"],
        "unavailable_sheet_comments"
    );
}

#[test]
fn selecting_a_source_sheet_skips_broken_bindings_and_orphan_sheet_xml() {
    let input = ooxml_with_parts(
        [Some("</broken>"), Some(SHEET_BODY)],
        &[
            (
                "xl/worksheets/_rels/source1.xml.rels",
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="note" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="../comments1.xml"/></Relationships>"#,
            ),
            ("xl/comments1.xml", "<comments>"),
        ],
    );
    let workbook = format!(
        r#"<workbook xmlns="{MAIN}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Budget" sheetId="1" r:id="missing"/><sheet name="Ledger" sheetId="2" r:id="sheet2"/></sheets></workbook>"#,
    );
    let input = replace_parts(&input, &[("xl/workbook.xml", &workbook)]);
    let limits = Limits::default();
    assert!(spreadsheet::extract_bytes(input.clone(), &limits, false).is_err());
    let book = spreadsheet::extract_bytes_with_options(
        input.clone(),
        &limits,
        OpenOptions {
            sheet_indices: Some(vec![1]),
            ..OpenOptions::default()
        },
    )
    .unwrap();
    let view = projection(&book, Selection::default());
    assert_eq!(view["sheet_count"], 2);
    assert_eq!(view["sheets"][0]["name"], "Budget");
    assert_eq!(view["sheets"][0]["id"], "sheet:1");
    assert_eq!(view["sheets"][0]["cells"], json!([]));
    assert_eq!(view["sheets"][1]["name"], "Ledger");
    assert_eq!(view["sheets"][1]["order"], 1);
    assert_eq!(view["sheets"][1]["cells"][0][2], "7");
    let ledger = projection(
        &book,
        Selection {
            sheet_index: Some(1),
            ..Selection::default()
        },
    );
    assert_eq!(ledger["sheet_count"], 2);
    assert_eq!(ledger["sheets"][0]["order"], 1);
    assert!(
        spreadsheet::extract_bytes_with_options(
            input,
            &limits,
            OpenOptions {
                sheet_indices: Some(vec![0]),
                ..OpenOptions::default()
            },
        )
        .is_err()
    );
}

#[test]
fn selection_skips_detached_manifest_sheets_and_their_exclusive_parts() {
    let relationships = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="sheet2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/source2.xml"/></Relationships>"#;
    let comments_relationship = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="note" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="../comments1.xml"/></Relationships>"#;
    let options = OpenOptions {
        sheet_indices: Some(vec![1]),
        ..OpenOptions::default()
    };
    let limits = Limits::default();
    for (kind, omitted_body, related_body, expect_success) in [
        ("worksheet", "</broken>", "<comments/>", true),
        ("chartsheet", SHEET_BODY, "<comments>", true),
        ("unknown", "</broken>", "<comments/>", false),
    ] {
        let input = ooxml_with_parts(
            [Some(omitted_body), Some(SHEET_BODY)],
            &[
                (
                    "xl/worksheets/_rels/source1.xml.rels",
                    comments_relationship,
                ),
                ("xl/comments1.xml", related_body),
            ],
        );
        let manifest = format!(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/source1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.{kind}+xml"/></Types>"#,
        );
        let input = replace_parts(
            &input,
            &[
                ("[Content_Types].xml", &manifest),
                ("xl/_rels/workbook.xml.rels", relationships),
            ],
        );
        assert!(spreadsheet::extract_bytes(input.clone(), &limits, false).is_err());
        let result = spreadsheet::extract_bytes_with_options(input, &limits, options.clone());
        if expect_success {
            let view = projection(&result.unwrap(), Selection::default());
            assert_eq!(view["sheet_count"], 2);
            assert_eq!(view["sheets"][0]["cells"], json!([]));
            assert_eq!(view["sheets"][1]["cells"][0][2], "7");
        } else {
            assert!(matches!(
                result,
                Err(PackageError::Xml(XmlError::Malformed(_)))
            ));
        }
    }
}

#[test]
fn catalog_and_noncontiguous_selection_keep_source_order_and_cell_budgets() {
    let input = ooxml_with_sheet_bodies([
        Some(SHEET_BODY),
        Some("</broken>"),
        Some(SHEET_BODY),
        Some("</broken>"),
    ]);
    for (indices, max_cells, expected_cells) in [
        (vec![], 0, [0, 0, 0]),
        (vec![2, 0, 2, 3, u32::MAX], 2, [1, 0, 1]),
    ] {
        let book = spreadsheet::extract_bytes_with_options(
            input.clone(),
            &Limits {
                max_cells,
                ..Limits::default()
            },
            OpenOptions {
                sheet_indices: Some(indices),
                sheet_limit: NonZeroU32::new(3),
                ..OpenOptions::default()
            },
        )
        .unwrap();
        let view = projection(&book, Selection::default());
        assert_eq!(view["sheet_count"], 3);
        for (order, cells) in expected_cells.into_iter().enumerate() {
            let sheet = &view["sheets"][order];
            assert_eq!(sheet["order"], order);
            assert_eq!(sheet["name"], format!("Sheet{}", order + 1));
            assert_eq!(sheet["cells"].as_array().unwrap().len(), cells);
        }
    }
}

#[test]
fn recovery_keeps_cells_and_reports_malformed_hyperlink_anchors() {
    let input = ooxml_with_sheet_bodies([
        Some(SHEET_BODY),
        Some(
            r#"<sheetData><row r="1"><c r="A1"><v>99</v></c></row></sheetData><hyperlinks><hyperlink ref="A1:XFE0" location="A1"/><hyperlink ref="A1" location="A1"/></hyperlinks>"#,
        ),
    ]);
    let limits = Limits::default();
    assert!(extract::extract_bytes(input.clone(), &limits).is_err());
    assert!(spreadsheet::extract_bytes(input.clone(), &limits, false).is_err());
    let book = spreadsheet::extract_bytes_with_options(
        input,
        &limits,
        OpenOptions {
            recover_sheets: true,
            ..OpenOptions::default()
        },
    )
    .unwrap();
    let view = projection(&book, Selection::default());
    assert_eq!(view["extraction_status"], "partial");
    assert_eq!(view["sheets"][0]["cells"][0][2], "7");
    assert_eq!(view["sheets"][1]["cells"][0][2], "99");
    let links = view["sheets"][1]["hyperlinks"].as_array().unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["range"], "A1");
    assert_eq!(
        view["sheets"][1]["diagnostics"][0]["code"],
        "invalid_hyperlink_range"
    );
}

#[test]
fn recovery_returns_its_first_error_unless_a_supported_sheet_is_available() {
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const PACKAGE_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let original = ooxml_with_sheet_bodies([
        None,
        Some(r#"<mergeCells><mergeCell ref="A1:XFE0"/></mergeCells>"#),
        Some(""),
    ]);
    let options = OpenOptions {
        recover_sheets: true,
        ..OpenOptions::default()
    };
    let limits = Limits::default();
    for (kind, sheet) in [
        (
            "xlMacrosheet",
            r#"<macrosheet xmlns="http://schemas.microsoft.com/office/excel/2006/main"/>"#
                .to_owned(),
        ),
        ("chartsheet", format!(r#"<chartsheet xmlns="{MAIN}"/>"#)),
    ] {
        let rels = format!(
            r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="sheet1" Type="{REL}/worksheet" Target="worksheets/source1.xml"/><Relationship Id="sheet2" Type="{REL}/worksheet" Target="worksheets/source2.xml"/><Relationship Id="sheet3" Type="{REL}/{kind}" Target="worksheets/source3.xml"/></Relationships>"#
        );
        let input = replace_parts(
            &original,
            &[
                ("xl/_rels/workbook.xml.rels", &rels),
                ("xl/worksheets/source3.xml", &sheet),
            ],
        );
        let result = spreadsheet::extract_bytes_with_options(input, &limits, options.clone());
        if kind == "xlMacrosheet" {
            assert!(matches!(
                result,
                Err(PackageError::MissingPart(part)) if part == "xl/worksheets/source1.xml"
            ));
        } else {
            let book = projection(&result.unwrap(), Selection::default());
            assert_eq!(
                book["sheets"][0]["diagnostics"][0]["code"],
                "missing_worksheet_part"
            );
            assert_eq!(
                book["sheets"][1]["diagnostics"][0]["code"],
                "malformed_worksheet_part"
            );
            assert_eq!(book["sheets"][2]["order"], 2);
        }
    }
}

#[test]
fn recovery_propagates_resource_errors_and_requires_a_usable_sheet() {
    let options = OpenOptions {
        recover_sheets: true,
        ..OpenOptions::default()
    };
    let limits = Limits {
        max_cells: 1,
        ..Limits::default()
    };
    let input = ooxml_with_sheet_bodies([Some(SHEET_BODY), Some(SHEET_BODY)]);
    assert!(matches!(
        spreadsheet::extract_bytes_with_options(input, &limits, options.clone()),
        Err(PackageError::Limit(error)) if error.resource == "cells"
    ));
    let malformed = ooxml_with_sheet_bodies([Some("</broken>")]);
    assert!(matches!(
        spreadsheet::extract_bytes_with_options(malformed, &limits, options.clone()),
        Err(PackageError::Xml(XmlError::Malformed(_)))
    ));
    let forbidden = ooxml_with_sheet_bodies([Some(SHEET_BODY), Some("<!DOCTYPE worksheet>")]);
    assert!(matches!(
        spreadsheet::extract_bytes_with_options(forbidden, &limits, options.clone()),
        Err(PackageError::Xml(XmlError::Unsupported(_)))
    ));

    let related_part = replace_parts(
        include_bytes!("../../../fixtures/synthetic/agent-report.cell"),
        &[(
            "xl/comments1.xml",
            &format!(
                r#"<comments xmlns="{MAIN}"><commentList><comment ref="A1"/></commentList></comments>"#
            ),
        )],
    );
    let error = spreadsheet::extract_bytes(related_part.clone(), &Limits::default(), false)
        .err()
        .expect("strict extraction rejects the bad comments part");
    assert!(
        error.to_string().contains("comment has no text element"),
        "{error}"
    );
    let recovered =
        spreadsheet::extract_bytes_with_options(related_part, &Limits::default(), options).unwrap();
    let view = projection(&recovered, Selection::default());
    assert!(view["sheets"].as_array().unwrap().iter().any(|sheet| {
        !sheet["cells"].as_array().unwrap().is_empty()
            && sheet["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|diagnostic| diagnostic["code"] == "unavailable_sheet_comments")
    }));
}

#[test]
fn recovering_malformed_metadata_still_charges_compacted_cells() {
    let input = ooxml_with_sheet_bodies([
        Some(
            r#"<sheetFormatPr zeroHeight="invalid"/><sheetData><row r="1"><c r="A1"/><c r="B1"/></row></sheetData>"#,
        ),
        Some(SHEET_BODY),
    ]);
    let limits = Limits {
        max_cells: 2,
        ..Limits::default()
    };
    let options = OpenOptions {
        recover_sheets: true,
        ..OpenOptions::default()
    };
    assert!(matches!(
        spreadsheet::extract_bytes_with_options(input, &limits, options),
        Err(PackageError::Limit(error)) if error.resource == "cells"
    ));
}

#[test]
fn sparse_rows_caches_and_styles_keep_their_saved_values() {
    let original = include_bytes!("../../../fixtures/synthetic/cell-semantics.cell");
    let snapshot =
        spreadsheet::extract_bytes(original.to_vec(), &Limits::default(), false).unwrap();
    let book = projection(&snapshot, Selection::default());
    assert_eq!(book["schema_version"], 1);
    assert_eq!(book["date_system"], "excel1900");
    assert_eq!(book["sheet_count"], 1);
    let sheet = &book["sheets"][0];
    assert_eq!(sheet["part"], "xl/worksheets/sheet1.xml");
    assert_eq!(sheet["observed_bounds"], "A1:F8");
    let cells = sheet["cells"].as_array().unwrap();
    for expected in [
        json!([1,2,null,{"kind":"blank","formula":"1+1"}]),
        json!([1,3,"1",{"kind":"number"}]),
        json!([1,5,"#NULL!",{"kind":"error"}]),
        json!([2,2,"",{"formula":"\"\""}]),
        json!([2,6,"1900-02-28",{"kind":"number","raw":"59","number_format_id":14}]),
        json!([3, 1, ""]),
        json!([5,1,"true",{"kind":"boolean","raw":"1"}]),
        json!([8, 1, "한글"]),
        json!([8,2,null,{"kind":"blank","raw":"","formula":"NA()"}]),
    ] {
        assert!(
            cells.contains(&expected),
            "missing {expected} from {cells:?}"
        );
    }
    assert!(!cells.iter().any(|cell| cell[0] == 2 && cell[1] == 1));
    assert!(
        sheet["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|diagnostic| { diagnostic.get("source").is_none() })
    );
}

#[test]
fn metadata_and_cell_windows_keep_distinct_blank_and_unstored_coordinates() {
    let input = include_bytes!("../../../fixtures/synthetic/agent-report.cell");
    let comments = r#"<comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><authors><author>작성자</author></authors><commentList><comment ref="B4" authorId="0"><text><t>실험비</t></text></comment><comment ref="XFD1048576" authorId="0"><text><t>마지막</t></text></comment></commentList></comments>"#;
    let bytes = replace_parts(input, &[("xl/comments1.xml", comments)]);
    let snapshot = spreadsheet::extract_bytes(bytes, &Limits::default(), false).unwrap();
    let selection = Selection {
        sheet_index: Some(0),
        mode: ProjectionMode::Metadata,
        ..Default::default()
    };
    let metadata = projection(&snapshot, selection);
    let sheet = &metadata["sheets"][0];
    let catalog = projection(
        &snapshot,
        Selection {
            mode: ProjectionMode::Catalog,
            ..selection
        },
    );
    let slot = &catalog["sheets"][0];
    for key in ["id", "name", "order", "visibility", "observed_bounds"] {
        assert_eq!(slot[key], sheet[key]);
    }
    for key in [
        "cells",
        "comments",
        "hyperlinks",
        "drawing_text",
        "merges",
        "charts",
        "diagnostics",
    ] {
        assert_eq!(slot[key], json!([]));
    }
    assert_eq!(catalog["file_hash"], metadata["file_hash"]);
    assert_eq!(catalog["extraction_status"], metadata["extraction_status"]);
    assert_eq!(sheet["cells"], json!([]));
    assert_eq!(sheet["merges"], json!(["A1:D1"]));
    assert_eq!(sheet["hyperlinks"][0]["range"], "A12");
    assert_eq!(sheet["hyperlinks"][1]["location"], "'보관'!B2");
    assert_eq!(
        sheet["comments"],
        json!([
            {"address":"B4","author":"작성자","text":"실험비"},
            {"address":"XFD1048576","author":"작성자","text":"마지막"}
        ])
    );
    let window = projection(
        &snapshot,
        Selection {
            start_row: Some(1_048_576),
            ..selection
        },
    );
    let last = &window["sheets"][0];
    assert_eq!(
        last["comments"],
        json!([{"address":"XFD1048576","author":"작성자","text":"마지막"}])
    );
    assert_eq!(last["merges"], json!([]));
    assert_eq!(last["hyperlinks"], json!([]));
    let cells = projection(
        &snapshot,
        Selection {
            start_row: Some(4),
            end_row: Some(4),
            mode: ProjectionMode::Cells,
            ..selection
        },
    );
    assert_eq!(cells["sheets"][0]["comments"], json!([]));
    assert_eq!(cells["number_formats"], json!([]));
    assert!(
        cells["sheets"][0]["cells"]
            .as_array()
            .unwrap()
            .iter()
            .all(|cell| cell[0] == 4)
    );
    assert_eq!(cells["sheet_count"], metadata["sheet_count"]);
}

#[test]
fn compact_projections_distinguish_workbooks_with_the_same_sheet_ids() {
    let limits = Limits::default();
    let metadata = |input: &[u8]| {
        let expected_hash = hex::encode(Sha256::digest(input));
        let snapshot = spreadsheet::extract_bytes(input.to_vec(), &limits, false).unwrap();
        assert_eq!(
            projection(&snapshot, Selection::default())["file_hash"],
            expected_hash
        );
        let metadata = projection(
            &snapshot,
            Selection {
                mode: ProjectionMode::Metadata,
                ..Selection::default()
            },
        );
        assert_eq!(metadata["file_hash"], expected_hash);
        metadata
    };
    let first = metadata(include_bytes!(
        "../../../fixtures/synthetic/settlement.cell"
    ));
    let second = metadata(include_bytes!(
        "../../../fixtures/synthetic/sparse-bounds.cell"
    ));
    for index in 0..2 {
        assert_eq!(first["sheets"][index]["id"], second["sheets"][index]["id"]);
    }
    assert_ne!(first["file_hash"], second["file_hash"]);
}

#[test]
fn column_windows_recover_sparse_cells_with_original_coordinates() {
    let input = include_bytes!("../../../fixtures/synthetic/cell-semantics.cell");
    let expected_hash = hex::encode(Sha256::digest(input));
    let mut limits = Limits::default();
    let snapshot = spreadsheet::extract_bytes(input.to_vec(), &limits, false).unwrap();
    let selection = Selection {
        sheet_index: Some(0),
        start_row: Some(1),
        end_row: Some(3),
        mode: ProjectionMode::Cells,
    };
    let full = projection(&snapshot, selection);
    assert_eq!(full["file_hash"], expected_hash);
    let left = snapshot
        .bounded_json_in_columns(selection, 1..=3, &limits)
        .unwrap();
    let right = snapshot
        .bounded_json_in_columns(selection, 4..=untack_core::address::MAX_COLUMNS, &limits)
        .unwrap();
    let left_view: Value = serde_json::from_slice(&left).unwrap();
    let right_view: Value = serde_json::from_slice(&right).unwrap();
    let cells = full["sheets"][0]["cells"].as_array().unwrap();
    for (range, view) in [(1..=3, left_view), (4..=16_384, right_view)] {
        assert_eq!(view["file_hash"], expected_hash);
        let expected: Vec<_> = cells
            .iter()
            .filter(|cell| range.contains(&cell[1].as_u64().unwrap()))
            .collect();
        let sheet = &view["sheets"][0];
        assert!(!expected.is_empty());
        assert_eq!(sheet["cells"], json!(expected));
        assert_eq!(
            sheet["observed_bounds"],
            full["sheets"][0]["observed_bounds"]
        );
    }
    limits.max_output_bytes = left.len() as u64;
    assert!(matches!(
        snapshot.bounded_json(selection, &limits),
        Err(ProjectionError::OutputLimit)
    ));
    assert_eq!(
        snapshot
            .bounded_json_in_columns(selection, 1..=3, &limits)
            .unwrap(),
        left
    );
    limits.max_output_bytes -= 1;
    assert!(matches!(
        snapshot.bounded_json_in_columns(selection, 1..=3, &limits),
        Err(ProjectionError::OutputLimit)
    ));

    for invalid in [
        Selection::default(),
        Selection {
            mode: ProjectionMode::Metadata,
            ..selection
        },
    ] {
        assert!(matches!(
            snapshot.bounded_json_in_columns(invalid, 1..=3, &limits),
            Err(ProjectionError::ColumnSelection)
        ));
    }
    for invalid in [0..=2, 1..=16_385, std::ops::RangeInclusive::new(3, 2)] {
        assert!(matches!(
            snapshot.bounded_json_in_columns(selection, invalid, &limits),
            Err(ProjectionError::ColumnBounds)
        ));
    }
}

#[test]
fn column_windows_keep_inclusive_endpoints_across_sparse_rows() {
    let body = r#"
        <sheetData>
            <row r="1"><c r="C1"><v>13</v></c><c r="B1"><v>12</v></c></row>
            <row r="2"><c r="A2"><v>21</v></c><c r="B2"><v>22</v></c><c r="C2"><v>23</v></c></row>
            <row r="3"><c r="A3"><v>31</v></c><c r="B3"><v>32</v></c></row>
            <row r="5"><c r="A5"><v>51</v></c><c r="C5"><v>53</v></c></row>
            <row r="1048576"><c r="XFD1048576"><v>99</v></c></row>
        </sheetData>"#;
    let limits = Limits::default();
    let snapshot =
        spreadsheet::extract_bytes(ooxml_with_sheet_bodies([Some(body)]), &limits, false).unwrap();
    for (rows, columns, expected) in [
        (1..=1, 2..=2, json!([[1, 2, "12", {"kind": "number"}]])),
        (
            1..=3,
            2..=2,
            json!([
                [1, 2, "12", {"kind": "number"}],
                [2, 2, "22", {"kind": "number"}],
                [3, 2, "32", {"kind": "number"}]
            ]),
        ),
        (4..=5, 2..=2, json!([])),
        (5..=6, 2..=2, json!([])),
        (
            1_048_575..=1_048_576,
            16_384..=16_384,
            json!([[1_048_576, 16_384, "99", {"kind": "number"}]]),
        ),
    ] {
        let selection = Selection {
            sheet_index: Some(0),
            start_row: Some(*rows.start()),
            end_row: Some(*rows.end()),
            mode: ProjectionMode::Cells,
        };
        let bytes = snapshot
            .bounded_json_in_columns(selection, columns, &limits)
            .unwrap();
        let view: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(view["sheets"][0]["cells"], expected, "rows {rows:?}");
    }
}

#[test]
fn large_workbook_fits_default_projection_and_can_recover_from_a_smaller_cap() {
    let mut sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#.to_owned();
    for row in 1..=40_000 {
        write!(sheet, r#"<row r="{row}"><c r="A{row}"><v>{row}.00</v></c><c r="B{row}" t="inlineStr"><is><t>saved row</t></is></c></row>"#).unwrap();
    }
    sheet.push_str("</sheetData></worksheet>");
    let original = include_bytes!("../../../fixtures/synthetic/cell-semantics.cell");
    let input = replace_parts(original, &[("xl/worksheets/sheet1.xml", &sheet)]);
    let limits = Limits::default();
    let canonical = extract::extract_bytes(input.clone(), &limits).unwrap();
    assert_eq!(
        query::bounded_json(&canonical, limits.max_output_bytes)
            .unwrap_err()
            .code,
        "output_limit"
    );
    drop(canonical);

    let snapshot = spreadsheet::extract_bytes(input, &limits, false).unwrap();
    let all = snapshot
        .bounded_json(Selection::default(), &limits)
        .unwrap();
    let book: Value = serde_json::from_slice(&all).unwrap();
    assert_eq!(book["sheets"][0]["cells"].as_array().unwrap().len(), 80_000);
    assert_eq!(book["sheets"][0]["observed_bounds"], "A1:B40000");
    let mut tiny = Limits {
        max_output_bytes: 1_024,
        ..limits
    };
    assert!(matches!(
        snapshot.bounded_json(Selection::default(), &tiny),
        Err(ProjectionError::OutputLimit)
    ));
    let selection = Selection {
        sheet_index: Some(0),
        start_row: Some(39_999),
        mode: ProjectionMode::Cells,
        ..Default::default()
    };
    let tail = snapshot.bounded_json(selection, &tiny).unwrap();
    let book: Value = serde_json::from_slice(&tail).unwrap();
    assert_eq!(
        book["sheets"][0]["cells"],
        json!([
            [39_999,1,"39999.00",{"kind":"number"}], [39_999,2,"saved row"],
            [40_000,1,"40000.00",{"kind":"number"}], [40_000,2,"saved row"]
        ])
    );
    tiny.max_output_bytes = tail.len() as u64;
    assert_eq!(snapshot.bounded_json(selection, &tiny).unwrap(), tail);
    tiny.max_output_bytes -= 1;
    assert!(matches!(
        snapshot.bounded_json(selection, &tiny),
        Err(ProjectionError::OutputLimit)
    ));
}

#[test]
fn legacy_drawings_keep_saved_text_and_partial_status() {
    let bytes = include_bytes!("../../../fixtures/hancell/drawings-biff8.xls");
    let snapshot = spreadsheet::extract_bytes(bytes.to_vec(), &Limits::default(), true).unwrap();
    let book = projection(&snapshot, Selection::default());
    assert_eq!(book["format"], "biff8_spreadsheet");
    assert_eq!(book["extraction_status"], "partial");
    assert!(!book["coverage"].as_array().unwrap().is_empty());
    assert_eq!(
        book["sheets"][0]["drawing_text"][0]["paragraphs"],
        json!(["Review note", "한글 🚀"])
    );
}
