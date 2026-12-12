//! Synthetic regressions for schema defaults, lexical forms, and metadata identity.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs,
    io::{Cursor, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};
use untack_core::{
    address::{CellAddress, MAX_COLUMNS},
    content::extract_saved_values_bytes,
    export::markdown,
    extract::{
        ExtractOptions, SheetInventory, extract_bytes, extract_canonical_path,
        extract_canonical_with_output_limit, extract_cells_read_path, extract_chunk_source,
        extract_compact_canonical_path, extract_path_with_options, extract_range_read_path,
        extract_sheet_inventory_path,
    },
    limits::Limits,
    model::{
        CellValue, CoreProperties, CoverageStatus, DateSystem, DerivedContent, NameScope, RawValue,
        Workbook,
    },
    package::PackageError,
    query::{self, QueryOptions, ReadRequest, SheetSelector},
    xml::XmlError,
};
use zip::{ZipWriter, write::SimpleFileOptions};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const STRICT_MAIN: &str = "http://purl.oclc.org/ooxml/spreadsheetml/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const STRICT_REL: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";
const PACKAGE_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const PROPERTIES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties";
const STRICT_PROPERTIES: &str = "http://purl.oclc.org/ooxml/officeDocument/extendedProperties";
const CORE_PROPERTIES: &str =
    "http://schemas.openxmlformats.org/package/2006/metadata/core-properties";
const CORE_TYPE: &str = "application/vnd.openxmlformats-package.core-properties+xml";
const DC: &str = "http://purl.org/dc/elements/1.1/";
const TERMS: &str = "http://purl.org/dc/terms/";
const CORE_PATH: &str = "docProps/core.xml";

fn parts(sheet_body: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("[Content_Types].xml".into(), r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#.into()),
        ("_rels/.rels".into(), format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="book" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#)),
        ("xl/workbook.xml".into(), format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Evidence" sheetId="1" r:id="sheet"/></sheets></workbook>"#)),
        ("xl/_rels/workbook.xml.rels".into(), format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="sheet" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#)),
        ("xl/worksheets/sheet1.xml".into(), format!(r#"<worksheet xmlns="{MAIN}">{sheet_body}</worksheet>"#)),
    ])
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

fn extract(parts: BTreeMap<String, String>) -> Workbook {
    extract_bytes(bytes(parts), &Limits::default()).unwrap()
}

fn status(workbook: &Workbook, feature: &str) -> CoverageStatus {
    workbook
        .coverage
        .iter()
        .find(|entry| entry.feature == feature)
        .unwrap()
        .status
}

fn append(parts: &mut BTreeMap<String, String>, part: &str, end: &str, xml: &str) {
    let body = parts.get_mut(part).unwrap();
    *body = body.replace(end, &format!("{xml}{end}"));
}

fn with_workbook_file<T>(bytes: &[u8], read: impl FnOnce(&Path) -> T) -> T {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "untack-compatibility-{}-{}.xlsx",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&path, bytes).unwrap();
    let result = read(&path);
    fs::remove_file(&path).unwrap();
    result
}

fn inventory_from_bytes(bytes: &[u8], limits: &Limits) -> Result<SheetInventory, PackageError> {
    with_workbook_file(bytes, |path| {
        extract_sheet_inventory_path(path, limits).map(|snapshot| snapshot.summary())
    })
}

#[test]
fn compact_canonical_output_keeps_lexical_numbers_and_exact_admission() {
    let spaces = " ".repeat(8192);
    let long_raw = format!("{spaces}-1.25e+2{spaces}");
    for mixed in [false, true] {
        let additional = if mixed {
            r#"<c r="D2" s="0"/><c r="F2" s="0" t="n"><v>  +4.00 </v></c><c r="E2" t="inlineStr"><is><t>rich &amp; data</t></is></c>"#
        } else {
            ""
        };
        let mut styled = parts(&format!(
            r#"<sheetData>
              <row r="3"><c r="D3" s="1"><v>{long_raw}</v></c><c r="C3" s="1"><v>1.25E2</v></c></row>
              <row r="2"><c r="C2" s="0"><v>-0.0</v></c>{additional}<c r="A2" s="1"><v>003.25</v></c></row>
            </sheetData>"#
        ));
        inventory_styles(&mut styled);
        with_workbook_file(&bytes(styled), |path| {
            let limits = Limits::default();
            let options = ExtractOptions::default();
            let workbook = extract_path_with_options(path, &limits, options).unwrap();
            assert_eq!(
                workbook.sheets[0]
                    .cell("D3".parse().unwrap())
                    .unwrap()
                    .stored
                    .raw_value,
                RawValue::Text(long_raw.clone()),
            );
            let expected = query::bounded_json(&workbook, limits.max_output_bytes).unwrap();
            let exact = expected.len() as u64;
            let uncompressed = extract_canonical_path(path, &limits, options).unwrap();
            assert_eq!(uncompressed.workbook().is_some(), !mixed);
            let mut compact = extract_compact_canonical_path(path, &limits, options, exact)
                .unwrap()
                .unwrap();
            assert!(compact.workbook().is_none());
            assert_eq!(
                compact.prepare(exact - 1).err().unwrap(),
                query::bounded_json(&workbook, exact - 1).unwrap_err(),
            );
            let prepared = compact.prepare(exact).unwrap();
            let mut actual = Vec::new();
            prepared.write(&mut actual).unwrap();
            assert_eq!(actual, expected);
        });
    }
}

#[test]
fn canonical_output_restores_blank_runs_at_the_exact_byte_limit() {
    let mut parts = parts(
        r#"<dimension ref="Y10:AAA10"/>
        <sheetData>
          <row r="10"><c r="ZZ10" s="1"/><c r="AAA10" s="1"/><c r="$y$10" s="0"/><c r="Z10" s="+0"/><c r="AA10" s="0"/><c r="AB10" s="-0"/><c r="XFD10" s="9"/></row>
          <row r="9"><c r="A9" s="1"/><c r="C9" s="1"><v/></c><c r="D9" t="inlineStr"><is><t>"cells":[]</t></is></c></row>
          <row r="1000"><c r="C1000" s="1"/><c><f>SUM(A1:A9)</f><v>3</v></c></row>
        </sheetData>"#,
    );
    inventory_styles(&mut parts);
    append(
        &mut parts,
        "xl/workbook.xml",
        "</sheets>",
        r#"<sheet name="Comments" sheetId="2" r:id="comments-sheet"/><sheet name="Blank rows" sheetId="3" r:id="blank-sheet"/>"#,
    );
    append(
        &mut parts,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(
            r#"<Relationship Id="comments-sheet" Type="{REL}/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="blank-sheet" Type="{REL}/worksheet" Target="worksheets/sheet3.xml"/>"#
        ),
    );
    parts.insert(
        "xl/worksheets/sheet2.xml".into(),
        format!(r#"<worksheet xmlns="{MAIN}"><sheetData><row><c r="A1" s="0"/></row></sheetData></worksheet>"#),
    );
    let mut blank_sheet = format!(r#"<worksheet xmlns="{MAIN}"><sheetData><row>"#);
    for column in MAX_COLUMNS - 63..=MAX_COLUMNS {
        let address = CellAddress::new(1, column).unwrap();
        write!(&mut blank_sheet, r#"<c r="{address}" s="1"/>"#).unwrap();
    }
    blank_sheet.push_str("</row></sheetData></worksheet>");
    parts.insert("xl/worksheets/sheet3.xml".into(), blank_sheet);
    parts.insert(
        "xl/worksheets/_rels/sheet2.xml.rels".into(),
        format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="comments" Type="{REL}/comments" Target="../comments1.xml"/></Relationships>"#),
    );
    parts.insert(
        "xl/comments1.xml".into(),
        format!(r#"<comments xmlns="{MAIN}"><commentList><comment ref="A1"><text><t>Saved</t></text></comment></commentList></comments>"#),
    );
    with_workbook_file(&bytes(parts), |path| {
        let limits = Limits::default();
        let options = ExtractOptions {
            include_charts: true,
        };
        let workbook = extract_path_with_options(path, &limits, options).unwrap();
        assert_eq!(workbook.sheets[1].cells[0].comments[0].text, "Saved");
        assert_eq!(workbook.sheets[0].cells.len(), 12);
        assert_eq!(workbook.sheets[2].cells.len(), 64);
        let source = extract_chunk_source(path, &limits, false).unwrap();
        let chunks =
            |book| untack_core::chunks::jsonl(book, None, None, true, 64, &limits).unwrap();
        assert_eq!(chunks(&source), chunks(&workbook));
        let canonical = untack_core::query::bounded_json(&workbook, 1_000_000).unwrap();
        let mut snapshot = extract_canonical_path(path, &limits, options).unwrap();
        assert_eq!(snapshot.status(), workbook.extraction_status);
        assert!(snapshot.workbook().is_none());
        assert_eq!(
            snapshot.prepare(0).err().unwrap(),
            untack_core::query::bounded_json(&workbook, 0).unwrap_err()
        );
        let short_limit = canonical.len() as u64 - 1;
        assert_eq!(
            snapshot.prepare(short_limit).err().unwrap(),
            untack_core::query::bounded_json(&workbook, short_limit).unwrap_err()
        );
        let prepared = snapshot.prepare(canonical.len() as u64).unwrap();
        let mut actual = Vec::new();
        prepared.write(&mut actual).unwrap();
        assert_eq!(actual, canonical);
    });
}

#[test]
fn proven_output_overflow_preserves_later_worksheet_errors_and_cell_limits() {
    let styled = |cells: &str| {
        let mut workbook = parts(&format!(
            r#"<sheetData><row r="1">{cells}</row></sheetData>"#
        ));
        inventory_styles(&mut workbook);
        bytes(workbook)
    };
    let cells = r#"<c r="A1" s="0"><v>1</v></c><c r="B1" s="0"><v>-2.0</v></c><c r="C1" s="0"><v>3</v></c>"#;
    let limits = Limits::default();
    let options = ExtractOptions::default();
    for use_compact in [false, true] {
        let extract = if use_compact {
            extract_compact_canonical_path
        } else {
            extract_canonical_with_output_limit
        };
        with_workbook_file(&styled(cells), |path| {
            assert!(extract(path, &limits, options, 128).unwrap().is_none());
            let workbook = extract_path_with_options(path, &limits, options).unwrap();
            let expected = query::bounded_json(&workbook, limits.max_output_bytes).unwrap();
            let exact = expected.len() as u64;
            let mut snapshot = extract(path, &limits, options, exact).unwrap().unwrap();
            let mut actual = Vec::new();
            snapshot.prepare(exact).unwrap().write(&mut actual).unwrap();
            assert_eq!(actual, expected);

            let limited = Limits {
                max_cells: 2,
                ..Limits::default()
            };
            assert!(matches!(
                extract(path, &limited, options, 128),
                Err(PackageError::Limit(_))
            ));
        });
        let duplicate = format!(r#"{cells}<c r="C1" s="0"><v>4</v></c>"#);
        with_workbook_file(&styled(&duplicate), |path| {
            assert!(matches!(
                extract(path, &limits, options, 128),
                Err(PackageError::MalformedPackage(message)) if message.contains("duplicate cell C1")
            ));
        });
    }
}

#[test]
fn derived_content_keeps_private_looking_user_keys() {
    let source = r#"{
        "kind": "user_annotation",
        "value": {"$serde_json::private::RawValue":"ordinary user text","rows":[1,2]},
        "provenance": {"method":"user","version":null,"sources":[],"assumptions":[]}
    }"#;
    let datum: DerivedContent = serde_json::from_str(source).unwrap();
    assert_eq!(
        datum.value["$serde_json::private::RawValue"],
        "ordinary user text"
    );
    assert_eq!(datum.value["rows"], serde_json::json!([1, 2]));
    assert_eq!(
        serde_json::from_slice::<DerivedContent>(&serde_json::to_vec(&datum).unwrap()).unwrap(),
        datum
    );
}

fn inventory_styles(parts: &mut BTreeMap<String, String>) {
    append(
        parts,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(r#"<Relationship Id="style" Type="{REL}/styles" Target="styles.xml"/>"#),
    );
    parts.insert(
        "xl/styles.xml".into(),
        format!(
            r#"<styleSheet xmlns="{MAIN}"><cellStyleXfs><xf numFmtId="0"/></cellStyleXfs>
            <cellXfs><xf/><xf numFmtId="0" xfId="0" applyNumberFormat="1"/><xf xfId="999"/></cellXfs></styleSheet>"#
        ),
    );
}

#[test]
fn chunks_omit_custom_format_blanks_but_charge_every_format_copy() {
    let mut parts = parts(
        r#"<sheetData><row r="1"><c r="A1" s="3"/><c r="B1"><v>7</v></c>
        <c r="C1" s="3"/><c r="D1" s="3"/><c r="E1" s="3"/><c r="F1" s="3"/></row>
        <row r="2"><c r="A2" s="3"><f>B1+2</f><v>9</v></c></row></sheetData>"#,
    );
    inventory_styles(&mut parts);
    append(
        &mut parts,
        "xl/styles.xml",
        "</cellXfs>",
        r#"<xf numFmtId="164"/>"#,
    );
    append(
        &mut parts,
        "xl/styles.xml",
        "</styleSheet>",
        r#"<numFmts><numFmt numFmtId="164" formatCode="0.00원"/></numFmts>"#,
    );
    let bytes = bytes(parts);
    with_workbook_file(&bytes, |path| {
        let mut limits = Limits::default();
        let full = extract_bytes(bytes.clone(), &limits).unwrap();
        let plain = extract_chunk_source(path, &limits, false).unwrap();
        let sheet = &plain.sheets[0];
        assert_eq!(sheet.observed_bounds, full.sheets[0].observed_bounds);
        assert_eq!(sheet.cells.len(), 2);
        assert_eq!(sheet.cells[0], full.sheets[0].cells[1]);
        assert_eq!(sheet.cells[1], full.sheets[0].cells[6]);
        let passages =
            |book| untack_core::chunks::jsonl(book, None, None, true, 2048, &limits).unwrap();
        assert_eq!(passages(&plain), passages(&full));
        let context = extract_chunk_source(path, &limits, true).unwrap();
        assert_eq!(context.sheets[0].cells, full.sheets[0].cells);

        let (mut rejected, mut accepted) = (0, 4096);
        while accepted - rejected > 1 {
            let candidate = (rejected + accepted) / 2;
            limits.max_decoded_text_bytes = candidate;
            if extract_bytes(bytes.clone(), &limits).is_ok() {
                accepted = candidate;
            } else {
                rejected = candidate;
            }
        }
        limits.max_decoded_text_bytes = accepted;
        extract_chunk_source(path, &limits, false).unwrap();
        limits.max_decoded_text_bytes = rejected;
        assert_eq!(
            extract_chunk_source(path, &limits, false)
                .unwrap_err()
                .to_string(),
            extract_bytes(bytes.clone(), &limits)
                .unwrap_err()
                .to_string(),
        );
    });
}

#[test]
fn contextual_chunks_keep_the_table_scan_limit_and_values_after_styled_blanks() {
    use untack_core::chunks::{ChunkOptions, ChunkSelection, jsonl_with_options};
    let limit = untack_core::tables::TableOptions::default().max_scanned_cells;
    let mut rows = String::from("<sheetData>");
    for index in 0..limit {
        let row = (index / 100 + 1) as u32;
        let column = (index % 100 + 1) as u32;
        if column == 1 {
            write!(rows, r#"<row r="{row}">"#).unwrap();
        }
        let address = CellAddress::new(row, column).unwrap();
        if index == 0 {
            rows.push_str(r#"<c r="A1"><v>73</v></c>"#);
        } else {
            write!(rows, r#"<c r="{address}" s="1"/>"#).unwrap();
        }
        if column == 100 || index + 1 == limit {
            rows.push_str("</row>");
        }
    }
    for extra in [false, true] {
        if extra {
            rows.push_str(r#"<row r="2001"><c r="A2001" s="1"/></row>
                <row r="2002"><c r="A2002" s="1"/><c r="B2002" s="1"/><c r="C2002"><v>91</v></c></row>"#);
        }
        let mut styled = parts(&format!("{rows}</sheetData>"));
        inventory_styles(&mut styled);
        with_workbook_file(&bytes(styled), |path| {
            let limits = Limits::default();
            let book = extract_chunk_source(path, &limits, true).unwrap();
            let output = jsonl_with_options(
                &book,
                ChunkSelection {
                    sheet_id: None,
                    range: None,
                    include_hidden: true,
                    chunk_bytes: 2048,
                },
                &limits,
                ChunkOptions {
                    with_context: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let record: serde_json::Value = serde_json::from_slice(&output).unwrap();
            assert_eq!(record["text"], if extra { "73\n91" } else { "73" });
            assert_eq!(
                record["context_text"]
                    .as_str()
                    .unwrap()
                    .contains("[table hints limited to A1:DX128]"),
                extra
            );
            if extra {
                assert_eq!(record["cells"][1]["address"], "C2002");
            }
        });
    }
}

#[test]
fn sheet_inventory_counts_styled_blanks_and_preserves_late_validation() {
    let mut parts = parts(
        r#"<dimension ref="A1"/>
        <cols><col min="2" max="2" style="2"/></cols>
        <sheetData>
          <row r="3"><c r="D3" s="1"/><c r="A3" s="0"/><c/><c r="C3"><f t="shared" si="7"/><v>5</v></c></row>
          <row r="4"><c r="A4" s="99"/><c r="B4" s="-0"/><c r="XFD4" s="0"/></row>
        </sheetData>
        <mergeCells><mergeCell ref="A3:B3"/></mergeCells>"#,
    );
    inventory_styles(&mut parts);
    let bytes = bytes(parts);
    let limits = Limits::default();
    let canonical = extract_bytes(bytes.clone(), &limits).unwrap();
    let inventory = inventory_from_bytes(&bytes, &limits).unwrap();
    assert_eq!(inventory, SheetInventory::from(&canonical));
    assert_eq!(inventory.sheets[0].stored_cell_count, 7);
    assert_eq!(inventory.sheets[0].merged_range_count, 1);
    assert_eq!(
        inventory.sheets[0].observed_bounds.unwrap().to_string(),
        "A3:XFD4"
    );
    for limits in [
        Limits {
            max_cells: 6,
            ..Limits::default()
        },
        Limits {
            max_xml_nodes: 15,
            ..Limits::default()
        },
    ] {
        let expected = extract_bytes(bytes.clone(), &limits)
            .err()
            .unwrap()
            .to_string();
        assert_eq!(
            inventory_from_bytes(&bytes, &limits)
                .unwrap_err()
                .to_string(),
            expected,
        );
    }
}

#[test]
fn sheet_inventory_counts_retained_merges_and_preserves_coverage() {
    let bytes = bytes(parts(
        r#"<sheetData/>
        <mergeCells count="1">
          <mergeCell ref="A1:B1"/>
          <mergeCell ref="XFC2:XFE2"/>
          <mergeCell ref="XFE3:XFF3"/>
        </mergeCells>"#,
    ));
    let limits = Limits::default();
    let canonical = extract_bytes(bytes.clone(), &limits).unwrap();
    assert_eq!(
        canonical.sheets[0]
            .merges
            .iter()
            .map(|merge| merge.range.to_string())
            .collect::<Vec<_>>(),
        ["A1:B1", "XFC2:XFD2"],
    );
    for code in [
        "clipped_merge_range",
        "out_of_bounds_merge",
        "declared_count_mismatch",
    ] {
        assert!(
            canonical.sheets[0]
                .diagnostics
                .iter()
                .any(|d| d.code == code)
        );
    }
    assert_eq!(
        status(&canonical, "merged_ranges"),
        CoverageStatus::PresentButUnsupported
    );
    let inventory = inventory_from_bytes(&bytes, &limits).unwrap();
    assert_eq!(inventory.sheets[0].merged_range_count, 2);
    assert_eq!(inventory, SheetInventory::from(&canonical));

    let mut limits = limits;
    limits.max_metadata_items = 2;
    let expected = extract_bytes(bytes.clone(), &limits)
        .unwrap_err()
        .to_string();
    assert_eq!(
        inventory_from_bytes(&bytes, &limits)
            .unwrap_err()
            .to_string(),
        expected,
    );
}

#[test]
fn sheet_inventory_rejects_missing_and_malformed_merge_references() {
    for merge in [r#"<mergeCell/>"#, r#"<mergeCell ref="A1:wrong"/>"#] {
        let bytes = bytes(parts(&format!(
            "<sheetData/><mergeCells>{merge}</mergeCells>"
        )));
        let limits = Limits::default();
        let expected = extract_bytes(bytes.clone(), &limits).unwrap_err();
        assert!(matches!(expected, PackageError::MalformedPackage(_)));
        assert_eq!(
            inventory_from_bytes(&bytes, &limits)
                .unwrap_err()
                .to_string(),
            expected.to_string(),
        );
    }
}

#[test]
fn sheet_inventory_counts_styled_numbers_and_matches_extraction_limits() {
    let mut parts = parts(
        r#"<dimension ref="A3"/>
        <cols><col min="3" max="3" style="2"/></cols>
        <sheetData>
          <row r="8"><c r="K8" s="4" t="n"><v> +60.0 </v></c><c r="XFD8" s="-0" t="n"><v>60</v></c></row>
          <row r="3"><c r="J3" s="3"><v>4</v></c><c r="A3" s="0"><v>10.125</v></c><c s="1"><v>0</v></c>
            <c r="C3"><v>1</v></c><c r="D3" s="2"><v>2</v></c><c r="E3" s="99"><v>3</v></c>
            <c r="F3" s="1" cm="3"><v>5</v></c><c r="G3" s="1"><f t="shared" ref="G3:H3" si="7">A3+1</f><v>11</v></c>
            <c r="H3" s="1"><f t="shared" si="7"/><v>1</v></c><c r="I3" s="1"><v>bad</v></c>
          </row>
        </sheetData>
        <mergeCells><mergeCell ref="A3:B3"/></mergeCells>"#,
    );
    inventory_styles(&mut parts);
    append(
        &mut parts,
        "xl/styles.xml",
        "</cellXfs>",
        r#"<xf xfId="0" applyNumberFormat="0"/><xf numFmtId="164"/>"#,
    );
    append(
        &mut parts,
        "xl/styles.xml",
        "</styleSheet>",
        r#"<numFmts count="1"><numFmt numFmtId="164" formatCode="0.0000"/></numFmts>"#,
    );

    let bytes = bytes(parts);
    let limits = Limits::default();
    let canonical = extract_bytes(bytes.clone(), &limits).unwrap();
    let expected = SheetInventory::from(&canonical);
    assert_eq!(inventory_from_bytes(&bytes, &limits).unwrap(), expected);
    assert_eq!(expected.sheets[0].stored_cell_count, 12);
    assert_eq!(expected.sheets[0].merged_range_count, 1);
    assert_eq!(
        expected.sheets[0].observed_bounds.unwrap().to_string(),
        "A3:XFD8"
    );

    let set_limits: [fn(&mut Limits, u64); 4] = [
        |limits, value| limits.max_cells = value,
        |limits, value| limits.max_decoded_text_bytes = value,
        |limits, value| limits.max_xml_nodes = value,
        |limits, value| limits.max_metadata_items = value,
    ];
    for set_limit in set_limits {
        let mut limits = Limits::default();
        let (mut rejected, mut accepted) = (0, 4096);
        while accepted - rejected > 1 {
            let candidate = (rejected + accepted) / 2;
            set_limit(&mut limits, candidate);
            if extract_bytes(bytes.clone(), &limits).is_ok() {
                accepted = candidate;
            } else {
                rejected = candidate;
            }
        }
        set_limit(&mut limits, accepted);
        assert_eq!(inventory_from_bytes(&bytes, &limits).unwrap(), expected);
        set_limit(&mut limits, rejected);
        assert_eq!(
            inventory_from_bytes(&bytes, &limits)
                .unwrap_err()
                .to_string(),
            extract_bytes(bytes.clone(), &limits)
                .unwrap_err()
                .to_string(),
        );
    }
}

fn shared_string_workbook(last_cell: &str) -> Vec<u8> {
    let mut parts = parts(&format!(
        r#"<sheetData><row r="1">
          <c r="A1" t="s" s="1"><v> +0 </v></c>
          <c r="B1" t="s" s="2"><v>0</v></c>
          <c r="C1" t="s"><v>0</v></c>
          <c r="D1" t="s" s="1"><v>1</v></c>
          <c r="E1" t="s" s="1"><v>2</v></c>
          {last_cell}
        </row></sheetData>"#,
    ));
    inventory_styles(&mut parts);
    append(
        &mut parts,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(
            r#"<Relationship Id="strings" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/>"#
        ),
    );
    parts.insert(
        "xl/sharedStrings.xml".into(),
        format!(
            r#"<sst xmlns="{MAIN}"><si><t>plain shared text</t></si><si><t>_x0041_</t></si><si><r><rPr><b/></rPr><t>rich</t></r></si></sst>"#,
        ),
    );
    bytes(parts)
}

#[test]
fn shared_string_omission_preserves_inventory_range_and_text_limits() {
    let bytes = shared_string_workbook(r#"<c r="G1" t="s"><v>0</v></c>"#);
    let limits = Limits::default();
    let canonical = extract_bytes(bytes.clone(), &limits).unwrap();
    assert_eq!(
        status(&canonical, "style_inheritance"),
        CoverageStatus::PresentButUnsupported,
    );
    assert_eq!(
        inventory_from_bytes(&bytes, &limits).unwrap(),
        SheetInventory::from(&canonical),
    );
    with_workbook_file(&bytes, |path| {
        let canonical =
            extract_path_with_options(path, &limits, ExtractOptions::default()).unwrap();
        for cells_only in [false, true] {
            let snapshot = extract_range_read_path(path, "C1", cells_only, &limits).unwrap();
            let request = ReadRequest {
                options: QueryOptions::default(),
                sheet: "Evidence".into(),
                range: "C1".parse().unwrap(),
                cells_only,
            };
            let actual = snapshot
                .read(
                    SheetSelector::NameOrId("Evidence"),
                    request.options.clone(),
                    &limits,
                )
                .unwrap();
            let expected = query::read(&canonical, &request, &limits).unwrap();
            assert_eq!(
                query::bounded_json(&actual, limits.max_output_bytes).unwrap(),
                query::bounded_json(&expected, limits.max_output_bytes).unwrap(),
            );
        }
        let mut limits = limits;
        let (mut rejected, mut accepted) = (0, 8192);
        while accepted - rejected > 1 {
            let candidate = (rejected + accepted) / 2;
            limits.max_decoded_text_bytes = candidate;
            if extract_bytes(bytes.clone(), &limits).is_ok() {
                accepted = candidate;
            } else {
                rejected = candidate;
            }
        }
        limits.max_decoded_text_bytes = rejected;
        let expected = extract_bytes(bytes.clone(), &limits)
            .unwrap_err()
            .to_string();
        assert_eq!(
            inventory_from_bytes(&bytes, &limits)
                .unwrap_err()
                .to_string(),
            expected,
        );
        for cells_only in [false, true] {
            assert_eq!(
                extract_range_read_path(path, "C1", cells_only, &limits)
                    .err()
                    .unwrap()
                    .to_string(),
                expected,
            );
        }
        limits.max_decoded_text_bytes = accepted;
        inventory_from_bytes(&bytes, &limits).unwrap();
        extract_range_read_path(path, "C1", false, &limits).unwrap();
    });
}

#[test]
fn invalid_shared_string_references_and_duplicates_survive_omission() {
    for (cell, message) in [
        (
            r#"<c r="F1" t="s" s="1"><v>429</v></c>"#,
            "outside 3 records",
        ),
        (
            r#"<c r="F1" t="s" s="2"><v>bad</v></c>"#,
            "invalid shared string index bad",
        ),
        (
            r#"<c r="F1" t="s"><v>bad</v></c>"#,
            "invalid shared string index bad",
        ),
        (r#"<c r="F1" t="s"><v>429</v></c>"#, "outside 3 records"),
        (r#"<c r="A1" t="s" s="2"><v>0</v></c>"#, "duplicate cell A1"),
    ] {
        let bytes = shared_string_workbook(cell);
        let limits = Limits::default();
        let expected = extract_bytes(bytes.clone(), &limits)
            .unwrap_err()
            .to_string();
        assert!(expected.contains(message), "{expected}");
        assert_eq!(
            inventory_from_bytes(&bytes, &limits)
                .unwrap_err()
                .to_string(),
            expected,
        );
        with_workbook_file(&bytes, |path| {
            for cells_only in [false, true] {
                assert_eq!(
                    extract_range_read_path(path, "C1", cells_only, &limits)
                        .err()
                        .unwrap()
                        .to_string(),
                    expected,
                );
            }
        });
    }
}

#[test]
fn unstyled_shared_strings_preserve_late_column_and_row_inheritance() {
    for (default_xf, row_attributes, tail, unresolved) in [
        ("<xf/>", "", "", false),
        ("<xf/>", r#"s="2" customFormat="0""#, "", false),
        ("<xf/>", r#"s="2" customFormat="true""#, "", true),
        (
            "<xf/>",
            "",
            r#"<cols><col min="1" max="1" style="2"/></cols>"#,
            true,
        ),
        (r#"<xf xfId="999"/>"#, "", "", true),
        (r#"<xf numFmtId="164"/>"#, "", "", false),
        ("", "", "", false),
    ] {
        let mut parts = parts(&format!(
            r#"<sheetData><row r="2"><c r="B2" s="1"><v>7</v></c></row>
            <row r="8" {row_attributes}><c r="A8" t="s"><v>0</v></c></row></sheetData>{tail}"#
        ));
        if !default_xf.is_empty() {
            inventory_styles(&mut parts);
            let styles = parts.get_mut("xl/styles.xml").unwrap();
            *styles = styles.replace("<xf/>", default_xf).replace(
                "</styleSheet>",
                r#"<numFmts><numFmt numFmtId="164" formatCode="0.000"/></numFmts></styleSheet>"#,
            );
        } else {
            let sheet = parts.get_mut("xl/worksheets/sheet1.xml").unwrap();
            *sheet = sheet.replace(r#" s="1""#, "");
        }
        append(
            &mut parts,
            "xl/_rels/workbook.xml.rels",
            "</Relationships>",
            &format!(
                r#"<Relationship Id="strings" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/>"#
            ),
        );
        parts.insert(
            "xl/sharedStrings.xml".into(),
            format!(r#"<sst xmlns="{MAIN}"><si><t>saved 표</t></si></sst>"#),
        );
        with_workbook_file(&bytes(parts), |path| {
            let limits = Limits::default();
            let book = extract_path_with_options(path, &limits, ExtractOptions::default()).unwrap();
            assert_eq!(
                book.sheets[0]
                    .diagnostics
                    .iter()
                    .any(|d| d.code == "base_style_inheritance"),
                unresolved
            );
            assert_eq!(
                extract_sheet_inventory_path(path, &limits)
                    .unwrap()
                    .summary(),
                SheetInventory::from(&book)
            );
            for cells_only in [false, true] {
                let request = ReadRequest {
                    options: QueryOptions::default(),
                    sheet: "Evidence".into(),
                    range: "B2".parse().unwrap(),
                    cells_only,
                };
                let actual = extract_range_read_path(path, "B2", cells_only, &limits)
                    .unwrap()
                    .read(
                        SheetSelector::NameOrId("Evidence"),
                        request.options.clone(),
                        &limits,
                    )
                    .unwrap();
                let expected = query::read(&book, &request, &limits).unwrap();
                assert_eq!(
                    query::bounded_json(&actual, limits.max_output_bytes).unwrap(),
                    query::bounded_json(&expected, limits.max_output_bytes).unwrap()
                );
            }
        });
    }
}

#[test]
fn duplicate_cell_errors_include_preceding_off_range_numbers() {
    let mut parts = parts(
        r#"<sheetData><row r="3"><c r="XFD3" s="0"><v>2</v></c><c r="XFC3" s="1"><v>1</v></c><c><v>3</v></c></row></sheetData>"#,
    );
    inventory_styles(&mut parts);
    let bytes = bytes(parts);
    let limits = Limits::default();
    let error = inventory_from_bytes(&bytes, &limits).unwrap_err();
    assert!(matches!(error, PackageError::MalformedPackage(_)));
    assert!(error.to_string().contains("duplicate cell XFD3"));
    with_workbook_file(&bytes, |path| {
        for cells_only in [true, false] {
            let actual = extract_range_read_path(path, "A3", cells_only, &limits)
                .err()
                .unwrap();
            assert_eq!(actual.to_string(), error.to_string());
        }
    });
}

#[test]
fn cell_range_read_preserves_explicit_blanks_and_outside_formula_dependencies() {
    let mut parts = parts(
        r#"<sheetData>
          <row r="1"><c r="B1"><f t="shared" ref="B1:B2" si="7">A1+1</f><v>1</v></c><c r="D1" s="1"><v>5</v></c></row>
          <row r="2"><c r="D2" s="1"/><c r="A2" s="0"/><c r="B2"><f t="shared" si="7"/><v>2</v></c></row>
          <row r="3"><c r="A3" s="0"/><c r="B3" s="99"/></row>
        </sheetData>"#,
    );
    inventory_styles(&mut parts);
    let bytes = bytes(parts);
    let limits = Limits::default();
    let canonical = extract_bytes(bytes.clone(), &limits).unwrap();
    let range = "A2:B2";
    let snapshot =
        with_workbook_file(&bytes, |path| extract_cells_read_path(path, range, &limits)).unwrap();
    let selector = SheetSelector::Id(&canonical.sheets[0].id);
    let mut request = ReadRequest {
        options: QueryOptions {
            page_size: 1,
            ..QueryOptions::default()
        },
        sheet: canonical.sheets[0].id.clone(),
        range: range.parse().unwrap(),
        cells_only: true,
    };
    let first = query::read_by_sheet_id(&canonical, &request, &limits).unwrap();
    assert_eq!(first.items[0].data["stored"]["value"]["type"], "blank");
    let actual = snapshot
        .read(selector, request.options.clone(), &limits)
        .unwrap();
    assert_eq!(
        query::bounded_json(&actual, limits.max_output_bytes).unwrap(),
        query::bounded_json(&first, limits.max_output_bytes).unwrap(),
    );
    request.options.continuation = first.continuation;
    let second = query::read_by_sheet_id(&canonical, &request, &limits).unwrap();
    assert_eq!(
        canonical.sheets[0].cells[3]
            .formula
            .as_ref()
            .unwrap()
            .derived_expression_text(),
        Some("A2+1"),
    );
    let actual = snapshot.read(selector, request.options, &limits).unwrap();
    assert_eq!(
        query::bounded_json(&actual, limits.max_output_bytes).unwrap(),
        query::bounded_json(&second, limits.max_output_bytes).unwrap(),
    );

    let limits = Limits {
        max_cells: 6,
        ..limits
    };
    let expected = extract_bytes(bytes.clone(), &limits).unwrap_err();
    let actual = with_workbook_file(&bytes, |path| extract_cells_read_path(path, range, &limits))
        .err()
        .unwrap();
    assert_eq!(actual.to_string(), expected.to_string());
}

#[test]
fn bounded_reads_preserve_visible_row_attributes_and_off_range_row_styles() {
    let mut parts = parts(
        r#"<sheetFormatPr zeroHeight="1"/><sheetData xmlns:f="urn:foreign">
        <row r="8" s="2" customFormat=" true " f:customFormat="other"><c r="A8"><f>1+1</f><v>2</v></c></row>
        <row r="2" hidden="0" spans="1:8" f:flag="표"><c r="A2"><v>4</v></c></row>
        <row hidden="1"><c r="A3"><v>9</v></c></row></sheetData>"#,
    );
    inventory_styles(&mut parts);
    with_workbook_file(&bytes(parts), |path| {
        let limits = Limits::default();
        let book = extract_path_with_options(path, &limits, ExtractOptions::default()).unwrap();
        assert_eq!(
            status(&book, "style_inheritance"),
            CoverageStatus::PresentButUnsupported
        );
        assert_eq!(book.sheets[0].rows[0].attributes["{urn:foreign}flag"], "표");
        assert_eq!(
            extract_sheet_inventory_path(path, &limits)
                .unwrap()
                .summary(),
            SheetInventory::from(&book),
        );
        for cells_only in [false, true] {
            let request = ReadRequest {
                sheet: "Evidence".into(),
                range: "A2".parse().unwrap(),
                options: QueryOptions::default(),
                cells_only,
            };
            let actual = extract_range_read_path(path, "A2", cells_only, &limits)
                .unwrap()
                .read(
                    SheetSelector::NameOrId("Evidence"),
                    request.options.clone(),
                    &limits,
                )
                .unwrap();
            let expected = query::read(&book, &request, &limits).unwrap();
            assert_eq!(
                query::bounded_json(&actual, limits.max_output_bytes).unwrap(),
                query::bounded_json(&expected, limits.max_output_bytes).unwrap(),
            );
        }
    });
}

#[test]
fn off_range_expanded_attribute_keys_are_charged_before_row_style_validation() {
    let namespace = "n".repeat(120);
    let local_name = "k".repeat(120);
    let bytes = bytes(parts(&format!(
        r#"<sheetData><row r="8" xmlns:f="urn:{namespace}" f:{local_name}="표" customFormat="invalid"/></sheetData>"#
    )));
    with_workbook_file(&bytes, |path| {
        for (string_limit, message) in [(200, "individual string bytes"), (8192, "customFormat")] {
            let limits = Limits {
                max_string_bytes: string_limit,
                ..Limits::default()
            };
            let expected = extract_bytes(bytes.clone(), &limits)
                .unwrap_err()
                .to_string();
            assert!(expected.contains(message), "{expected}");
            assert_eq!(
                inventory_from_bytes(&bytes, &limits)
                    .unwrap_err()
                    .to_string(),
                expected
            );
            for cells_only in [false, true] {
                assert_eq!(
                    extract_range_read_path(path, "A2", cells_only, &limits)
                        .err()
                        .unwrap()
                        .to_string(),
                    expected,
                );
            }
        }
    });
}

#[test]
fn fixed_range_read_preserves_metadata_and_every_continuation() {
    let mut parts = parts(
        r#"<dimension ref="A2:B3"/>
        <sheetFormatPr zeroHeight="1"/>
        <cols><col min="2" max="2" hidden="1"/></cols>
        <sheetData>
          <row r="2" hidden="0"><c r="D2" s="1"/><c r="A2" s="0"/><c r="B2"><v>2</v></c></row>
          <row r="3" hidden="1"><c r="A3" s="1"/></row>
          <row r="500"><c r="A500" s="0"/><c r="B500" s="99"/><c r="C500" s="1"><v>5</v></c></row>
        </sheetData>
        <mergeCells><mergeCell ref="A2:B2"/></mergeCells>"#,
    );
    inventory_styles(&mut parts);
    append(
        &mut parts,
        "xl/workbook.xml",
        "</sheets>",
        r#"<sheet name="Comments" sheetId="2" r:id="comments-sheet" state="hidden"/>"#,
    );
    append(
        &mut parts,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(
            r#"<Relationship Id="comments-sheet" Type="{REL}/worksheet" Target="worksheets/sheet2.xml"/>"#
        ),
    );
    parts.insert(
        "xl/worksheets/sheet2.xml".into(),
        format!(r#"<worksheet xmlns="{MAIN}"><sheetData><row r="500"><c r="A500" s="0"><v>5</v></c></row></sheetData></worksheet>"#),
    );
    parts.insert(
        "xl/worksheets/_rels/sheet2.xml.rels".into(),
        format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="comments" Type="{REL}/comments" Target="../comments1.xml"/></Relationships>"#),
    );
    parts.insert(
        "xl/comments1.xml".into(),
        format!(r#"<comments xmlns="{MAIN}"><commentList><comment ref="A500"><text><t>Saved</t></text></comment></commentList></comments>"#),
    );

    with_workbook_file(&bytes(parts), |path| {
        let limits = Limits::default();
        let workbook = extract_path_with_options(path, &limits, ExtractOptions::default()).unwrap();
        let range = "A2:B3";
        let snapshot = extract_range_read_path(path, range, false, &limits).unwrap();
        for include_hidden in [true, false] {
            for name in ["Evidence", "Comments", "Missing"] {
                let mut request = ReadRequest {
                    options: QueryOptions {
                        include_hidden,
                        page_size: 3,
                        ..QueryOptions::default()
                    },
                    sheet: name.into(),
                    range: range.parse().unwrap(),
                    cells_only: false,
                };
                let selector = SheetSelector::NameOrId(name);
                let mut summary_count_seen = None;
                loop {
                    let actual = snapshot.read(selector, request.options.clone(), &limits);
                    match query::read(&workbook, &request, &limits) {
                        Ok(expected) => {
                            let actual = actual.unwrap();
                            assert_eq!(
                                query::bounded_json(&actual, limits.max_output_bytes).unwrap(),
                                query::bounded_json(&expected, limits.max_output_bytes).unwrap(),
                            );
                            if let Some(item) =
                                actual.items.iter().find(|item| item.kind == "sheet")
                            {
                                summary_count_seen = item.data["stored_cell_count"].as_u64();
                            }
                            request.options.continuation = expected.continuation;
                            if request.options.continuation.is_none() {
                                break;
                            }
                        }
                        Err(expected) => {
                            assert_eq!(actual.unwrap_err(), expected);
                            break;
                        }
                    }
                }
                assert_eq!(
                    summary_count_seen,
                    match name {
                        "Evidence" => Some(7),
                        "Comments" if include_hidden => Some(1),
                        _ => None,
                    }
                );
            }
        }
    });
}

#[test]
fn duplicate_cell_errors_include_preceding_styled_blanks() {
    let mut parts = parts(
        r#"<sheetData><row r="3"><c r="B3" s="0"/><c r="A3" s="0"/><c><v>1</v></c></row></sheetData>"#,
    );
    inventory_styles(&mut parts);
    let bytes = bytes(parts);
    let error = inventory_from_bytes(&bytes, &Limits::default()).unwrap_err();
    assert!(matches!(error, PackageError::MalformedPackage(_)));
    assert!(error.to_string().contains("duplicate cell B3"));
    let read_error = with_workbook_file(&bytes, |path| {
        extract_cells_read_path(path, "C3", &Limits::default())
    })
    .err()
    .unwrap();
    assert_eq!(read_error.to_string(), error.to_string());
    with_workbook_file(&bytes, |path| {
        let canonical_error =
            extract_canonical_path(path, &Limits::default(), ExtractOptions::default())
                .err()
                .unwrap();
        assert_eq!(canonical_error.to_string(), error.to_string());
        let limits = Limits {
            max_cells: 2,
            ..Limits::default()
        };
        let expected =
            extract_path_with_options(path, &limits, ExtractOptions::default()).unwrap_err();
        let actual = extract_canonical_path(path, &limits, ExtractOptions::default())
            .err()
            .unwrap();
        assert_eq!(actual.to_string(), expected.to_string());
    });
}

#[test]
fn trailing_styled_blanks_keep_high_column_duplicates_and_limit_order() {
    let first_blank = MAX_COLUMNS - 63;
    let first_duplicate = MAX_COLUMNS - 3;
    let mut row =
        String::from(r#"<sheetData><row r="3"><c r="XFD3"><v>9</v></c><c r="XFA3"><v>9</v></c>"#);
    for column in first_blank..=MAX_COLUMNS {
        let address = CellAddress::new(3, column).unwrap();
        write!(&mut row, r#"<c r="{address}" s="0"/>"#).unwrap();
    }
    row.push_str("</row></sheetData>");
    let mut parts = parts(&row);
    inventory_styles(&mut parts);
    let bytes = bytes(parts);
    for (limits, message) in [
        (Limits::default(), "duplicate cell XFA3"),
        (
            Limits {
                max_cells: u64::from(2 + first_duplicate - first_blank),
                ..Limits::default()
            },
            "cells",
        ),
    ] {
        let expected = extract_bytes(bytes.clone(), &limits)
            .unwrap_err()
            .to_string();
        assert!(expected.contains(message), "{expected}");
        assert_eq!(
            inventory_from_bytes(&bytes, &limits)
                .unwrap_err()
                .to_string(),
            expected,
        );
        with_workbook_file(&bytes, |path| {
            let canonical = extract_canonical_path(path, &limits, ExtractOptions::default())
                .err()
                .unwrap();
            assert_eq!(canonical.to_string(), expected);
            for context in [false, true] {
                let chunks = extract_chunk_source(path, &limits, context).unwrap_err();
                assert_eq!(chunks.to_string(), expected);
            }
            for cells_only in [true, false] {
                let range = extract_range_read_path(path, "A3", cells_only, &limits)
                    .err()
                    .unwrap();
                assert_eq!(range.to_string(), expected);
            }
        });
    }
}

#[test]
fn comments_and_raw_cell_metadata_keep_canonical_sheet_inventory() {
    let mut parts = parts(
        r#"<sheetData><row r="1"><c r="A1" s="0"/><c r="G1" s="0" cm="3"><v>3</v></c><c r="H1" s="0"><v>4</v></c></row></sheetData>"#,
    );
    inventory_styles(&mut parts);
    parts.insert(
        "xl/worksheets/_rels/sheet1.xml.rels".into(),
        format!(
            r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="comments" Type="{REL}/comments" Target="../comments1.xml"/></Relationships>"#
        ),
    );
    parts.insert(
        "xl/comments1.xml".into(),
        format!(
            r#"<comments xmlns="{MAIN}"><commentList><comment ref="A1"><text><t>Saved</t></text></comment>
            <comment ref="D1"><text><t>Standalone</t></text></comment><comment ref="H1"><text><t>Number</t></text></comment></commentList></comments>"#
        ),
    );
    let bytes = bytes(parts);
    let limits = Limits::default();
    let canonical = extract_bytes(bytes.clone(), &limits).unwrap();
    assert_eq!(canonical.sheets[0].cells[0].comments[0].text, "Saved");
    assert_eq!(canonical.sheets[0].cells[2].comments[0].text, "Number");
    assert_eq!(
        canonical.sheets[0].unattached_comments[0].comment.text,
        "Standalone"
    );
    assert_eq!(
        inventory_from_bytes(&bytes, &limits).unwrap(),
        SheetInventory::from(&canonical)
    );
}

#[test]
fn oversized_sampleable_worksheet_reports_the_xml_part_limit() {
    let mut sheet = String::from("<sheetData><row r=\"1\">");
    for column in 1..=2048 {
        let address = untack_core::address::CellAddress::new(1, column).unwrap();
        sheet.push_str(&format!(r#"<c r="{address}" s="0"/>"#));
    }
    sheet.push_str("</row></sheetData>");
    let mut workbook = parts(&sheet);
    inventory_styles(&mut workbook);
    let part_bytes = workbook["xl/worksheets/sheet1.xml"].len() as u64;
    assert!(part_bytes > 32 * 1024);
    let bytes = bytes(workbook);
    let limits = Limits {
        max_xml_part_bytes: part_bytes,
        ..Limits::default()
    };
    assert_eq!(
        inventory_from_bytes(&bytes, &limits).unwrap().sheets[0].stored_cell_count,
        2048
    );
    let limits = Limits {
        max_xml_part_bytes: part_bytes - 1,
        ..limits
    };
    assert!(matches!(
        inventory_from_bytes(&bytes, &limits),
        Err(PackageError::Xml(XmlError::Limit(error)))
            if error.resource == "XML part bytes"
                && error.limit == part_bytes - 1
                && error.actual == part_bytes
    ));
}

#[test]
fn implicit_cell_references_follow_document_order_and_reset_each_row() {
    let workbook = extract(parts(
        r#"<sheetData>
        <row r="3"><c><v>1</v></c><c r="D3"><v>4</v></c><c><f>D3+1</f><v>5</v></c></row>
        <row r="7"><c r="D7"><v>4</v></c><c r="B7"><v>2</v></c><c><v>3</v></c></row>
        <row r="9"><c t="inlineStr"><is><t>  text  </t></is></c></row>
        </sheetData>"#,
    ));
    let sheet = &workbook.sheets[0];
    let addresses: Vec<_> = sheet
        .cells
        .iter()
        .map(|cell| cell.address.to_string())
        .collect();
    assert_eq!(addresses, ["A3", "D3", "E3", "B7", "C7", "D7", "A9"]);
    assert!(sheet.cell("B3".parse().unwrap()).is_none());
    assert_eq!(sheet.observed_bounds.unwrap().to_string(), "A3:E9");
    let cache = &sheet
        .cell("E3".parse().unwrap())
        .unwrap()
        .formula
        .as_ref()
        .unwrap()
        .cache;
    assert_eq!(cache.raw, RawValue::Text("5".into()));
    assert_eq!(cache.value, Some(CellValue::Number(5.0)));
    assert_eq!(
        sheet
            .cell("A9".parse().unwrap())
            .unwrap()
            .stored
            .source_text
            .as_deref(),
        Some("  text  ")
    );
}

#[test]
fn implicit_references_in_selected_mc_cells_use_effective_cell_order() {
    let workbook = extract(parts(
        r#"<sheetData><row r="4" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:future="urn:future">
        <c><v>1</v></c><mc:AlternateContent><mc:Choice Requires="future"><c r="Z4"><v>99</v></c></mc:Choice><mc:Fallback><c><v>2</v></c></mc:Fallback></mc:AlternateContent><c><v>3</v></c>
        </row></sheetData>"#,
    ));
    let addresses: Vec<_> = workbook.sheets[0]
        .cells
        .iter()
        .map(|cell| cell.address.to_string())
        .collect();
    assert_eq!(addresses, ["A4", "B4", "C4"]);
    assert_eq!(
        status(&workbook, "extensions"),
        CoverageStatus::PresentButUnsupported
    );
}

#[test]
fn implicit_references_keep_duplicates_bounds_and_row_checks() {
    for (body, message) in [
        (r#"<row r="1"><c/><c r="A1"/></row>"#, "duplicate cell A1"),
        (
            r#"<row r="1"><c r="B1"/><c r="A1"/><c/></row>"#,
            "duplicate cell B1",
        ),
        (
            r#"<row r="1"><c r="XFD1"/><c/></row>"#,
            "implicit cell address exceeds",
        ),
        (
            r#"<row r="1"><c r="A2"/><c/></row>"#,
            "outside containing row",
        ),
    ] {
        let error = extract_bytes(
            bytes(parts(&format!("<sheetData>{body}</sheetData>"))),
            &Limits::default(),
        )
        .unwrap_err();
        assert!(error.to_string().contains(message), "{body}: {error}");
    }
    let workbook = extract(parts(
        r#"<sheetData><row r="1"><c r="XFC1"/><c/></row></sheetData>"#,
    ));
    assert!(workbook.sheets[0].cell("XFD1".parse().unwrap()).is_some());
}

#[test]
fn unordered_unique_records_are_accepted_and_later_duplicates_still_fail() {
    let workbook = extract(parts(
        r#"<sheetData><row r="3"><c r="C3"/><c r="A3"/><c r="D3"/><c r="B3"/></row><row r="1"><c r="B1"/></row><row r="2"/></sheetData>"#,
    ));
    let sheet = &workbook.sheets[0];
    assert_eq!(
        sheet
            .cells
            .iter()
            .map(|cell| cell.address.to_string())
            .collect::<Vec<_>>(),
        ["B1", "A3", "B3", "C3", "D3"]
    );
    assert_eq!(
        sheet.rows.iter().map(|row| row.row).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    for (body, message) in [
        (
            r#"<row r="1"><c r="C1"/><c r="A1"/><c r="D1"/><c r="E1"/><c r="C1"/></row>"#,
            "duplicate cell C1",
        ),
        (
            r#"<row r="4"/><row r="2"/><row r="5"/><row r="6"/><row r="4"/>"#,
            "duplicate row 4",
        ),
    ] {
        let error = extract_bytes(
            bytes(parts(&format!("<sheetData>{body}</sheetData>"))),
            &Limits::default(),
        )
        .unwrap_err();
        assert!(error.to_string().contains(message), "{body}: {error}");
    }
}

#[test]
fn schema_attribute_whitespace_is_normalized_without_changing_source_evidence() {
    let mut package = parts(
        r#"<cols><col min=" 1 " max=" 1 " width=" 12.5 " hidden=" false "/></cols><sheetData><row r="&#x9; 1 &#xA;" hidden=" true " ht=" 24.5 "><c r="A1" s=" 0 "><f t="shared" si=" 0 " ref="A1:A2">  SUM(B1:C1)  </f><v>7.00</v></c></row></sheetData><mergeCells count=" 1 "><mergeCell ref="B1:C1"/></mergeCells>"#,
    );
    append(
        &mut package,
        "xl/workbook.xml",
        "<sheets>",
        r#"<workbookPr date1904=" false "/>"#,
    );
    append(
        &mut package,
        "xl/workbook.xml",
        "</workbook>",
        r#"<definedNames><definedName name="Example" localSheetId=" 0 " hidden=" true ">  Evidence!$A$1  </definedName></definedNames>"#,
    );
    append(
        &mut package,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
    );
    package.insert("xl/styles.xml".into(), format!(r#"<styleSheet xmlns="{MAIN}"><cellXfs count=" 1 "><xf numFmtId=" 0 " applyNumberFormat=" true "/></cellXfs></styleSheet>"#));
    let workbook = extract(package);
    assert_eq!(workbook.date_system, DateSystem::Excel1900);
    assert_eq!(workbook.date_system_attribute.as_deref(), Some(" false "));
    let sheet = &workbook.sheets[0];
    assert_eq!(sheet.rows[0].row, 1);
    assert!(sheet.rows[0].hidden);
    assert_eq!(sheet.rows[0].attributes["r"], "\t 1 \n");
    let cell = &sheet.cells[0];
    let formula = cell.formula.as_ref().unwrap();
    assert_eq!(formula.shared_index, Some(0));
    assert_eq!(formula.attributes["si"], " 0 ");
    assert_eq!(formula.text, "  SUM(B1:C1)  ");
    assert_eq!(formula.cache.raw, RawValue::Text("7.00".into()));
    assert_eq!(cell.style.as_ref().unwrap().style_index, Some(0));
    assert_eq!(
        workbook.styles.cell_formats[0].attributes["numFmtId"],
        " 0 "
    );
    assert_eq!(
        workbook.defined_names[0].scope,
        NameScope::Sheet {
            sheet_id: "sheet:1".into()
        }
    );
    assert_eq!(workbook.defined_names[0].attributes["localSheetId"], " 0 ");
    assert_eq!(workbook.defined_names[0].definition, "  Evidence!$A$1  ");
    assert!(
        !workbook
            .diagnostics
            .iter()
            .chain(sheet.diagnostics.iter())
            .any(|entry| entry.code == "declared_count_mismatch")
    );
}

#[test]
fn strict_ooxml_calendar_dates_agree_for_stored_values_and_formula_caches() {
    let mut package = parts(&format!(
        r#"<sheetData>{}</sheetData>"#,
        [0, 1, 2, 59, 60, 61, -1, 2_958_465, 2_958_466]
            .into_iter()
            .enumerate()
            .map(|(index, serial)| {
                let row = index + 1;
                format!(r#"<row r="{row}"><c r="A{row}" s="1"><v>{serial}</v></c><c r="B{row}" s="1"><f>A{row}</f><v>{serial}</v></c></row>"#)
            })
            .collect::<String>()
    ));
    append(
        &mut package,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
    );
    package.insert(
        "xl/styles.xml".into(),
        format!(r#"<styleSheet xmlns="{MAIN}"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="1"/></cellXfs></styleSheet>"#),
    );
    for part in package.values_mut() {
        *part = part.replace(MAIN, STRICT_MAIN).replace(REL, STRICT_REL);
    }
    let workbook_xml = package.get_mut("xl/workbook.xml").unwrap();
    *workbook_xml = workbook_xml.replace("<workbook ", r#"<workbook conformance="strict" "#);

    let source = bytes(package);
    let limits = Limits::default();
    let canonical = extract_bytes(source.clone(), &limits).unwrap();
    let saved = extract_saved_values_bytes(source, &limits).unwrap();
    for workbook in [&canonical, saved.workbook()] {
        assert_eq!(workbook.date_system, DateSystem::Gregorian1900);
        let document = markdown(workbook, None, &limits).unwrap();
        for value in [
            "1899-12-30",
            "1899-12-31",
            "1900-01-01",
            "1900-02-27",
            "1900-02-28",
            "1900-03-01",
            "-1",
            "9999-12-31",
            "2958466",
        ] {
            let expected = format!("{value}|{value}");
            assert!(
                document.lines().any(|line| line == expected),
                "expected {expected:?} in {document:?}"
            );
        }
    }
}

#[test]
fn strict_ooxml_calendar_requires_an_explicit_unqualified_conformance() {
    for (namespace, declaration, date1904, expected) in [
        (
            STRICT_MAIN,
            r#"conformance="strict""#,
            " false ",
            DateSystem::Gregorian1900,
        ),
        (
            STRICT_MAIN,
            r#"conformance="strict""#,
            "1",
            DateSystem::Excel1904,
        ),
        (STRICT_MAIN, "", "0", DateSystem::Excel1900),
        (
            STRICT_MAIN,
            r#"conformance="transitional""#,
            "0",
            DateSystem::Excel1900,
        ),
        (
            STRICT_MAIN,
            r#"r:conformance="strict""#,
            "0",
            DateSystem::Excel1900,
        ),
        (
            STRICT_MAIN,
            r#"conformance=" strict ""#,
            "0",
            DateSystem::Excel1900,
        ),
        (MAIN, r#"conformance="strict""#, "0", DateSystem::Excel1900),
    ] {
        let mut package = parts("<sheetData/>");
        let workbook_xml = package.get_mut("xl/workbook.xml").unwrap();
        *workbook_xml = workbook_xml
            .replace(MAIN, namespace)
            .replace("<workbook ", &format!("<workbook {declaration} "))
            .replace(
                "<sheets>",
                &format!(r#"<workbookPr date1904="{date1904}"/><sheets>"#),
            );
        let workbook = extract(package);
        assert_eq!(
            workbook.date_system, expected,
            "{namespace} {declaration} {date1904}"
        );
        assert_eq!(workbook.date_system_attribute.as_deref(), Some(date1904));
    }
}

#[test]
fn signed_zero_attributes_keep_source_formula_and_cache_text() {
    let mut package = parts(
        r#"<sheetData><row r="1"><c r="A1"><f t="shared" si="&#x9; -00 &#xA;" ref="A1:A2">-0</f><v>-0</v></c></row><row r="2"><c r="A2"><f t="shared" si="0"/><v>0</v></c></row></sheetData>"#,
    );
    append(
        &mut package,
        "xl/workbook.xml",
        "</workbook>",
        r#"<definedNames><definedName name="Example" localSheetId="-0">Evidence!$A$1</definedName></definedNames>"#,
    );
    append(
        &mut package,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
    );
    package.insert(
        "xl/styles.xml".into(),
        format!(r#"<styleSheet xmlns="{MAIN}"><numFmts count="-0"/></styleSheet>"#),
    );
    let workbook = extract(package);
    let defined_name = &workbook.defined_names[0];
    assert_eq!(
        defined_name.scope,
        NameScope::Sheet {
            sheet_id: "sheet:1".into(),
        }
    );
    assert_eq!(defined_name.attributes["localSheetId"], "-0");
    let formula = workbook.sheets[0].cells[0].formula.as_ref().unwrap();
    assert_eq!(formula.shared_index, Some(0));
    assert_eq!(formula.attributes["si"], "\t -00 \n");
    assert_eq!(formula.text, "-0");
    assert_eq!(formula.cache.raw, RawValue::Text("-0".into()));
    assert!(workbook.styles.number_formats.is_empty());
    assert!(
        workbook
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.code != "declared_count_mismatch")
    );
}

#[test]
fn scalar_attribute_normalization_rejects_internal_and_non_xml_whitespace() {
    for attributes in [
        "r=\"1 0\"",
        "r=\"&#xA0;1&#xA0;\"",
        "r=\"1\" hidden=\"tr ue\"",
        "r=\"1\" hidden=\"&#xA0;true\"",
        "r=\"1\" s=\"2 4\"",
        "r=\"1\" s=\"&#xA0;24\"",
    ] {
        let package = parts(&format!(
            "<sheetData><row {attributes}><c r=\"A1\"/></row></sheetData>"
        ));
        assert!(
            extract_bytes(bytes(package), &Limits::default()).is_err(),
            "{attributes}"
        );
    }
}

#[test]
fn calculation_chain_inventory_uses_path_root_content_type_and_relationship_independently() {
    for (path, body, content_type, relationship) in [
        ("xl/calcChain.xml", "<opaque/>", None, None),
        (
            "xl/custom/root.xml",
            "<calcChain><c r=\"A1\" i=\"1\"/></calcChain>",
            None,
            None,
        ),
        (
            "xl/custom/type.xml",
            "<opaque/>",
            Some("application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml"),
            None,
        ),
        ("xl/custom/related.xml", "<opaque/>", None, Some(REL)),
        ("xl/custom/strict.xml", "<opaque/>", None, Some(STRICT_REL)),
    ] {
        let mut package =
            parts("<sheetData><row r=\"1\"><c r=\"A1\"><f>1+1</f><v>2</v></c></row></sheetData>");
        package.insert(
            path.into(),
            body.replace("<calcChain>", &format!(r#"<calcChain xmlns="{MAIN}">"#)),
        );
        if let Some(content_type) = content_type {
            append(
                &mut package,
                "[Content_Types].xml",
                "</Types>",
                &format!(r#"<Override PartName="/{path}" ContentType="{content_type}"/>"#),
            );
        }
        if let Some(namespace) = relationship {
            append(
                &mut package,
                "xl/_rels/workbook.xml.rels",
                "</Relationships>",
                &format!(
                    r#"<Relationship Id="chain" Type="{namespace}/calcChain" Target="/{}"/>"#,
                    path
                ),
            );
        }
        let workbook = extract(package);
        assert_eq!(
            status(&workbook, "calculation_chain"),
            CoverageStatus::PresentButUnsupported,
            "{path}"
        );
        assert_eq!(
            status(&workbook, "cells"),
            CoverageStatus::Extracted,
            "{path}"
        );
        assert_eq!(
            status(&workbook, "formulas"),
            CoverageStatus::Extracted,
            "{path}"
        );
        assert_eq!(
            workbook
                .package_parts
                .iter()
                .find(|part| part.path == path)
                .unwrap()
                .coverage,
            CoverageStatus::PresentButUnsupported
        );
    }
}

#[test]
fn strict_chain_cells_do_not_claim_unextracted_worksheet_cells() {
    let mut package = parts("<sheetData/>");
    package.insert(
        "xl/ordered.xml".into(),
        format!(r#"<calcChain xmlns="{STRICT_MAIN}"><c r="A1" i="1"/></calcChain>"#),
    );
    let workbook = extract(package);
    assert_eq!(
        status(&workbook, "calculation_chain"),
        CoverageStatus::PresentButUnsupported
    );
    let coverage = workbook
        .coverage
        .iter()
        .find(|entry| entry.feature == "cells")
        .unwrap();
    assert_eq!(coverage.status, CoverageStatus::Extracted);
    assert_eq!(coverage.parts, ["xl/worksheets/sheet1.xml"]);
    assert_eq!(status(&workbook, "formulas"), CoverageStatus::NotPresent);
}

#[test]
fn recognized_macro_sheet_roots_inventory_cells_and_formulas_without_extracting_them() {
    const MACRO: &str = "http://schemas.microsoft.com/office/excel/2006/main";
    for (namespace, root, recognized) in [
        (MACRO, "macrosheet", true),
        ("urn:foreign", "macrosheet", false),
        (MACRO, "other", false),
    ] {
        // MS-OFFMACRO's worked example uses an xm:macrosheet root and
        // standard SpreadsheetML children. This is an unsupported sheet type,
        // so its formula must be inventoried without becoming a stored cell.
        let mut package = parts("<sheetData/>");
        append(
            &mut package,
            "xl/workbook.xml",
            "</sheets>",
            r#"<sheet name="Macro evidence" sheetId="2" r:id="macro"/>"#,
        );
        append(
            &mut package,
            "xl/_rels/workbook.xml.rels",
            "</Relationships>",
            r#"<Relationship Id="macro" Type="http://schemas.microsoft.com/office/2006/relationships/xlMacrosheet" Target="macro.xml"/>"#,
        );
        append(
            &mut package,
            "[Content_Types].xml",
            "</Types>",
            r#"<Override PartName="/xl/macro.xml" ContentType="application/vnd.ms-excel.macrosheet+xml"/>"#,
        );
        package.insert(
            "xl/macro.xml".into(),
            format!(
                r#"<xm:{root} xmlns:xm="{namespace}" xmlns="{MAIN}"><sheetData><row r="5"><c r="C5"><f>SUM(1,2)</f><v>3</v></c></row></sheetData></xm:{root}>"#
            ),
        );
        let workbook = extract(package);
        assert!(workbook.sheets[1].cells.is_empty());
        assert_eq!(
            status(&workbook, "unsupported_sheet_types"),
            CoverageStatus::PresentButUnsupported
        );
        for feature in ["cells", "formulas"] {
            let coverage = workbook
                .coverage
                .iter()
                .find(|entry| entry.feature == feature)
                .unwrap();
            if recognized {
                assert_eq!(coverage.status, CoverageStatus::PresentButUnsupported);
                assert!(coverage.parts.iter().any(|part| part == "xl/macro.xml"));
                assert!(coverage.sheet_ids.iter().any(|id| id == "sheet:2"));
            } else {
                assert!(!coverage.parts.iter().any(|part| part == "xl/macro.xml"));
                assert_eq!(
                    coverage.status,
                    if feature == "cells" {
                        CoverageStatus::Extracted
                    } else {
                        CoverageStatus::NotPresent
                    }
                );
            }
        }
        assert_eq!(
            status(&workbook, "calculation_chain"),
            CoverageStatus::NotPresent
        );
    }
}

#[test]
fn discarded_worksheet_mc_formula_still_appears_in_coverage() {
    let workbook = extract(parts(
        r#"<sheetData><row r="1" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:future="urn:future"><mc:AlternateContent><mc:Choice Requires="future"><c r="A1"><f>1+1</f><v>2</v></c></mc:Choice><mc:Fallback><c r="A1"><v>3</v></c></mc:Fallback></mc:AlternateContent></row></sheetData>"#,
    ));
    assert!(workbook.sheets[0].cells[0].formula.is_none());
    assert_eq!(
        status(&workbook, "formulas"),
        CoverageStatus::PresentButUnsupported
    );
}

#[test]
fn canonical_rows_keep_source_order_around_observed_children_in_serialized_exports() {
    let mut package = parts(
        r#"<sheetData xmlns:v="urn:outer" v:parent="saved">
          <row r="1" v:flag="same"><c r="A1" v:child="yes"><v>7</v></c></row>
          <row r="2" v:flag="same"/><row r="3" v:flag="same"/>
          <row r="4" v:flag="same"><v:item>before<v:inner/>after</v:item></row>
          <row r="5" v:flag="same"/><row r="6" v:flag="same"/>
          <row r="7" xmlns:v="urn:shadow" v:flag="same"/><row r="8" xmlns:v="urn:shadow" v:flag="same"/>
          <row r="9" v:flag="same"><c r="B9" s="0"/></row>
        </sheetData><v:tail xmlns:v="urn:tail"/>"#,
    );
    inventory_styles(&mut package);
    with_workbook_file(&bytes(package), |path| {
        let limits = Limits::default();
        let model = extract_path_with_options(path, &limits, ExtractOptions::default()).unwrap();
        let expected = query::bounded_json(&model, limits.max_output_bytes).unwrap();
        let mut canonical =
            extract_canonical_path(path, &limits, ExtractOptions::default()).unwrap();
        assert!(canonical.workbook().is_none());
        let mut wire = Vec::new();
        canonical
            .prepare(expected.len() as u64)
            .unwrap()
            .write(&mut wire)
            .unwrap();
        assert_eq!(wire, expected);
        let body: serde_json::Value = serde_json::from_slice(&wire).unwrap();
        let records: Vec<_> = body["extension_content"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["source_part"] == "xl/worksheets/sheet1.xml")
            .collect();
        let order: Vec<_> = records
            .iter()
            .map(|r| {
                (
                    r["source_element_index"].as_u64().unwrap(),
                    r["element"]["name"]["local_name"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            order,
            [
                (2, "sheetData"),
                (3, "row"),
                (4, "c"),
                (6, "row"),
                (7, "row"),
                (8, "row"),
                (9, "item"),
                (11, "row"),
                (12, "row"),
                (13, "row"),
                (14, "row"),
                (15, "row"),
                (17, "tail"),
            ]
        );
        let item = &records[6]["element"];
        assert_eq!(item["children"][0]["name"]["local_name"], "inner");
        assert_eq!(
            item["text_segments"],
            serde_json::json!([
                {"before_child": 0, "text": "before"}, {"before_child": 1, "text": "after"},
            ])
        );
        for (position, binding) in [
            (7, "urn:outer"),
            (9, "urn:shadow"),
            (10, "urn:shadow"),
            (11, "urn:outer"),
        ] {
            let row = records[position];
            assert_eq!(row["namespace_bindings"]["v"], binding);
            assert_eq!(
                row["element"]["attributes"][0]["name"]["namespace"],
                binding
            );
            assert_eq!(row["element"]["attributes"][0]["value"], "same");
        }
    });
}

#[test]
fn repeated_row_extension_records_keep_ordinals_and_budget_failures() {
    let mut package = parts(
        r#"<sheetData xmlns:v="urn:shared" v:flag="parent">
          <row r="1" v:flag="same"><c r="A1"><v>3</v></c></row>
          <row r="2" v:flag="same"/>
          <row r="3" v:flag="same"/>
          <row r="4" xmlns:p="urn:shadow" v:flag="same"/>
          <row r="5" v:flag="same"><v:extra/></row>
          <row r="6" v:flag="same"/>
          <row r="7" v:flag="different"/>
          <row r="8" v:flag="different"/>
        </sheetData>"#,
    );
    append(
        &mut package,
        "xl/workbook.xml",
        "</sheets>",
        r#"<sheet name="Hidden" sheetId="2" r:id="hidden" state="hidden"/>"#,
    );
    append(
        &mut package,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(
            r#"<Relationship Id="hidden" Type="{REL}/worksheet" Target="worksheets/sheet2.xml"/>"#
        ),
    );
    package.insert(
        "xl/worksheets/sheet2.xml".into(),
        format!(r#"<worksheet xmlns="{MAIN}"><sheetData xmlns:v="urn:hidden"><row r="1" v:flag="repeat"/><row r="2" v:flag="repeat"/></sheetData></worksheet>"#),
    );
    package.insert(
        "zzz.xml".into(),
        r#"<v:after xmlns:v="urn:other">last</v:after>"#.into(),
    );
    let bytes = bytes(package);
    with_workbook_file(&bytes, |path| {
        let limits = Limits::default();
        let canonical =
            extract_path_with_options(path, &limits, ExtractOptions::default()).unwrap();
        let records = canonical
            .extension_content
            .iter()
            .filter(|record| record.source_part == "xl/worksheets/sheet1.xml")
            .map(|record| {
                (
                    record.source_element_index,
                    record.element.name.local_name.as_str(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            records,
            [
                (2, "sheetData"),
                (3, "row"),
                (6, "row"),
                (7, "row"),
                (8, "row"),
                (9, "row"),
                (10, "extra"),
                (11, "row"),
                (12, "row"),
                (13, "row")
            ],
        );
        let range = "A1";
        let snapshot = extract_range_read_path(path, range, false, &limits).unwrap();
        for (name, include_hidden, page_size, max_output_bytes) in [
            ("Evidence", false, 1, limits.max_output_bytes),
            ("Evidence", true, 100, 8192),
            ("Hidden", true, 7, limits.max_output_bytes),
        ] {
            let mut request = ReadRequest {
                options: QueryOptions {
                    include_hidden,
                    page_size,
                    max_output_bytes,
                    ..QueryOptions::default()
                },
                sheet: name.into(),
                range: range.parse().unwrap(),
                cells_only: false,
            };
            loop {
                let expected = query::read(&canonical, &request, &limits).unwrap();
                let actual = snapshot
                    .read(
                        SheetSelector::NameOrId(name),
                        request.options.clone(),
                        &limits,
                    )
                    .unwrap();
                assert_eq!(
                    query::bounded_json(&actual, max_output_bytes).unwrap(),
                    query::bounded_json(&expected, max_output_bytes).unwrap(),
                );
                let Some(continuation) = expected.continuation else {
                    break;
                };
                request.options.continuation = Some(continuation);
            }
        }

        let set_limit: [fn(&mut Limits, u64); 2] = [
            |limits, value| limits.max_metadata_items = value,
            |limits, value| limits.max_decoded_text_bytes = value,
        ];
        for set_limit in set_limit {
            let mut limits = Limits::default();
            let (mut rejected, mut accepted) = (0, 8192);
            while accepted - rejected > 1 {
                let candidate = (rejected + accepted) / 2;
                set_limit(&mut limits, candidate);
                if extract_path_with_options(path, &limits, ExtractOptions::default()).is_ok() {
                    accepted = candidate;
                } else {
                    rejected = candidate;
                }
            }
            set_limit(&mut limits, rejected);
            let expected =
                extract_path_with_options(path, &limits, ExtractOptions::default()).unwrap_err();
            let actual = extract_range_read_path(path, range, false, &limits)
                .err()
                .unwrap();
            assert_eq!(actual.to_string(), expected.to_string());
            set_limit(&mut limits, accepted);
            extract_range_read_path(path, range, false, &limits).unwrap();
        }
    });
}

#[test]
fn private_snapshots_match_repeated_extension_rows_and_joint_resource_boundaries() {
    let package = parts(
        r#"<sheetData xmlns:v="urn:vendor">
        <row r="1" v:saved="α"><c r="A1"><v>3</v></c></row><row r="2" v:saved="α"/>
        <row r="3" v:saved="α"/><row r="4" v:saved="α"/><row r="5" v:saved="α"/>
        <row r="6" xmlns:v="urn:other" v:saved="β"/><row r="7" v:saved="α"/>
    </sheetData><extLst><ext uri="later"/></extLst>"#,
    );
    with_workbook_file(&bytes(package), |path| {
        let limits = Limits::default();
        let full = extract_path_with_options(path, &limits, ExtractOptions::default()).unwrap();
        let row_count = full
            .extension_content
            .iter()
            .filter(|record| record.element.name.local_name == "row")
            .count();
        assert_eq!(row_count, 7);
        assert_eq!(
            extract_sheet_inventory_path(path, &limits)
                .unwrap()
                .summary(),
            SheetInventory::from(&full)
        );
        let request = ReadRequest {
            sheet: "Evidence".into(),
            range: "A1".parse().unwrap(),
            cells_only: true,
            options: QueryOptions::default(),
        };
        let actual = extract_cells_read_path(path, "A1", &limits)
            .unwrap()
            .read(
                SheetSelector::NameOrId("Evidence"),
                request.options.clone(),
                &limits,
            )
            .unwrap();
        let expected = query::read(&full, &request, &limits).unwrap();
        assert_eq!(
            query::bounded_json(&actual, limits.max_output_bytes).unwrap(),
            query::bounded_json(&expected, limits.max_output_bytes).unwrap()
        );

        let threshold = |assign: fn(&mut Limits, u64)| {
            let (mut low, mut high) = (0, 65536);
            while high - low > 1 {
                let middle = (low + high) / 2;
                let mut limits = Limits::default();
                assign(&mut limits, middle);
                if extract_path_with_options(path, &limits, ExtractOptions::default()).is_ok() {
                    high = middle;
                } else {
                    low = middle;
                }
            }
            high
        };
        let metadata = threshold(|limits, value| limits.max_metadata_items = value);
        let text = threshold(|limits, value| limits.max_decoded_text_bytes = value);
        for (items, bytes) in [
            (metadata, text),
            (metadata - 1, text),
            (metadata, text - 1),
            (metadata - 1, text - 1),
        ] {
            let limits = Limits {
                max_metadata_items: items,
                max_decoded_text_bytes: bytes,
                ..Limits::default()
            };
            let expected = extract_path_with_options(path, &limits, ExtractOptions::default())
                .err()
                .map(|e| e.to_string());
            assert_eq!(expected.is_none(), items == metadata && bytes == text);
            assert_eq!(
                extract_sheet_inventory_path(path, &limits)
                    .err()
                    .map(|e| e.to_string()),
                expected
            );
            assert_eq!(
                extract_cells_read_path(path, "A1", &limits)
                    .err()
                    .map(|e| e.to_string()),
                expected
            );
        }
    });
}

#[test]
fn private_snapshots_preserve_extension_coverage_and_ordinary_read_order() {
    let mut package = parts(
        r#"<sheetData><row r="1" xmlns:v="urn:row" v:flag="qualified"><c r="A1"><v>3</v></c></row></sheetData>
        <extLst><ext uri="after-row"><v:child xmlns:v="urn:private">saved</v:child></ext></extLst>"#,
    );
    package.insert(
        "aaa.xml".into(),
        r#"<v:first xmlns:v="urn:first">before</v:first>"#.into(),
    );
    package.insert(
        "zzz.xml".into(),
        r#"<v:last xmlns:v="urn:last">after</v:last>"#.into(),
    );
    let bytes = bytes(package);
    let limits = Limits::default();
    let canonical = extract_bytes(bytes.clone(), &limits).unwrap();
    assert_eq!(
        canonical
            .extension_content
            .iter()
            .map(|entry| entry.source_part.as_str())
            .collect::<Vec<_>>(),
        [
            "aaa.xml",
            "xl/worksheets/sheet1.xml",
            "xl/worksheets/sheet1.xml",
            "zzz.xml"
        ],
    );
    assert_eq!(
        status(&canonical, "extensions"),
        CoverageStatus::PresentButUnsupported
    );
    assert_eq!(
        status(&canonical, "extension_content"),
        CoverageStatus::Extracted
    );
    assert_eq!(
        inventory_from_bytes(&bytes, &limits).unwrap(),
        SheetInventory::from(&canonical),
    );
    with_workbook_file(&bytes, |path| {
        let canonical =
            extract_path_with_options(path, &limits, ExtractOptions::default()).unwrap();
        for cells_only in [false, true] {
            let snapshot = extract_range_read_path(path, "A1", cells_only, &limits).unwrap();
            let request = ReadRequest {
                options: QueryOptions::default(),
                sheet: "Evidence".into(),
                range: "A1".parse().unwrap(),
                cells_only,
            };
            let actual = snapshot
                .read(
                    SheetSelector::NameOrId("Evidence"),
                    request.options.clone(),
                    &limits,
                )
                .unwrap();
            let expected = query::read(&canonical, &request, &limits).unwrap();
            assert_eq!(
                query::bounded_json(&actual, limits.max_output_bytes).unwrap(),
                query::bounded_json(&expected, limits.max_output_bytes).unwrap(),
            );
        }
    });
}

#[test]
fn worksheet_inventory_preserves_streamed_and_discarded_feature_evidence() {
    let workbook = extract(parts(
        r#"<sheetData><row r="1" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:future="urn:future"><mc:AlternateContent><mc:Choice Requires="future"><c r="A1" t="inlineStr"><is><r><t>hidden_x0000_</t></r></is></c><conditionalFormatting/><dataValidations/></mc:Choice><mc:Fallback><c r="A1"><f>1+1</f><v>2</v></c></mc:Fallback></mc:AlternateContent></row></sheetData><mergeCells><mergeCell ref="B2:C2"/></mergeCells>"#,
    ));
    assert_eq!(workbook.sheets[0].cells.len(), 1);
    assert_eq!(status(&workbook, "formulas"), CoverageStatus::Extracted);
    assert_eq!(
        status(&workbook, "merged_ranges"),
        CoverageStatus::Extracted
    );
    for feature in [
        "extensions",
        "ooxml_text_escapes",
        "rich_text_formatting",
        "data_validation",
    ] {
        assert_eq!(
            status(&workbook, feature),
            CoverageStatus::PresentButUnsupported
        );
    }
    assert_eq!(
        workbook
            .package_parts
            .iter()
            .find(|part| part.path == "xl/worksheets/sheet1.xml")
            .unwrap()
            .coverage,
        CoverageStatus::PresentButUnsupported
    );
}

#[test]
fn unlinked_worksheets_still_receive_validation_and_inventory() {
    let mut package = parts("<sheetData/>");
    package.insert("xl/worksheets/orphan.xml".into(), format!(r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1"><f>1+1</f><v>2</v></c></row></sheetData></worksheet>"#));
    let workbook = extract(package.clone());
    assert!(workbook.sheets[0].cells.is_empty());
    assert_eq!(
        status(&workbook, "formulas"),
        CoverageStatus::PresentButUnsupported
    );
    package.insert(
        "xl/worksheets/orphan.xml".into(),
        "<worksheet><broken></worksheet>".into(),
    );
    assert!(extract_bytes(bytes(package), &Limits::default()).is_err());
}

#[test]
fn producer_properties_require_the_expected_root_and_direct_child_namespace() {
    for namespace in [PROPERTIES, STRICT_PROPERTIES] {
        let mut package = parts("<sheetData/>");
        package.insert("docProps/app.xml".into(), format!(r#"<Properties xmlns="{namespace}" xmlns:foreign="urn:foreign"><foreign:Application>Wrong</foreign:Application><foreign:AppVersion>Wrong</foreign:AppVersion><Application>  HanCell  </Application><AppVersion>12.0300</AppVersion></Properties>"#));
        let producer = extract(package).producer.unwrap();
        assert_eq!(producer.application.as_deref(), Some("  HanCell  "));
        assert_eq!(producer.version.as_deref(), Some("12.0300"));
    }
    let mut package = parts("<sheetData/>");
    package.insert("docProps/app.xml".into(), format!(r#"<Properties xmlns="{PROPERTIES}" xmlns:foreign="urn:foreign"><foreign:Application>Wrong</foreign:Application></Properties>"#));
    assert!(extract(package).producer.unwrap().application.is_none());
}

#[test]
fn invalid_or_ambiguous_producer_properties_fail_without_fabricated_metadata() {
    for body in [
        "<Properties xmlns=\"urn:foreign\"><Application>Wrong</Application></Properties>"
            .to_owned(),
        format!(
            r#"<NotProperties xmlns="{PROPERTIES}"><Application>Wrong</Application></NotProperties>"#
        ),
        format!(
            r#"<Properties xmlns="{PROPERTIES}"><Application>A</Application><Application>B</Application></Properties>"#
        ),
        format!(
            r#"<Properties xmlns="{PROPERTIES}"><Application>A<b>B</b>C</Application></Properties>"#
        ),
    ] {
        let mut package = parts("<sheetData/>");
        package.insert("docProps/app.xml".into(), body.clone());
        assert!(
            extract_bytes(bytes(package), &Limits::default()).is_err(),
            "{body}"
        );
    }
}

fn core_properties(body: &str) -> String {
    format!(
        r#"<coreProperties xmlns="{CORE_PROPERTIES}" xmlns:a="{DC}" xmlns:b="{TERMS}" xmlns:x="urn:foreign">{body}</coreProperties>"#
    )
}

#[test]
fn core_properties_preserve_saved_text_and_require_the_expected_qnames() {
    let mut package = parts("<sheetData/>");
    package.insert(
        CORE_PATH.into(),
        core_properties(
            r#"<x:title>foreign</x:title><a:title>  한글 &amp; <![CDATA[<x>]]>  </a:title><a:creator/><x:box><a:description>nested</a:description></x:box><a:description>First&#10;Second</a:description><a:modified>wrong namespace</a:modified><b:created>2026-11-24T15:58:03.509</b:created><b:modified>2026-11-25T01:03:04+09:00</b:modified>"#,
        ),
    );
    let workbook = extract(package.clone());
    let expected = CoreProperties {
        source_part: CORE_PATH.into(),
        title: Some("  한글 & <x>  ".into()),
        creator: Some(String::new()),
        description: Some("First\nSecond".into()),
        created: Some("2026-11-24T15:58:03.509".into()),
        modified: Some("2026-11-25T01:03:04+09:00".into()),
    };
    assert_eq!(workbook.core_properties.as_ref(), Some(&expected));
    assert_eq!(
        status(&workbook, "core_properties"),
        CoverageStatus::Extracted
    );
    assert_eq!(
        workbook
            .package_parts
            .iter()
            .find(|part| part.path == CORE_PATH)
            .unwrap()
            .coverage,
        CoverageStatus::Extracted
    );
    let input = bytes(package);
    let saved = extract_saved_values_bytes(input.clone(), &Limits::default()).unwrap();
    assert_eq!(saved.workbook().core_properties.as_ref(), Some(&expected));
    let limits = Limits::default();
    let snapshot = untack_core::spreadsheet::extract_bytes(input, &limits, false).unwrap();
    for mode in [
        untack_core::spreadsheet::ProjectionMode::Metadata,
        untack_core::spreadsheet::ProjectionMode::Cells,
    ] {
        let output = snapshot
            .bounded_json(
                untack_core::spreadsheet::Selection {
                    mode,
                    ..Default::default()
                },
                &limits,
            )
            .unwrap();
        let projection: serde_json::Value = serde_json::from_slice(&output).unwrap();
        if mode == untack_core::spreadsheet::ProjectionMode::Metadata {
            assert_eq!(
                projection["core_properties"],
                serde_json::to_value(&expected).unwrap()
            );
        } else {
            assert!(projection.get("core_properties").is_none());
        }
    }
}

#[test]
fn core_properties_use_terms_title_when_elements_title_is_missing_or_blank() {
    for (body, expected) in [
        ("<b:title>Fallback</b:title>", "Fallback"),
        (
            "<a:title> </a:title><b:title>Fallback</b:title>",
            "Fallback",
        ),
        (
            "<b:title>Fallback</b:title><a:title>Primary</a:title>",
            "Primary",
        ),
    ] {
        let mut package = parts("<sheetData/>");
        package.insert(CORE_PATH.into(), core_properties(body));
        assert_eq!(
            extract(package).core_properties.unwrap().title.as_deref(),
            Some(expected)
        );
    }
}

#[test]
fn unused_or_ambiguous_terms_titles_preserve_recognized_core_properties() {
    for (titles, title) in [
        (
            "<b:title>First</b:title><a:title>Primary</a:title><b:title>Second</b:title>",
            Some("Primary"),
        ),
        (
            "<b:title><x:extra>Nested</x:extra></b:title><a:title>Primary</a:title>",
            Some("Primary"),
        ),
        ("<b:title>First</b:title><b:title>Second</b:title>", None),
        ("<b:title><x:extra>Nested</x:extra></b:title>", None),
    ] {
        let mut package = parts("<sheetData/>");
        package.insert(
            CORE_PATH.into(),
            core_properties(&format!("{titles}<a:creator>Editor</a:creator>")),
        );
        let properties = extract(package).core_properties.unwrap();
        assert_eq!(properties.title.as_deref(), title);
        assert_eq!(properties.creator.as_deref(), Some("Editor"));
    }
}

#[test]
fn core_properties_prefer_root_relationship_then_content_type_over_default_path() {
    let mut package = parts("<sheetData/>");
    package.insert(
        CORE_PATH.into(),
        core_properties("<a:title>Conventional</a:title>"),
    );
    for (path, title) in [
        ("Metadata/Typed.xml", "Typed"),
        ("Metadata/Related.xml", "Related"),
    ] {
        package.insert(
            path.into(),
            core_properties(&format!("<a:title>{title}</a:title>")),
        );
    }
    append(
        &mut package,
        "[Content_Types].xml",
        "</Types>",
        &format!(r#"<Override PartName="/Metadata/Typed.xml" ContentType="{CORE_TYPE}"/>"#),
    );
    let typed = extract(package.clone()).core_properties.unwrap();
    assert_eq!(typed.source_part, "Metadata/Typed.xml");
    assert_eq!(typed.title.as_deref(), Some("Typed"));
    append(
        &mut package,
        "_rels/.rels",
        "</Relationships>",
        &format!(
            r#"<Relationship Id="core" Type="{PACKAGE_REL}/metadata/core-properties" Target="/metadata/Related.xml"/>"#
        ),
    );
    let related = extract(package).core_properties.unwrap();
    assert_eq!(related.source_part, "Metadata/Related.xml");
    assert_eq!(related.title.as_deref(), Some("Related"));
}

#[test]
fn malformed_core_properties_preserve_worksheet_evidence() {
    for core in [
        String::from(r#"<coreProperties xmlns="urn:wrong"/>"#),
        core_properties("<a:title>A</a:title><a:title/>"),
        core_properties("<a:title>A<b:other>B</b:other>C</a:title>"),
        core_properties("<a:title>A"),
    ] {
        let mut package = parts("<sheetData><row><c><v>42</v></c></row></sheetData>");
        package.insert(CORE_PATH.into(), core.clone());
        let workbook = extract(package);
        assert!(workbook.core_properties.is_none(), "{core}");
        assert_eq!(
            workbook.sheets[0].cells[0].stored.value,
            Some(CellValue::Number(42.0))
        );
        assert_eq!(
            status(&workbook, "core_properties"),
            CoverageStatus::PresentButUnsupported
        );
        assert!(workbook.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "invalid_core_properties"
                && diagnostic.part.as_deref() == Some(CORE_PATH)
        }));
    }
}

#[test]
fn core_properties_do_not_fall_back_from_invalid_explicit_relationships() {
    for relationships in [
        r#"<Relationship Id="first" Target="https://example.invalid/core.xml" TargetMode="External"/>"#,
        r#"<Relationship Id="first" Target="missing.xml"/>"#,
        r#"<Relationship Id="first" Target="xl/worksheets/sheet1.xml"/>"#,
        r#"<Relationship Id="first" Target="docProps/core.xml"/><Relationship Id="second" Target="docProps/core.xml"/>"#,
    ] {
        let mut package = parts("<sheetData/>");
        package.insert(
            CORE_PATH.into(),
            core_properties("<a:title>Decoy</a:title>"),
        );
        append(
            &mut package,
            "_rels/.rels",
            "</Relationships>",
            &relationships.replace(
                "<Relationship ",
                &format!(r#"<Relationship Type="{PACKAGE_REL}/metadata/core-properties" "#),
            ),
        );
        let workbook = extract(package);
        assert!(workbook.core_properties.is_none(), "{relationships}");
        assert_eq!(
            status(&workbook, "core_properties"),
            CoverageStatus::PresentButUnsupported
        );
    }
}

#[test]
fn duplicate_core_properties_content_types_preserve_worksheet_evidence() {
    let mut package = parts("<sheetData/>");
    for path in [CORE_PATH, "metadata/second.xml"] {
        append(
            &mut package,
            "[Content_Types].xml",
            "</Types>",
            &format!(r#"<Override PartName="/{path}" ContentType="{CORE_TYPE}"/>"#),
        );
    }
    package.insert(
        CORE_PATH.into(),
        core_properties("<a:title>Decoy</a:title>"),
    );
    package.insert(
        "metadata/second.xml".into(),
        core_properties("<a:title>Broken"),
    );
    let workbook = extract(package);
    assert!(workbook.core_properties.is_none());
    assert_eq!(
        status(&workbook, "core_properties"),
        CoverageStatus::PresentButUnsupported
    );
    assert_eq!(workbook.sheets[0].name, "Evidence");
}

#[test]
fn core_properties_account_for_xml_and_retained_text_limits() {
    let mut package = parts("<sheetData/>");
    let xml_limits = Limits {
        max_string_bytes: 1024,
        ..Limits::default()
    };
    let model_limits = Limits {
        max_decoded_text_bytes: 2048,
        ..Limits::default()
    };
    let metadata_limits = Limits {
        max_metadata_items: 0,
        ..Limits::default()
    };
    assert!(extract_bytes(bytes(package.clone()), &model_limits).is_ok());
    package.insert(
        CORE_PATH.into(),
        core_properties(&format!(
            "<a:description>{}</a:description>",
            "a".repeat(4096)
        )),
    );
    let input = bytes(package);
    assert!(matches!(
        extract_bytes(input.clone(), &xml_limits),
        Err(PackageError::Xml(XmlError::Limit(limit))) if limit.resource == "XML text bytes"
    ));
    assert!(matches!(
        extract_bytes(input.clone(), &model_limits),
        Err(PackageError::Limit(limit)) if limit.resource == "decoded model text bytes"
    ));
    assert!(matches!(
        extract_bytes(input, &metadata_limits),
        Err(PackageError::Limit(limit)) if limit.resource == "metadata items"
    ));
}

#[test]
fn optional_core_properties_round_trip_and_older_models_still_deserialize() {
    let mut package = parts("<sheetData/>");
    let old = serde_json::to_value(extract(package.clone())).unwrap();
    assert!(old.get("core_properties").is_none());
    assert!(
        serde_json::from_value::<Workbook>(old)
            .unwrap()
            .core_properties
            .is_none()
    );
    package.insert(CORE_PATH.into(), core_properties("<a:title/>"));
    let workbook = extract(package);
    let serialized = serde_json::to_value(&workbook).unwrap();
    assert_eq!(
        serialized["core_properties"],
        serde_json::json!({"source_part": CORE_PATH, "title": ""})
    );
    assert_eq!(
        serde_json::from_value::<Workbook>(serialized).unwrap(),
        workbook
    );
}

#[test]
fn bundled_hancell_ooxml_retains_core_creator_and_timestamp() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/hancell/function-alias-ooxml.cell");
    let workbook = untack_core::extract::extract_path(path, &Limits::default()).unwrap();
    let properties = workbook.core_properties.unwrap();
    assert_eq!(properties.source_part, CORE_PATH);
    assert_eq!(properties.creator.as_deref(), Some("Untack QA"));
    assert_eq!(
        properties.created.as_deref(),
        Some("2026-11-25T14:18:01.046")
    );
}

#[test]
fn text_escapes_decode_once_without_changing_raw_evidence_or_run_boundaries() {
    let workbook = extract(parts(
        r#"<sheetData><row r="1">
      <c r="A1" t="inlineStr"><is><t>한_x000D_글_xD83D__xDE00__x005F_x0041_</t></is></c>
      <c r="B1" t="str"><f>"_x0041_"</f><v>_x0042_</v></c>
      <c r="C1" t="inlineStr"><is><r><t>_x00</t></r><r><t>41_</t></r></is></c>
    </row></sheetData>"#,
    ));
    let cells = &workbook.sheets[0].cells;
    assert_eq!(
        cells[0].stored.value,
        Some(CellValue::String("한\r글😀_x0041_".into()))
    );
    assert_eq!(
        cells[0].stored.source_text.as_deref(),
        Some("한_x000D_글_xD83D__xDE00__x005F_x0041_")
    );
    let formula = cells[1].formula.as_ref().unwrap();
    assert_eq!(formula.text, "\"_x0041_\"");
    assert_eq!(formula.cache.raw, RawValue::Text("_x0042_".into()));
    assert_eq!(formula.cache.value, Some(CellValue::String("B".into())));
    assert_eq!(
        cells[2].stored.value,
        Some(CellValue::String("_x0041_".into()))
    );
}

#[test]
fn row_column_and_base_formats_resolve_with_explicit_cell_precedence() {
    let mut package = parts(
        r#"<cols><col min="1" max="4" style="1"/></cols>
    <sheetData><row r="1" s="2" customFormat="1"><c r="A1"><v>42663</v></c><c r="B1" s="0"><v>7</v></c></row>
    <row r="2"><c r="A2"><v>42663</v></c><c r="B2" s="3"><v>42663</v></c></row>
    <row r="3" s="2" customFormat="0"><c r="A3"><v>42663</v></c></row></sheetData>"#,
    );
    append(
        &mut package,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
    );
    package.insert(
        "xl/styles.xml".into(),
        format!(
            r#"<styleSheet xmlns="{MAIN}">
    <cellStyleXfs><xf numFmtId="14"/></cellStyleXfs><cellXfs>
    <xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="9"/>
    <xf numFmtId="165" xfId="0" applyNumberFormat="0"/>
    </cellXfs><numFmts><numFmt numFmtId="165" formatCode="000000"/></numFmts></styleSheet>"#
        ),
    );
    let workbook = extract(package.clone());
    let sheet = &workbook.sheets[0];
    for (address, origin, id) in [
        ("A1", "row", 9),
        ("A2", "column", 14),
        ("B2", "cell", 14),
        ("A3", "column", 14),
    ] {
        let style = sheet
            .cell(address.parse().unwrap())
            .unwrap()
            .style
            .as_ref()
            .unwrap();
        let effective = style.effective_number_format.as_ref().unwrap();
        assert_eq!(effective.source, origin);
        assert_eq!(effective.number_format_id, id);
    }
    let explicit = sheet
        .cell("B1".parse().unwrap())
        .unwrap()
        .style
        .as_ref()
        .unwrap();
    assert_eq!(explicit.style_index, Some(0));
    assert!(explicit.effective_number_format.is_none());
    let base = sheet
        .cell("B2".parse().unwrap())
        .unwrap()
        .style
        .as_ref()
        .unwrap();
    assert_eq!(base.number_format_id, Some(165));
    assert_eq!(
        base.effective_number_format.as_ref().unwrap().base_xf_id,
        Some(0)
    );
    assert_eq!(
        status(&workbook, "style_inheritance"),
        CoverageStatus::Extracted
    );
    let limits = Limits::default();
    let snapshot = untack_core::spreadsheet::extract_bytes(bytes(package), &limits, false).unwrap();
    let json = snapshot.bounded_json(Default::default(), &limits).unwrap();
    let projected: serde_json::Value = serde_json::from_slice(&json).unwrap();
    let cells = projected["sheets"][0]["cells"].as_array().unwrap();
    assert!(cells.contains(&serde_json::json!([
        2, 2, "2016-10-20", {"kind":"number","raw":"42663","number_format_id":165,"effective_number_format_id":14}
    ])));
}

#[test]
fn shared_strings_preserve_source_and_decode_typed_values() {
    let mut package = parts(
        r#"<sheetData><row r="1"><c t="s"><v>0</v></c><c t="s"><v>1</v></c></row></sheetData>"#,
    );
    append(
        &mut package,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(
            r#"<Relationship Id="strings" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/>"#
        ),
    );
    package.insert("xl/sharedStrings.xml".into(),format!(r#"<sst xmlns="{MAIN}"><si><t>_x0041__x005F_x0042_</t></si><si><r><t>_x00</t></r><r><t>41_</t></r></si></sst>"#));
    let book = extract(package);
    assert_eq!(
        book.sheets[0].cells[0].stored.raw_value,
        RawValue::Text("0".into())
    );
    assert_eq!(
        book.sheets[0].cells[0].stored.source_text.as_deref(),
        Some("_x0041__x005F_x0042_")
    );
    assert_eq!(
        book.sheets[0].cells[0].stored.value,
        Some(CellValue::String("A_x0042_".into()))
    );
    assert_eq!(
        book.sheets[0].cells[1].stored.value,
        Some(CellValue::String("_x0041_".into()))
    );
}

#[test]
fn large_shared_strings_preserve_unreferenced_escapes_and_extension_evidence() {
    let mut package = parts(r#"<sheetData><row r="1"><c t="s"><v>0</v></c></row></sheetData>"#);
    append(
        &mut package,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(
            r#"<Relationship Id="strings" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/>"#
        ),
    );
    let filler = "<si><t>abcdefghijklmnopqrstuvé</t></si>".repeat(8000);
    for extra_attribute in [
        "",
        r#" xmlns:other="urn:untack:test" other:flag="preserve""#,
    ] {
        package.insert(
            "xl/sharedStrings.xml".into(),
            format!(
                r#"<sst xmlns="{MAIN}"><si><t{extra_attribute} xml:space="preserve"> _x0041_ </t></si><si><t>_x0042_</t></si>{filler}</sst>"#,
            ),
        );
        let workbook = extract(package.clone());
        let cell = &workbook.sheets[0].cells[0].stored;
        assert_eq!(cell.source_text.as_deref(), Some(" _x0041_ "));
        assert_eq!(cell.value, Some(CellValue::String(" A ".into())));
        assert_eq!(
            status(&workbook, "ooxml_text_escapes"),
            CoverageStatus::PresentButUnsupported
        );
        let sst_evidence = workbook
            .extension_content
            .iter()
            .filter(|entry| entry.source_part == "xl/sharedStrings.xml")
            .count();
        assert_eq!(sst_evidence, usize::from(!extra_attribute.is_empty()));
    }
}

#[test]
fn invalid_inherited_references_and_column_conflicts_stay_unresolved() {
    let mut package = parts(
        r#"<cols><col min="1" max="2" style="0"/><col min="2" max="3" style="1"/></cols>
    <sheetData><row r="1" s="1" customFormat="FALSE"><c r="A1"><v>42663</v></c><c r="B1"><v>42663</v></c><c r="C1"><v>42663</v></c></row>
    <row r="2" s="999" customFormat="1"><c r="A2"><v>42663</v></c></row><row r="3" s="1"><c r="A3"><v>42663</v></c></row><row r="4" customFormat="1"><c r="A4"><v>42663</v></c></row></sheetData>"#,
    );
    append(
        &mut package,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
    );
    package.insert("xl/styles.xml".into(),format!(r#"<styleSheet xmlns="{MAIN}"><cellXfs><xf numFmtId="14"/><xf numFmtId="9"/></cellXfs></styleSheet>"#));
    let book = extract(package);
    let sheet = &book.sheets[0];
    assert_eq!(
        sheet.cells[0]
            .style
            .as_ref()
            .unwrap()
            .effective_number_format
            .as_ref()
            .unwrap()
            .source,
        "column"
    );
    for (address, source) in [("A3", "column"), ("A4", "row")] {
        assert_eq!(
            sheet
                .cell(address.parse().unwrap())
                .unwrap()
                .style
                .as_ref()
                .unwrap()
                .effective_number_format
                .as_ref()
                .unwrap()
                .source,
            source
        );
    }
    assert!(sheet.cell("B1".parse().unwrap()).unwrap().style.is_none());
    assert!(sheet.cell("A2".parse().unwrap()).unwrap().style.is_none());
    assert_eq!(
        status(&book, "style_inheritance"),
        CoverageStatus::PresentButUnsupported
    );
    let html = untack_core::tables::read_table_html(
        &book,
        "sheet:1",
        "A1".parse().unwrap(),
        &Default::default(),
    )
    .unwrap();
    assert!(html.html.contains("2016-10-20"));
}

#[test]
fn repeated_worksheet_column_groups_keep_metadata_and_saved_number_formats() {
    let first = r#"<col min="1" max="1" style="1"/>"#;
    let second = r#"<col min="2" max="2" hidden="1" style="2"/>"#;
    let metadata_limit = Limits {
        // Three cell formats, one row, and two column records.
        max_metadata_items: 6,
        ..Limits::default()
    };
    let low_limit = Limits {
        max_metadata_items: 5,
        ..metadata_limit.clone()
    };

    for (main, rel) in [(MAIN, REL), (STRICT_MAIN, STRICT_REL)] {
        for columns in [
            format!("<cols>{first}{second}</cols>"),
            format!("<cols>{first}</cols><cols>{second}</cols>"),
        ] {
            let mut package = parts(&format!(
                r#"{columns}<sheetData><row r="1"><c r="A1"><v>45292.5</v></c><c r="B1"><f>A1</f><v>45292.5</v></c></row></sheetData>"#,
            ));
            append(
                &mut package,
                "xl/_rels/workbook.xml.rels",
                "</Relationships>",
                &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
            );
            package.insert("xl/styles.xml".into(), format!(
                r#"<styleSheet xmlns="{MAIN}"><cellXfs><xf numFmtId="0"/><xf numFmtId="14"/><xf numFmtId="22"/></cellXfs></styleSheet>"#,
            ));
            for xml in package.values_mut() {
                *xml = xml.replace(MAIN, main).replace(REL, rel);
            }

            let source = bytes(package);
            let evidence = extract_bytes(source.clone(), &metadata_limit).unwrap();
            let saved =
                untack_core::content::extract_saved_values_bytes(source.clone(), &metadata_limit)
                    .unwrap();
            for workbook in [&evidence, saved.workbook()] {
                let sheet = &workbook.sheets[0];
                let ranges: Vec<_> = sheet
                    .columns
                    .iter()
                    .map(|col| (col.first, col.last, col.hidden, col.style_index))
                    .collect();
                assert_eq!(ranges, [(1, 1, false, Some(1)), (2, 2, true, Some(2))]);
                let formats: Vec<_> = sheet
                    .cells
                    .iter()
                    .map(|cell| {
                        let format = cell
                            .style
                            .as_ref()
                            .unwrap()
                            .effective_number_format
                            .as_ref()
                            .unwrap();
                        (format.source.as_str(), format.number_format_id)
                    })
                    .collect();
                assert_eq!(formats, [("column", 14), ("column", 22)]);
            }
            let markdown =
                untack_core::export::markdown(saved.workbook(), None, &Limits::default()).unwrap();
            assert!(markdown.contains("2024-01-01|2024-01-01T12:00:00\n"));

            for result in [
                extract_bytes(source.clone(), &low_limit).map(|_| ()),
                untack_core::content::extract_saved_values_bytes(source, &low_limit).map(|_| ()),
            ] {
                let error = result.unwrap_err();
                let PackageError::Limit(limit) = error else {
                    panic!("unexpected worksheet metadata budget error {error}");
                };
                assert_eq!(
                    (limit.resource.as_str(), limit.limit, limit.actual),
                    ("metadata items", 5, 6)
                );
            }
        }
    }
}

#[test]
fn ooxml_style_records_consume_the_exact_metadata_allowance() {
    let mut package = parts("<sheetData/>");
    append(
        &mut package,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
    );
    package.insert("xl/styles.xml".into(), format!(
        r#"<styleSheet xmlns="{MAIN}"><numFmts><numFmt numFmtId="164" formatCode="0.00"/></numFmts><cellXfs><xf numFmtId="164"/></cellXfs><cellStyleXfs><xf numFmtId="0"/></cellStyleXfs></styleSheet>"#,
    ));
    let source = bytes(package);
    for allowance in 0..3 {
        let limits = Limits {
            max_metadata_items: allowance,
            ..Limits::default()
        };
        let error = extract_bytes(source.clone(), &limits)
            .err()
            .expect("retained styles must use the metadata allowance");
        let PackageError::Limit(limit) = error else {
            panic!("unexpected style budget error {error}");
        };
        assert_eq!(limit.resource, "metadata items");
        assert_eq!((limit.limit, limit.actual), (allowance, allowance + 1));
    }
    let limits = Limits {
        max_metadata_items: 3,
        ..Limits::default()
    };
    let book = extract_bytes(source, &limits).unwrap();
    assert_eq!(book.styles.number_formats.len(), 1);
    assert_eq!(book.styles.cell_formats.len(), 1);
    assert_eq!(book.styles.cell_style_formats.len(), 1);
}

#[test]
fn consecutive_worksheet_merges_keep_record_order_and_recovery() {
    let body = r#"<sheetData/><mergeCells count="6"><mergeCell ref="A1:B1"/><mergeCell ref="B2:C2"/><mergeCell ref="$c$3:$d$3"/><mergeCell ref="XFD4:XFE4"/><mergeCell ref="XFE5:XFF5"/><mergeCell ref="&#69;6:F6"/></mergeCells>"#;
    let source = bytes(parts(body));
    let book = extract_bytes(source.clone(), &Limits::default()).unwrap();
    let sheet = &book.sheets[0];
    let actual: Vec<_> = sheet
        .merges
        .iter()
        .map(|merge| merge.range.to_string())
        .collect();
    assert_eq!(actual, ["A1:B1", "B2:C2", "C3:D3", "XFD4", "E6:F6"]);
    assert!(
        sheet
            .diagnostics
            .iter()
            .any(|d| d.code == "clipped_merge_range")
    );
    assert!(
        sheet
            .diagnostics
            .iter()
            .any(|d| d.code == "out_of_bounds_merge")
    );
    assert_eq!(
        inventory_from_bytes(&source, &Limits::default()).unwrap(),
        SheetInventory::from(&book)
    );

    let source = bytes(parts(
        r#"<sheetData/><mergeCells><mergeCell ref="A1:B1"/><mergeCell ref="A2:B2"/><mergeCell ref="A3:B3"/><mergeCell ref="bad"/></mergeCells>"#,
    ));
    let limits = Limits {
        max_metadata_items: 2,
        ..Limits::default()
    };
    assert!(matches!(
        extract_bytes(source.clone(), &limits),
        Err(PackageError::Limit(limit)) if limit.resource == "metadata items" && limit.actual == 3
    ));
    let error = extract_bytes(source, &Limits::default()).unwrap_err();
    assert!(
        error.to_string().contains("invalid cell range: bad"),
        "{error}"
    );
}

#[test]
fn ooxml_retained_worksheet_records_consume_the_exact_metadata_allowance() {
    let mut package = parts(
        r#"<cols><col min="2" max="3" width="12"/></cols>
        <sheetData><row r="1"><c r="A1"><v>42</v></c><c r="B1"/><c r="C1"/>
          <c r="D1"/><c r="E1"/><c r="F1"/></row></sheetData>
        <mergeCells count="1"><mergeCell ref="A2:B2"/></mergeCells>
        <hyperlinks><hyperlink ref="A1" location="Evidence!A1" display="Open"/></hyperlinks>"#,
    );
    append(
        &mut package,
        "[Content_Types].xml",
        "</Types>",
        r#"<Override PartName="/xl/comments1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml"/>"#,
    );
    package.insert(
        "xl/worksheets/_rels/sheet1.xml.rels".into(),
        format!(
            r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="comments" Type="{REL}/comments" Target="../comments1.xml"/></Relationships>"#
        ),
    );
    package.insert(
        "xl/comments1.xml".into(),
        format!(
            r#"<comments xmlns="{MAIN}"><authors><author>Kim</author></authors><commentList>
            <comment ref="A1" authorId="0"><text><t>Attached note</t></text></comment>
            <comment ref="D9" authorId="0"><text><t>Unattached note</t></text></comment>
            </commentList></comments>"#
        ),
    );
    let source = bytes(package);
    for allowance in 0..6 {
        let limits = Limits {
            max_metadata_items: allowance,
            ..Limits::default()
        };
        for result in [
            extract_bytes(source.clone(), &limits).map(|_| ()),
            untack_core::content::extract_saved_values_bytes(source.clone(), &limits).map(|_| ()),
        ] {
            let error =
                result.expect_err("retained worksheet records must use the metadata allowance");
            let PackageError::Limit(limit) = error else {
                panic!("unexpected worksheet metadata budget error {error}");
            };
            assert_eq!(limit.resource, "metadata items");
            assert_eq!((limit.limit, limit.actual), (allowance, allowance + 1));
        }
    }

    let limits = Limits {
        max_metadata_items: 6,
        ..Limits::default()
    };
    let canonical = extract_bytes(source.clone(), &limits).unwrap();
    let saved = untack_core::content::extract_saved_values_bytes(source, &limits).unwrap();
    assert_eq!(saved.report().omitted_blank_cells, 5);
    for workbook in [&canonical, saved.workbook()] {
        let sheet = &workbook.sheets[0];
        assert_eq!(sheet.rows.len(), 1);
        assert_eq!(sheet.columns.len(), 1);
        assert_eq!(sheet.merges.len(), 1);
        assert_eq!(sheet.hyperlinks.len(), 1);
        assert_eq!(sheet.cells[0].comments[0].text, "Attached note");
        assert_eq!(sheet.unattached_comments[0].comment.text, "Unattached note");
    }
}

#[test]
fn disabled_number_formats_follow_the_same_rule_for_cells_rows_and_columns() {
    let mut package = parts(
        r#"<cols><col min="2" max="2" style="1"/></cols>
        <sheetData>
          <row r="1"><c r="A1" s="1"><v>42663</v></c><c r="B1"><v>42663</v></c></row>
          <row r="2" s="1" customFormat="1"><c r="A2"><v>42663</v></c><c r="B2" s="2"><v>42663</v></c></row>
        </sheetData>"#,
    );
    append(
        &mut package,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
    );
    package.insert("xl/styles.xml".into(), format!(
        r#"<styleSheet xmlns="{MAIN}">
          <numFmts><numFmt numFmtId="0" formatCode="yyyy-mm-dd"/></numFmts>
          <cellXfs><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="0"/><xf numFmtId="14" applyNumberFormat="1"/></cellXfs>
        </styleSheet>"#,
    ));
    let book = extract(package);
    let disabled = &book.styles.cell_formats[1];
    assert_eq!(disabled.number_format_id, Some(14));
    assert_eq!(disabled.apply_number_format, Some(false));
    for (address, origin) in [("A2", "row"), ("B1", "column")] {
        let format = book.sheets[0]
            .cell(address.parse().unwrap())
            .unwrap()
            .style
            .as_ref()
            .unwrap()
            .effective_number_format
            .as_ref()
            .unwrap();
        assert_eq!(format.source, origin);
        assert_eq!(format.number_format_id, 0, "{address}");
    }
    let html = untack_core::tables::read_table_html(
        &book,
        "sheet:1",
        "A1:B2".parse().unwrap(),
        &Default::default(),
    )
    .unwrap();
    assert_eq!(html.presentation.normalized_date_cells, 1);
    assert!(html.html.contains("2016-10-20"));
}

#[test]
fn explicit_number_format_application_does_not_inherit_a_missing_direct_id() {
    let mut package = parts(
        r#"<cols><col min="1" max="1" style="0"/></cols><sheetData><row r="1"><c r="A1"><v>42663</v></c></row></sheetData>"#,
    );
    append(
        &mut package,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
    );
    package.insert("xl/styles.xml".into(),format!(r#"<styleSheet xmlns="{MAIN}"><cellStyleXfs><xf numFmtId="14"/></cellStyleXfs><cellXfs><xf xfId="0" applyNumberFormat="1"/></cellXfs></styleSheet>"#));
    let book = extract(package);
    let effective = book.sheets[0].cells[0]
        .style
        .as_ref()
        .unwrap()
        .effective_number_format
        .as_ref()
        .unwrap();
    assert_eq!(effective.number_format_id, 0);
    assert_eq!(effective.base_xf_id, None);
}

#[test]
fn agent_context_omits_decoration_and_keeps_number_meaning_and_structure() {
    let body = r#"<cols><col min="1" max="2" hidden="1"/></cols><sheetData><row r="1" hidden="1"><c r="A1" s="0"><v>45292</v></c><c r="B1"><f>A1+1</f><v>45293</v></c><c r="C1" t="inlineStr"><is><r><rPr><b/><color rgb="FF123456"/></rPr><t>한😀</t></r></is></c></row></sheetData><mergeCells><mergeCell ref="C1:D1"/></mergeCells><conditionalFormatting sqref="A1"><cfRule type="expression"><formula>A1&gt;0</formula><dxf><font><color rgb="FFABCDEF"/></font></dxf></cfRule></conditionalFormatting><dataValidations count="1"><dataValidation type="whole" sqref="B1"><formula1>0</formula1></dataValidation></dataValidations>"#;
    let mut package = parts(body);
    append(
        &mut package,
        "xl/_rels/workbook.xml.rels",
        "</Relationships>",
        &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
    );
    package.insert("xl/styles.xml".into(), format!(r#"<styleSheet xmlns="{MAIN}"><fonts><font><name val="Unused Decorative Font"/></font></fonts><fills><fill><patternFill><fgColor rgb="FF123456"/></patternFill></fill></fills><cellXfs count="1"><xf numFmtId="14" fontId="0" fillId="0"/></cellXfs><dxfs><dxf><numFmt numFmtId="invalid"/><font/></dxf></dxfs></styleSheet>"#));
    let original = bytes(package.clone());
    let book = extract_bytes(original.clone(), &Limits::default()).unwrap();
    use sha2::{Digest, Sha256};
    assert_eq!(
        book.source.sha256.as_str(),
        hex::encode(Sha256::digest(&original))
    );
    assert_eq!(book.schema_version, "2.0.0");
    let sheet = &book.sheets[0];
    assert!(sheet.rows[0].hidden && sheet.columns[0].hidden);
    assert_eq!(sheet.merges.len(), 1);
    assert_eq!(
        sheet.cells[0].style.as_ref().unwrap().number_format_id,
        Some(14)
    );
    assert_eq!(sheet.cells[1].formula.as_ref().unwrap().text, "A1+1");
    assert_eq!(
        sheet.cells[2].stored.value,
        Some(CellValue::String("한😀".into()))
    );
    assert_eq!(
        sheet.data_validations.as_ref().unwrap().rules[0]
            .formula1
            .as_deref(),
        Some("0")
    );
    let json = serde_json::to_string(&book).unwrap();
    for omitted in [
        "Unused Decorative Font",
        "FF123456",
        "FFABCDEF",
        "conditional_formattings",
        "differential_formats",
        "differential_number_formats",
        "fontId",
        "fillId",
    ] {
        assert!(!json.contains(omitted), "unexpected decoration: {omitted}");
    }
    let clean = body.replace("<rPr><b/><color rgb=\"FF123456\"/></rPr>", "");
    package.insert(
        "xl/worksheets/sheet1.xml".into(),
        format!(r#"<worksheet xmlns="{MAIN}">{clean}</worksheet>"#),
    );
    let undecorated = extract(package);
    assert_eq!(book.sheets[0].cells, undecorated.sheets[0].cells);
}

#[test]
fn row_column_display_sizes_are_omitted_without_losing_content_metadata() {
    for main in [MAIN, STRICT_MAIN] {
        let mut package = parts(
            r#"<cols><col xmlns:f="urn:foreign" min="2" max="3" width="NaN" customWidth="bad" bestFit="bad" hidden="1" outlineLevel="2" collapsed="1" style="0" f:width="foreign-column"/></cols><sheetData><row xmlns:f="urn:foreign" r="4" ht="not-a-number" customHeight="bad" thickTop="1" thickBot="1" hidden="1" outlineLevel="3" collapsed="1" customFormat="1" s="0" f:ht="foreign-row"><c r="B4"><v>12</v></c></row></sheetData>"#,
        );
        append(
            &mut package,
            "xl/_rels/workbook.xml.rels",
            "</Relationships>",
            &format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#),
        );
        package.insert("xl/styles.xml".into(), format!(r#"<styleSheet xmlns="{MAIN}"><cellXfs count="1"><xf numFmtId="14"/></cellXfs></styleSheet>"#));
        for text in package.values_mut() {
            *text = text.replace(MAIN, main);
        }
        let workbook = extract(package);
        let sheet = &workbook.sheets[0];
        assert_eq!(sheet.cells.len(), 1);
        assert_eq!(sheet.cells[0].address.to_string(), "B4");
        assert_eq!(sheet.cells[0].stored.value, Some(CellValue::Number(12.0)));
        let format = sheet.cells[0]
            .style
            .as_ref()
            .unwrap()
            .effective_number_format
            .as_ref()
            .unwrap();
        assert_eq!(
            (format.source.as_str(), format.number_format_id),
            ("row", 14)
        );
        let row = &sheet.rows[0];
        let col = &sheet.columns[0];
        assert!(row.hidden && col.hidden);
        assert_eq!((row.row, col.first, col.last), (4, 2, 3));
        assert_eq!(row.attributes["outlineLevel"], "3");
        assert_eq!(col.attributes["outlineLevel"], "2");
        assert_eq!(row.attributes["{urn:foreign}ht"], "foreign-row");
        assert_eq!(col.attributes["{urn:foreign}width"], "foreign-column");
        for key in ["ht", "customHeight", "thickTop", "thickBot"] {
            assert!(!row.attributes.contains_key(key));
        }
        for key in ["width", "customWidth", "bestFit"] {
            assert!(!col.attributes.contains_key(key));
        }
        assert!(serde_json::to_value(row).unwrap().get("height").is_none());
        assert!(serde_json::to_value(col).unwrap().get("width").is_none());
        let extensions = serde_json::to_string(&workbook.extension_content).unwrap();
        assert!(extensions.contains("foreign-row") && extensions.contains("foreign-column"));
    }
}

#[test]
fn escaped_formula_citations_count_against_the_decoded_text_budget() {
    let input = include_bytes!("../../../fixtures/hancell/escapes-ooxml.cell");
    let limits = Limits {
        max_decoded_text_bytes: 6_600,
        ..Limits::default()
    };
    assert!(matches!(
        extract_bytes(input.to_vec(), &limits),
        Err(PackageError::Limit(error)) if error.resource == "decoded model text bytes"
    ));
    let limits = Limits {
        max_decoded_text_bytes: 7_400,
        ..limits
    };
    let workbook = extract_bytes(input.to_vec(), &limits).unwrap();
    assert_eq!(
        workbook.sheets[0]
            .cells
            .iter()
            .filter_map(|cell| cell.formula.as_ref())
            .filter(|formula| formula.derived_expression.is_some())
            .count(),
        12
    );
}
