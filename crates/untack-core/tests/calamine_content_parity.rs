//! Independent content-reader parity checks against the canonical evidence reader.

use std::{
    collections::BTreeMap,
    io::{Cursor, Write},
    path::Path,
};
use untack_core::{content, export, extract, limits::Limits};
use zip::{ZipWriter, write::SimpleFileOptions};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn parts(body: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("[Content_Types].xml".into(), r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#.into()),
        ("_rels/.rels".into(), format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="book" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#)),
        ("xl/workbook.xml".into(), format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Parity" sheetId="1" r:id="sheet"/></sheets></workbook>"#)),
        ("xl/_rels/workbook.xml.rels".into(), format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="sheet" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#)),
        ("xl/worksheets/sheet1.xml".into(), format!(r#"<worksheet xmlns="{MAIN}" xmlns:r="{REL}">{body}</worksheet>"#)),
    ])
}

fn append(parts: &mut BTreeMap<String, String>, part: &str, end: &str, xml: &str) {
    let body = parts.get_mut(part).unwrap();
    *body = body.replace(end, &format!("{xml}{end}"));
}

fn bytes(parts: BTreeMap<String, String>) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in parts {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(body.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn parity(input: Vec<u8>) -> (String, content::ContentWorkbook) {
    let limits = Limits::default();
    let canonical = extract::extract_bytes(input.clone(), &limits).unwrap();
    let saved = content::extract_saved_values_bytes(input.clone(), &limits).unwrap();
    let projected = content::extract_bytes(input, &limits).unwrap();
    let expected = export::markdown(&canonical, None, &limits).unwrap();
    assert_eq!(
        export::markdown(saved.workbook(), None, &limits).unwrap(),
        expected
    );
    assert_eq!(saved.workbook().source, canonical.source);
    assert_eq!(
        saved.workbook().extraction_status,
        canonical.extraction_status
    );
    let actual = export::markdown(projected.workbook(), None, &limits).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(projected.workbook().source, canonical.source);
    assert_eq!(projected.workbook().date_system, canonical.date_system);
    assert_eq!(
        projected.workbook().extraction_status,
        canonical.extraction_status
    );
    (actual, projected)
}

#[test]
fn utf8_bom_preserves_values_around_an_omitted_blank() {
    let mut workbook = parts(
        r#"<sheetData><row r="1"><c r="A1"><v>17</v></c><c r="B1" /><c r="C1"><v>29</v></c></row></sheetData>"#,
    );
    workbook
        .get_mut("xl/worksheets/sheet1.xml")
        .unwrap()
        .insert(0, '\u{feff}');
    let (markdown, projected) = parity(bytes(workbook));
    assert_eq!(projected.report().omitted_blank_cells, 1);
    assert!(markdown.contains("17"));
    assert!(markdown.contains("29"));
}

#[test]
fn successful_synthetic_workbooks_keep_identical_content() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/synthetic");
    for name in [
        "cell-semantics",
        "date1904",
        "agent-report",
        "agent-tables",
        "hancell-styles",
        "sparse-bounds",
        "unsupported-features",
        "limit-text",
        "limit-entries",
    ] {
        parity(std::fs::read(root.join(format!("{name}.cell"))).unwrap());
    }
}

#[test]
fn raw_numbers_and_missing_empty_error_formula_caches_survive() {
    let (text, _) = parity(bytes(parts(
        r#"<sheetData>
        <row r="1"><c r="A1"><v>12345678901234567890</v></c><c r="B1"><v>0.000000000000000000</v></c><c r="C1"><v>1.234567890123456789E-10</v></c></row>
        <row r="2"><c r="A2"><f>SECRET_MISSING()</f></c><c r="B2" t="str"><f>SECRET_EMPTY()</f><v/></c><c r="C2"><f>SECRET_NUMERIC_EMPTY()</f><v/></c></row>
        <row r="3"><c r="A3" t="e"><f>SECRET_ERROR()</f><v>#FUTURE!</v></c><c r="B3" t="b"><v>0</v></c><c r="C3"><f>SECRET_ZERO()</f><v>-0.0000</v></c></row>
        <row r="4"><c r="A4" t="inlineStr"><is><t>  original text  </t></is></c><c r="B4" t="inlineStr"><is><t>_x0041__x005F_x0042_</t></is></c><c r="C4" t="inlineStr"><is><r><t>multi</t></r><r><t>line&#10;text</t></r></is></c></row>
        </sheetData>"#,
    )));
    for value in [
        "12345678901234567890",
        "0.000000000000000000",
        "1.234567890123456789E-10",
        "-0.0000",
        "#FUTURE!",
        "false",
        "  original text  ",
        r"A_x0042\_",
        "multiline<br>text",
    ] {
        assert!(text.contains(value), "missing {value}: {text}");
    }
    assert!(
        text.lines()
            .any(|line| line == r"\[Result unavailable]||\[Result unavailable]"),
        "missing and untyped empty caches should render a marker with an empty string between them: {text}"
    );
    assert!(!text.contains("SECRET_"));
}

#[test]
fn saved_value_projection_does_not_spend_text_budget_on_shared_derivations() {
    let mut body = format!(
        r#"<sheetData><row r="1"><c r="A1"><f t="shared" si="0" ref="A1:A100">IF(B1,"{}",0)</f><v>1.00</v></c></row>"#,
        "x".repeat(500)
    );
    for row in 2..=100 {
        body.push_str(&format!(
            r#"<row r="{row}"><c r="A{row}"><f t="shared" si="0"/><v>1.00</v></c></row>"#
        ));
    }
    body.push_str("</sheetData>");
    let input = bytes(parts(&body));
    let limited = Limits {
        max_decoded_text_bytes: 30_000,
        ..Limits::default()
    };
    for result in [
        extract::extract_bytes(input.clone(), &limited).map(|_| ()),
        content::extract_bytes(input.clone(), &limited).map(|_| ()),
    ] {
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("decoded model text bytes")
        );
    }
    let canonical = extract::extract_bytes(input.clone(), &Limits::default()).unwrap();
    let ordinary_content = content::extract_bytes(input.clone(), &Limits::default()).unwrap();
    assert!(
        ordinary_content.workbook().sheets[0].cells[1]
            .formula
            .as_ref()
            .unwrap()
            .derived_expression
            .is_some()
    );
    let saved = content::extract_saved_values_bytes(input, &limited).unwrap();
    assert!(saved.report().backend.ends_with("-saved-values"));
    assert_eq!(saved.workbook().source, canonical.source);
    let mut expected = canonical.sheets[0].cells.clone();
    for cell in &mut expected {
        cell.formula.as_mut().unwrap().derived_expression = None;
    }
    assert_eq!(saved.workbook().sheets[0].cells, expected);
    assert_eq!(
        export::markdown(saved.workbook(), None, &limited).unwrap(),
        export::markdown(&canonical, None, &limited).unwrap()
    );
    assert_eq!(
        export::markdown(saved.workbook(), None, &limited)
            .unwrap()
            .matches("1.00")
            .count(),
        100
    );
}

#[test]
fn saved_value_projection_keeps_formula_metadata_and_input_limit_failures() {
    let input = bytes(parts(
        r#"<sheetData><row r="1"><c r="A1"><f t="shared" si="9"/><v>1</v></c></row></sheetData>"#,
    ));
    let canonical = extract::extract_bytes(input.clone(), &Limits::default()).unwrap();
    let saved = content::extract_saved_values_bytes(input.clone(), &Limits::default()).unwrap();
    assert_eq!(saved.workbook().sheets, canonical.sheets);
    assert_eq!(
        saved.workbook().extraction_status,
        canonical.extraction_status
    );
    assert!(
        saved.workbook().sheets[0]
            .diagnostics
            .iter()
            .any(|d| d.code == "shared_formula_missing_anchor")
    );
    for limits in [
        Limits {
            max_input_bytes: 1,
            ..Limits::default()
        },
        Limits {
            max_cells: 0,
            ..Limits::default()
        },
        Limits {
            max_processing_millis: 0,
            ..Limits::default()
        },
    ] {
        assert!(content::extract_saved_values_bytes(input.clone(), &limits).is_err());
    }
}

#[test]
fn merged_covered_values_comment_and_link_only_cells_and_drawings_survive() {
    let mut package = parts(
        r#"<sheetData><row r="2"><c r="B2" t="inlineStr"><is><t>Anchor</t></is></c></row><row r="3"><c r="F3" t="inlineStr"><is><t>Covered value</t></is></c></row></sheetData>
        <mergeCells><mergeCell ref="B2:F4"/></mergeCells>
        <hyperlinks><hyperlink ref="H20" r:id="link" display="Link only" tooltip="Visit source"/></hyperlinks><drawing r:id="draw"/>"#,
    );
    package.insert("xl/worksheets/_rels/sheet1.xml.rels".into(), format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="comment" Type="{REL}/comments" Target="../comments1.xml"/><Relationship Id="link" Type="{REL}/hyperlink" Target="https://example.invalid/source" TargetMode="External"/><Relationship Id="draw" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#));
    package.insert("xl/comments1.xml".into(), format!(r#"<comments xmlns="{MAIN}"><authors><author>Kim</author></authors><commentList><comment ref="D9" authorId="0"><text><t>Comment only</t></text></comment></commentList></comments>"#));
    package.insert("xl/drawings/drawing1.xml".into(), r#"<x:wsDr xmlns:x="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><x:oneCellAnchor><x:from><x:col>1</x:col><x:row>2</x:row></x:from><x:sp><x:txBody><a:p><a:r><a:t>그림 안내문</a:t></a:r></a:p><a:p><a:fld><a:t>Field text</a:t></a:fld><a:br/><a:r><a:t>Next line</a:t></a:r></a:p></x:txBody></x:sp></x:oneCellAnchor></x:wsDr>"#.into());
    for stored_blank_records in [false, true] {
        let mut variant = package.clone();
        if stored_blank_records {
            append(
                &mut variant,
                "xl/worksheets/sheet1.xml",
                "</sheetData>",
                r#"<row r="9"><c r="D9"/></row><row r="20"><c r="H20"/></row>"#,
            );
        }
        let (text, projection) = parity(bytes(variant));
        for value in [
            "Anchor<br>Covered value",
            "Comment (Kim): Comment only",
            "Link only",
            "https://example.invalid/source",
            "Visit source",
            "그림 안내문",
            "Field text<br>Next line",
        ] {
            assert!(text.contains(value), "missing {value}: {text}");
        }
        assert_eq!(text.matches("Covered value").count(), 1);
        if stored_blank_records {
            assert_eq!(projection.report().omitted_blank_cells, 2);
        }
    }
}

#[test]
fn inherited_row_column_and_base_date_formats_and_epoch_survive() {
    for (epoch, first_day) in [("0", "1900-01-01"), ("1", "1904-01-02")] {
        let mut package = parts(
            r#"<cols><col min="1" max="3" style="1"/></cols><sheetData>
            <row r="1" s="2" customFormat="1"><c r="A1"><v>0.375</v></c><c r="B1" s="0"><v>0.375000</v></c></row>
            <row r="2"><c r="A2"><v>1</v></c><c r="B2" s="3"><v>1</v></c><c r="C2" s="0"><v>1.000</v></c></row>
            <row r="3" s="2" customFormat="0"><c r="A3"><v>1</v></c></row>
            </sheetData>"#,
        );
        append(
            &mut package,
            "xl/workbook.xml",
            "<sheets>",
            &format!(r#"<workbookPr date1904="{epoch}"/>"#),
        );
        append(
            &mut package,
            "xl/_rels/workbook.xml.rels",
            "</Relationships>",
            &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
        );
        package.insert("xl/styles.xml".into(), format!(r#"<styleSheet xmlns="{MAIN}"><numFmts><numFmt numFmtId="165" formatCode="000000"/></numFmts><cellStyleXfs><xf numFmtId="14"/></cellStyleXfs><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="20"/><xf numFmtId="165" xfId="0" applyNumberFormat="0"/></cellXfs></styleSheet>"#));
        let (text, _) = parity(bytes(package));
        assert_eq!(text.matches(first_day).count(), 3, "{text}");
        assert!(text.contains("09:00"));
        assert!(text.contains("0.375000"));
        assert!(text.contains("1.000"));
    }
}

#[test]
fn compact_reader_omits_only_blank_records_and_retains_original_bounds() {
    let (_, projection) = parity(bytes(parts(
        r#"<sheetData><row r="1"><c r="A1"/><c r="B1"><v>7.0000</v></c><c r="C1" t="str"><f>EMPTY()</f><v/></c></row><row r="1048576"><c r="XFD1048576"/></row></sheetData>"#,
    )));
    assert_eq!(projection.report().calamine_sheets, 0);
    assert_eq!(projection.report().omitted_blank_cells, 2);
    assert_eq!(projection.workbook().sheets[0].cells.len(), 2);
    assert_eq!(
        projection.workbook().sheets[0]
            .observed_bounds
            .unwrap()
            .to_string(),
        "A1:XFD1048576"
    );
}

#[test]
fn implicit_coordinates_and_alternate_content_keep_canonical_semantics() {
    for body in [
        r#"<sheetData><row r="3"><c><v>1</v></c><c r="D3"><v>4</v></c><c><v>5</v></c></row></sheetData>"#,
        r#"<sheetData><row r="4" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:future="urn:future"><c><v>1</v></c><mc:AlternateContent><mc:Choice Requires="future"><c r="Z4"><v>99</v></c></mc:Choice><mc:Fallback><c><v>2</v></c></mc:Fallback></mc:AlternateContent><c><v>3</v></c></row></sheetData>"#,
        r#"<sheetData><row r="1"><c r="A1" t="inlineStr" xmlns:x="urn:foreign"><is><t>visible</t></is><x:v>hidden</x:v></c></row></sheetData>"#,
    ] {
        let (_, projection) = parity(bytes(parts(body)));
        assert!(!projection.report().fallbacks.is_empty());
    }
}

#[test]
fn resource_limits_include_blank_records_before_compaction() {
    let input = bytes(parts(
        r#"<sheetData><row r="1"><c r="A1"/><c r="B1"/><c r="C1"/><c r="D1"><v>7</v></c></row></sheetData>"#,
    ));
    for limits in [
        Limits {
            max_cells: 3,
            ..Limits::default()
        },
        Limits {
            max_xml_nodes: 7,
            ..Limits::default()
        },
        Limits {
            max_xml_depth: 3,
            ..Limits::default()
        },
        Limits {
            max_xml_retained_bytes: 1,
            ..Limits::default()
        },
        Limits {
            max_decoded_text_bytes: 1,
            ..Limits::default()
        },
        Limits {
            max_xml_name_bytes: 1,
            ..Limits::default()
        },
        Limits {
            max_string_bytes: 1,
            ..Limits::default()
        },
        Limits {
            max_processing_millis: 0,
            ..Limits::default()
        },
    ] {
        assert!(
            extract::extract_bytes(input.clone(), &limits).is_err(),
            "canonical accepted {limits:?}"
        );
        assert!(
            content::extract_bytes(input.clone(), &limits).is_err(),
            "content accepted {limits:?}"
        );
    }
}

#[test]
fn malformed_blank_records_cannot_be_hidden_by_compaction() {
    for body in [
        r#"<sheetData><row r="1"><c r="A1"/><c r="A1"><v>2</v></c></row></sheetData>"#,
        r#"<sheetData><row r="1"><c r="A2"/></row></sheetData>"#,
        r#"<sheetData><row r="1"><c r="A0"/></row></sheetData>"#,
        r#"<sheetData><row r="1"><c r="A1" s="0" s="1"/></row></sheetData>"#,
        r#"<sheetData><row r="1"><c r="A1" r="B1"/></row></sheetData>"#,
        r#"<sheetData><row r="1"><c r="A1"/></sheetData>"#,
        r#"<sheetData><row r="1"><c r="A1"/></row>]]></sheetData>"#,
    ] {
        let input = bytes(parts(body));
        assert!(
            extract::extract_bytes(input.clone(), &Limits::default()).is_err(),
            "canonical accepted {body}"
        );
        assert!(
            content::extract_bytes(input, &Limits::default()).is_err(),
            "content accepted {body}"
        );
    }
}

#[test]
fn invalid_blank_styles_retain_original_evidence_and_diagnostics_in_content_reader() {
    use untack_core::model::CoverageStatus;
    for original in ["", "not-an-index"] {
        let input = bytes(parts(&format!(
            r#"<sheetData><row r="1"><c r="A1" s="{original}"/><c r="B1"><v>7</v></c></row></sheetData>"#
        )));
        let canonical = extract::extract_bytes(input.clone(), &Limits::default()).unwrap();
        let compact = content::extract_bytes(input, &Limits::default()).unwrap();
        assert_eq!(compact.report().omitted_blank_cells, 0);
        for book in [&canonical, compact.workbook()] {
            let sheet = &book.sheets[0];
            assert_eq!(sheet.cells.len(), 2);
            let style = sheet.cells[0].style.as_ref().unwrap();
            assert_eq!(style.style_index_attribute.as_deref(), Some(original));
            assert_eq!(style.style_index, None);
            assert_eq!(style.number_format_id, None);
            assert_eq!(style.effective_number_format, None);
            assert!(
                sheet
                    .diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.code == "invalid_cell_style_attribute")
            );
            assert!(
                book.coverage
                    .iter()
                    .any(|feature| feature.feature == "number_formats"
                        && feature.status == CoverageStatus::PresentButUnsupported)
            );
        }
    }
}

fn shared_string_parts(header: &str, values: &str) -> BTreeMap<String, String> {
    let mut package =
        parts(r#"<sheetData><row r="1"><c r="A1" t="s"><v>0</v></c></row></sheetData>"#);
    append(
        &mut package,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(
            r#"<Relationship Id="strings" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/>"#
        ),
    );
    package.insert(
        "xl/sharedStrings.xml".into(),
        format!(r#"<sst xmlns="{MAIN}" {header}>{values}</sst>"#),
    );
    package
}

fn append_sparse_blanks(package: &mut BTreeMap<String, String>) {
    let mut blanks = String::new();
    for column in 2..=4097 {
        let address = untack_core::address::CellAddress::new(1, column).unwrap();
        blanks.push_str(&format!(r#"<c r="{address}"/>"#));
    }
    append(package, "xl/worksheets/sheet1.xml", "</row>", &blanks);
}

#[test]
fn shared_string_allocation_hints_never_control_unbounded_reservation() {
    for hint in [
        "4294967295",
        "18446744073709551615",
        "18446744073709551616",
        "not-a-number",
        "-1",
    ] {
        let mut package = shared_string_parts(
            &format!(r#"uniqueCount="{hint}" count="4294967295""#),
            "<si><t>One actual string</t></si>",
        );
        append_sparse_blanks(&mut package);
        let (text, projection) = parity(bytes(package));
        assert!(text.contains("One actual string"));
        assert_eq!(projection.report().calamine_sheets, 0, "hint {hint}");
        assert!(!projection.report().fallbacks.is_empty(), "hint {hint}");
    }
}

#[test]
fn unlinked_initialization_parts_cannot_bypass_canonical_relationships() {
    for (name, payload) in [
        (
            "xl/sharedStrings.xml",
            format!(
                r#"<sst xmlns="{MAIN}" uniqueCount="4294967295"><si><t>Orphan string</t></si></sst>"#
            ),
        ),
        (
            "xl/styles.xml",
            format!(
                r#"<styleSheet xmlns="{MAIN}"><cellXfs count="4294967295"><xf numFmtId="14"/></cellXfs></styleSheet>"#
            ),
        ),
    ] {
        let mut package =
            parts(r#"<sheetData><row r="1"><c r="A1"><v>7.0000</v></c></row></sheetData>"#);
        package.insert(name.into(), payload);
        append_sparse_blanks(&mut package);
        let (text, projection) = parity(bytes(package));
        assert!(text.contains("7.0000"));
        assert_eq!(projection.report().calamine_sheets, 0, "{name}");
        assert!(!projection.report().fallbacks.is_empty(), "{name}");
    }
}

#[test]
fn actual_shared_string_limits_override_count_hints() {
    let limits = Limits {
        max_shared_strings: 1,
        ..Limits::default()
    };
    let mut package = shared_string_parts(r#"uniqueCount="4294967295""#, "<si><t>One</t></si>");
    append_sparse_blanks(&mut package);
    let one = bytes(package);
    let canonical = extract::extract_bytes(one.clone(), &limits).unwrap();
    let projection = content::extract_bytes(one, &limits).unwrap();
    assert_eq!(
        export::markdown(&canonical, None, &limits).unwrap(),
        export::markdown(projection.workbook(), None, &limits).unwrap(),
    );
    assert_eq!(projection.report().calamine_sheets, 0);
    let two = bytes(shared_string_parts(
        r#"uniqueCount="1""#,
        "<si><t>One</t></si><si><t>Two</t></si>",
    ));
    for result in [
        extract::extract_bytes(two.clone(), &limits).map(|_| ()),
        content::extract_bytes(two, &limits).map(|_| ()),
    ] {
        assert!(result.unwrap_err().to_string().contains("shared strings"));
    }
}

#[test]
fn invalid_style_count_hints_remain_advisory() {
    for hint in ["4294967295", "18446744073709551616", "not-a-number"] {
        let mut package =
            parts(r#"<sheetData><row r="1"><c r="A1" s="0"><v>7.0000</v></c></row></sheetData>"#);
        append(
            &mut package,
            "xl/_rels/workbook.xml.rels",
            "</Relationships>",
            &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
        );
        package.insert(
            "xl/styles.xml".into(),
            format!(r#"<styleSheet xmlns="{MAIN}"><cellXfs count="{hint}"><xf numFmtId="0"/></cellXfs></styleSheet>"#),
        );
        let (text, _) = parity(bytes(package));
        assert!(text.contains("7.0000"));
    }
}

#[test]
fn malformed_style_and_shared_string_headers_fail_without_secondary_reader_panics() {
    for xml in [
        format!(
            r#"<sst xmlns="{MAIN}" uniqueCount="1" uniqueCount="2"><si><t>Duplicate</t></si></sst>"#
        ),
        format!(r#"<sst xmlns="{MAIN}"><si><t>Unclosed</si></sst>"#),
        format!(r#"<wrong xmlns="{MAIN}"><si><t>Wrong root</t></si></wrong>"#),
    ] {
        let mut package = shared_string_parts("", "");
        package.insert("xl/sharedStrings.xml".into(), xml);
        let input = bytes(package);
        assert!(extract::extract_bytes(input.clone(), &Limits::default()).is_err());
        assert!(content::extract_bytes(input, &Limits::default()).is_err());
    }
    for xml in [
        format!(
            r#"<styleSheet xmlns="{MAIN}"><cellXfs><xf numFmtId="-1"/></cellXfs></styleSheet>"#
        ),
        format!(
            r#"<styleSheet xmlns="{MAIN}"><cellXfs><xf numFmtId="0" numFmtId="14"/></cellXfs></styleSheet>"#
        ),
    ] {
        let mut package =
            parts(r#"<sheetData><row r="1"><c r="A1"><v>7</v></c></row></sheetData>"#);
        append(
            &mut package,
            "xl/_rels/workbook.xml.rels",
            "</Relationships>",
            &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
        );
        package.insert("xl/styles.xml".into(), xml);
        let input = bytes(package);
        assert!(extract::extract_bytes(input.clone(), &Limits::default()).is_err());
        assert!(content::extract_bytes(input, &Limits::default()).is_err());
    }
}

#[test]
fn invalid_dimension_hints_cannot_panic_or_truncate_saved_content() {
    for hint in [
        "B2:A1",
        "A2:A1",
        "B1:A1",
        "ZZZZZZZZZZZZ1",
        "A99999999999999999",
        "A0",
        "A1:B2:C3",
    ] {
        let (text, projection) = parity(bytes(parts(&format!(
            r#"<dimension ref="{hint}"/><sheetData><row r="5"><c r="F5"><v>123.0000</v></c></row></sheetData>"#
        ))));
        assert!(text.contains("123.0000"), "hint {hint}");
        assert!(!projection.report().fallbacks.is_empty(), "hint {hint}");
    }
}

#[test]
fn all_blank_ambiguous_base_styles_keep_partial_status() {
    for attributes in [r#"r="A1""#, r#"r="A1" s="0""#] {
        let mut package = parts(&format!(
            r#"<sheetData><row r="1"><c {attributes}/></row></sheetData>"#
        ));
        append(
            &mut package,
            "xl/_rels/workbook.xml.rels",
            "</Relationships>",
            &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
        );
        package.insert(
            "xl/styles.xml".into(),
            format!(r#"<styleSheet xmlns="{MAIN}"><numFmts><numFmt numFmtId="165" formatCode="000000"/></numFmts><cellStyleXfs><xf numFmtId="14"/></cellStyleXfs><cellXfs><xf numFmtId="165" xfId="0"/></cellXfs></styleSheet>"#),
        );
        let (text, projection) = parity(bytes(package));
        assert_eq!(text, "## Parity\n\n");
        assert_eq!(
            projection.workbook().extraction_status,
            untack_core::model::ExtractionStatus::Partial
        );
        assert!(
            projection.workbook().sheets[0]
                .diagnostics
                .iter()
                .any(|d| d.code == "base_style_inheritance")
        );
    }
}

#[test]
fn omitted_blank_styles_obey_normalized_xml_attribute_limits() {
    let limits = Limits {
        max_string_bytes: 301,
        ..Limits::default()
    };
    for (padding, fits) in [
        (" ".repeat(300), true),
        ("\r\n".repeat(300), true),
        ("\r\n".repeat(301), false),
    ] {
        let mut package = parts(&format!(
            r#"<sheetData><row r="1"><c r="A1" s="0{padding}"/><c r="B1"><v>42</v></c></row></sheetData>"#,
        ));
        append(
            &mut package,
            "xl/_rels/workbook.xml.rels",
            "</Relationships>",
            &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
        );
        package.insert(
            "xl/styles.xml".into(),
            format!(
                r#"<styleSheet xmlns="{MAIN}"><cellXfs><xf numFmtId="0"/></cellXfs></styleSheet>"#
            ),
        );
        let input = bytes(package);
        let canonical = extract::extract_bytes(input.clone(), &limits);
        let projected = content::extract_saved_values_bytes(input, &limits);
        if fits {
            let canonical = canonical.unwrap();
            let projected = projected.unwrap();
            assert_eq!(projected.report().omitted_blank_cells, 1);
            assert_eq!(
                export::markdown(projected.workbook(), None, &limits).unwrap(),
                export::markdown(&canonical, None, &limits).unwrap(),
            );
        } else {
            assert!(
                canonical
                    .unwrap_err()
                    .to_string()
                    .contains("XML attribute bytes: 302 > 301")
            );
            assert!(
                projected
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("XML attribute bytes: 302 > 301")
            );
        }
    }
}

#[test]
fn all_blank_conflicting_column_and_invalid_row_styles_keep_partial_status() {
    for body in [
        r#"<cols><col min="1" max="2" style="0"/><col min="2" max="3" style="1"/></cols><sheetData><row r="1"><c r="B1"/></row></sheetData>"#,
        r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:future="urn:future">
            <mc:Choice Requires="future"><future:layout/></mc:Choice>
            <mc:Fallback><cols><col min="1" max="2" style="0"/><col min="2" max="3" style="1"/></cols></mc:Fallback>
        </mc:AlternateContent><sheetData><row r="1"><c r="B1"/></row></sheetData>"#,
        r#"<cols><col min="1" max="2" style="0"/>
            <mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:future="urn:future">
                <mc:Choice Requires="future"><future:layout/></mc:Choice>
                <mc:Fallback><col min="2" max="3" style="1"/></mc:Fallback>
            </mc:AlternateContent>
        </cols><sheetData><row r="1"><c r="B1"/></row></sheetData>"#,
        r#"<sheetData><row r="1" s="999" customFormat="1"><c r="A1"/></row></sheetData>"#,
    ] {
        let mut package = parts(body);
        append(
            &mut package,
            "xl/_rels/workbook.xml.rels",
            "</Relationships>",
            &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
        );
        package.insert(
            "xl/styles.xml".into(),
            format!(r#"<styleSheet xmlns="{MAIN}"><cellXfs><xf numFmtId="14"/><xf numFmtId="20"/></cellXfs></styleSheet>"#),
        );
        let (text, projection) = parity(bytes(package));
        assert_eq!(text, "## Parity\n\n");
        assert_eq!(
            projection.workbook().extraction_status,
            untack_core::model::ExtractionStatus::Partial
        );
        assert!(
            projection.workbook().sheets[0]
                .diagnostics
                .iter()
                .any(|d| d.code == "base_style_inheritance")
        );
    }
}

#[test]
fn standard_prefixed_spreadsheet_xml_and_nonstructural_extensions_use_fast_reader() {
    for extension_metadata in [false, true] {
        let mut package = shared_string_parts(
            "uniqueCount=\"1\"",
            "<si><t>Genuine prefix pattern</t></si>",
        );
        append_sparse_blanks(&mut package);
        for (part, root) in [
            ("xl/workbook.xml", "workbook"),
            ("xl/sharedStrings.xml", "sst"),
            ("xl/worksheets/sheet1.xml", "worksheet"),
        ] {
            let body = package.get_mut(part).unwrap();
            *body = body.replace('<', "<x:").replace("<x:/", "</x:").replace(
                &format!("<x:{root}"),
                &format!(r#"<x:{root} xmlns:x="{MAIN}""#),
            );
        }
        if extension_metadata {
            append(
                &mut package,
                "xl/workbook.xml",
                "</x:workbook>",
                r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice xmlns:future="urn:future" Requires="future"><future:path url="C:\source\"/></mc:Choice></mc:AlternateContent>"#,
            );
            let strings = package.get_mut("xl/sharedStrings.xml").unwrap();
            *strings = strings.replace(
                "<x:t>Genuine prefix pattern</x:t>",
                r#"<x:r><x:rPr><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice xmlns:hs="urn:hancom:format" Requires="hs"><hs:spacing value="0"/></mc:Choice><mc:Fallback><x:sz val="10"/></mc:Fallback></mc:AlternateContent></x:rPr><x:t>Genuine prefix pattern</x:t></x:r>"#,
            );
        }
        let (text, projection) = parity(bytes(package));
        assert!(text.contains("Genuine prefix pattern"));
        assert_eq!(projection.report().calamine_sheets, 1);
        assert_eq!(projection.report().omitted_blank_cells, 4096);
    }
}

fn density_parts(groups: &[(u32, bool)]) -> BTreeMap<String, String> {
    let mut body = String::from(r#"<sheetData><row r="1">"#);
    let mut column = 1;
    for &(count, blank) in groups {
        for _ in 0..count {
            let address = untack_core::address::CellAddress::new(1, column).unwrap();
            if blank {
                body.push_str(&format!(r#"<c r="{address}"/>"#));
            } else {
                body.push_str(&format!(r#"<c r="{address}"><v>7.0000</v></c>"#));
            }
            column += 1;
        }
    }
    body.push_str("</row></sheetData>");
    parts(&body)
}

#[test]
fn dense_sample_routes_before_scanning_a_later_sparse_tail() {
    let (text, projection) = parity(bytes(density_parts(&[(4096, false), (4096, true)])));
    assert_eq!(text.matches("7.0000").count(), 4096);
    assert_eq!(projection.workbook().sheets[0].cells.len(), 8192);
    let report = projection.report();
    assert_eq!(report.calamine_sheets, 0);
    assert_eq!(report.canonical_sheets, 1);
    assert_eq!(report.calamine_values, 0);
    assert_eq!(report.omitted_blank_cells, 0);
    let route = report
        .routes
        .iter()
        .find(|r| r.route == "canonical_dense_sample")
        .unwrap();
    assert_eq!(route.inspected_cells, 4096);
    assert_eq!(route.omitted_blank_cells, 0);
    assert!(!route.complete_scan);
}

#[test]
fn small_sparse_compaction_keeps_canonical_values_without_scalar_reread() {
    let (text, projection) = parity(bytes(density_parts(&[(1, false), (4095, true)])));
    assert!(text.contains("7.0000"));
    assert_eq!(projection.workbook().sheets[0].cells.len(), 1);
    let report = projection.report();
    assert_eq!(report.calamine_sheets, 0);
    assert_eq!(report.canonical_sheets, 1);
    assert_eq!(report.calamine_values, 0);
    assert_eq!(report.canonical_values, 1);
    assert_eq!(report.omitted_blank_cells, 4095);
    let route = report
        .routes
        .iter()
        .find(|r| r.route == "canonical_compact_values")
        .unwrap();
    assert_eq!(route.inspected_cells, 4096);
    assert_eq!(route.omitted_blank_cells, 4095);
    assert!(route.complete_scan);
}

#[test]
fn density_threshold_uses_actual_removable_records_and_includes_exactly_half() {
    for blanks in [2047, 2048] {
        let (_, projection) = parity(bytes(density_parts(&[
            (blanks, true),
            (4096 - blanks, false),
        ])));
        let report = projection.report();
        assert_eq!(report.calamine_sheets, 0);
        assert_eq!(report.canonical_sheets, 1);
        let route = report.routes.first().unwrap();
        assert_eq!(route.inspected_cells, 4096);
        assert_eq!(route.omittable_blank_cells, u64::from(blanks));
        assert_eq!(route.omitted_blank_cells, report.omitted_blank_cells);
        assert_eq!(report.density_routed_sheets, 1);
        if blanks == 2047 {
            assert_eq!(route.route, "canonical_dense_sample");
            assert!(!route.complete_scan);
            assert_eq!(report.omitted_blank_cells, 0);
        } else {
            assert_eq!(route.route, "canonical_compact_values");
            assert!(route.complete_scan);
            assert_eq!(report.omitted_blank_cells, 2048);
        }
    }
}

#[test]
fn dense_routing_still_validates_malformed_and_over_limit_tail_records() {
    for tail in [r#"<c r="A1"/>"#, r#"<c r="FAN1"><v>7</c>"#] {
        let mut package = density_parts(&[(4096, false)]);
        append(&mut package, "xl/worksheets/sheet1.xml", "</row>", tail);
        let input = bytes(package);
        assert!(extract::extract_bytes(input.clone(), &Limits::default()).is_err());
        assert!(content::extract_bytes(input, &Limits::default()).is_err());
    }
    let input = bytes(density_parts(&[(4096, false), (1, true)]));
    for (limits, resource) in [
        (
            Limits {
                max_cells: 4096,
                ..Limits::default()
            },
            "cells",
        ),
        (
            Limits {
                max_xml_nodes: 8195,
                ..Limits::default()
            },
            "XML nodes",
        ),
    ] {
        for result in [
            extract::extract_bytes(input.clone(), &limits).map(|_| ()),
            content::extract_bytes(input.clone(), &limits).map(|_| ()),
        ] {
            assert!(result.unwrap_err().to_string().contains(resource));
        }
    }
}

#[test]
fn small_low_omission_sheets_keep_original_records() {
    for values in [3, 4] {
        let (_, projection) = parity(bytes(density_parts(&[(values, false), (1, true)])));
        let report = projection.report();
        assert_eq!(report.calamine_sheets, 0);
        assert_eq!(report.canonical_sheets, 1);
        let route = report.routes.first().unwrap();
        assert!(route.complete_scan);
        assert_eq!(route.omittable_blank_cells, 1);
        assert_eq!(route.omitted_blank_cells, report.omitted_blank_cells);
        assert_eq!(report.density_routed_sheets, 1);
        if values == 3 {
            assert_eq!(route.route, "canonical_compact_values");
            assert_eq!(report.omitted_blank_cells, 1);
            assert_eq!(projection.workbook().sheets[0].cells.len(), 3);
        } else {
            assert_eq!(route.route, "canonical_no_compaction");
            assert_eq!(report.omitted_blank_cells, 0);
            assert_eq!(projection.workbook().sheets[0].cells.len(), 5);
        }
    }
}

#[test]
fn sufficiently_large_exactly_half_blank_sheet_still_uses_calamine() {
    let (_, projection) = parity(bytes(density_parts(&[(4096, true), (4096, false)])));
    let report = projection.report();
    assert_eq!(report.calamine_sheets, 1);
    assert_eq!(report.density_routed_sheets, 0);
    assert_eq!(report.omitted_blank_cells, 4096);
    assert_eq!(projection.workbook().sheets[0].cells.len(), 4096);
    let route = report
        .routes
        .iter()
        .find(|r| r.route == "calamine_sparse_values")
        .unwrap();
    assert!(route.complete_scan);
    assert_eq!(route.inspected_cells, 8192);
    assert_eq!(route.omitted_blank_cells, 4096);
}

#[test]
fn compact_content_uses_calamine_values_for_an_escaped_sheet_name() {
    let mut workbook = density_parts(&[(4096, true), (1, false)]);
    let workbook_xml = workbook.get_mut("xl/workbook.xml").unwrap();
    *workbook_xml = workbook_xml.replace(r#"name="Parity""#, r#"name="Ops_x005F_x0041_""#);
    let (_, projection) = parity(bytes(workbook));
    let sheet = untack_core::query::resolve_sheet(projection.workbook(), "Ops_x0041_").unwrap();
    assert_eq!(sheet.id, "sheet:1");
    assert_eq!(
        projection.workbook().extraction_status,
        untack_core::model::ExtractionStatus::CompleteForSupportedScope
    );
    assert_eq!(
        projection
            .workbook()
            .coverage
            .iter()
            .find(|entry| entry.feature == "ooxml_text_escapes")
            .unwrap()
            .status,
        untack_core::model::CoverageStatus::Extracted
    );
    assert_eq!(projection.report().calamine_sheets, 1);
    assert_eq!(projection.report().calamine_values, 1);
    assert_eq!(projection.report().omitted_blank_cells, 4096);
}
