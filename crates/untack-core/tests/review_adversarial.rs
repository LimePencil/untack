//! Independent regressions for evidence-preserving extraction and parser bounds.
//! These hand-authored cases are separate from the producer's implementation tests.

use std::io::{Cursor, Read, Write};
use untack_core::{
    extract::extract_bytes,
    limits::Limits,
    model::{CacheFreshness, CellValue, CoverageStatus, FormulaKind, RawValue},
    package::{Package, PackageError, resolve_relationship_target},
    xml::{XmlError, parse_xml},
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn zip_parts(parts: &[(&str, &[u8])], compression: CompressionMethod) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in parts {
        writer
            .start_file(
                *name,
                SimpleFileOptions::default().compression_method(compression),
            )
            .unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn package_bytes(extra: &[(&str, &[u8])]) -> Vec<u8> {
    let types = br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#;
    let rels = format!(
        r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="root" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
    );
    let workbook = format!(r#"<workbook xmlns="{MAIN}"><sheets/></workbook>"#);
    let mut parts = vec![
        ("[Content_Types].xml", types.as_slice()),
        ("_rels/.rels", rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
    ];
    parts.extend_from_slice(extra);
    zip_parts(&parts, CompressionMethod::Stored)
}

fn workbook_bytes(sheet: &str, extra: &[(&str, &[u8])], extra_relationships: &str) -> Vec<u8> {
    let types = br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#;
    let root_rels = format!(
        r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="root" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="sheet" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/>{extra_relationships}</Relationships>"#
    );
    let workbook = format!(
        r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Evidence" sheetId="1" r:id="sheet"/></sheets></workbook>"#
    );
    let mut parts = vec![
        ("[Content_Types].xml", types.as_slice()),
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
    ];
    parts.extend_from_slice(extra);
    zip_parts(&parts, CompressionMethod::Deflated)
}

fn worksheet(body: &str) -> String {
    format!(r#"<worksheet xmlns="{MAIN}">{body}</worksheet>"#)
}

fn with_content_type(bytes: Vec<u8>, part: &str, content_type: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut parts = Vec::<(String, Vec<u8>)>::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut body = Vec::new();
        entry.read_to_end(&mut body).unwrap();
        if name == "[Content_Types].xml" {
            let text = String::from_utf8(body).unwrap();
            body = text
                .replace(
                    "</Types>",
                    &format!(
                        r#"<Override PartName="/{part}" ContentType="{content_type}"/></Types>"#
                    ),
                )
                .into_bytes();
        }
        parts.push((name, body));
    }
    let borrowed = parts
        .iter()
        .map(|(name, body)| (name.as_str(), body.as_slice()))
        .collect::<Vec<_>>();
    zip_parts(&borrowed, CompressionMethod::Deflated)
}

#[test]
fn unqualified_attribute_lookup_rejects_foreign_namespace_spoofing() {
    let document = parse_xml(
        br#"<r xmlns:evil="urn:evil" evil:id="spoof" evil:r="A1"/>"#,
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(document.root.attr("id"), None);
    assert_eq!(document.root.attr("r"), None);
    assert_eq!(document.root.attr_ns("urn:evil", "id"), Some("spoof"));
}

#[test]
fn xml_names_and_namespace_declarations_are_well_formed() {
    for bytes in [
        b"<1root/>".as_slice(),
        b"<r 1attr='x'/>".as_slice(),
        b"<r xmlns:p='urn:test'><p:a:b/></r>".as_slice(),
        b"<r xmlns:xml='urn:wrong'/>".as_slice(),
        b"<r xmlns:xmlns='urn:wrong'/>".as_slice(),
        b"<r xmlns:p='http://www.w3.org/XML/1998/namespace'/>".as_slice(),
    ] {
        assert!(
            parse_xml(bytes, &Limits::default()).is_err(),
            "accepted malformed XML: {}",
            String::from_utf8_lossy(bytes)
        );
    }
    assert!(parse_xml("<한글 xmlns='urn:okay'/>".as_bytes(), &Limits::default()).is_ok());
}

#[test]
fn namespace_escapes_resolve_before_duplicate_expanded_attribute_checks() {
    let xml = br#"<r xmlns:a="urn:a&amp;b" a:id="evidence"/>"#;
    let document = parse_xml(xml, &Limits::default()).unwrap();
    assert_eq!(document.root.attr_ns("urn:a&b", "id"), Some("evidence"));
    assert!(
        parse_xml(
            br#"<r xmlns:a="urn:a&amp;b" xmlns:b="urn:a&#38;b" a:id="first" b:id="second"/>"#,
            &Limits::default()
        )
        .is_err()
    );
    assert!(
        parse_xml(
            br#"<r xmlns="http://www.w3.org/XML/1998/namespac&#101;"/>"#,
            &Limits::default()
        )
        .is_err()
    );
}

#[test]
fn xml_declarations_and_text_reject_malformed_grammar() {
    for bytes in [
        b"<?xml ?><r/>".as_slice(),
        b"<?xml version='9.9'?><r/>".as_slice(),
        b"<!--before--><?xml version='1.0'?><r/>".as_slice(),
        b"<r a='a<b'/>".as_slice(),
        b"<r>]]></r>".as_slice(),
    ] {
        assert!(
            parse_xml(bytes, &Limits::default()).is_err(),
            "accepted malformed XML: {}",
            String::from_utf8_lossy(bytes)
        );
    }
}

#[test]
fn xml_budgets_cover_nodes_depth_and_decoded_entities() {
    let limits = Limits {
        max_xml_nodes: 3,
        ..Limits::default()
    };
    assert!(parse_xml(b"<r><a/><b/><c/></r>", &limits).is_err());
    let limits = Limits {
        max_xml_depth: 2,
        ..Limits::default()
    };
    assert!(parse_xml(b"<r><a><b/></a></r>", &limits).is_err());
    let limits = Limits {
        max_string_bytes: 3,
        ..Limits::default()
    };
    assert!(parse_xml(b"<r>&#65;&#66;&#67;&#68;</r>", &limits).is_err());
    let limits = Limits {
        max_xml_retained_bytes: 1,
        ..Limits::default()
    };
    assert!(parse_xml(b"<r/>", &limits).is_err());
    assert!(
        parse_xml(
            b"<!DOCTYPE r [<!ENTITY attack 'payload'>]><r>&attack;</r>",
            &Limits::default()
        )
        .is_err()
    );
}

#[test]
fn alternate_content_selects_one_record_at_each_style_position() {
    let xml = br#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:hc="urn:hancom" xmlns:s="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs><xf numFmtId="0"/><mc:AlternateContent><mc:Choice Requires="hc"><xf numFmtId="99"/></mc:Choice><mc:Fallback><xf numFmtId="14"/></mc:Fallback></mc:AlternateContent><mc:AlternateContent><mc:Choice Requires="s"><xf numFmtId="165"/></mc:Choice><mc:Fallback><xf numFmtId="166"/></mc:Fallback></mc:AlternateContent></cellXfs></styleSheet>"#;
    let document = parse_xml(xml, &Limits::default()).unwrap();
    let formats = document.root.child("cellXfs").unwrap();
    let ids = formats
        .children
        .iter()
        .map(|node| node.attr("numFmtId"))
        .collect::<Vec<_>>();
    assert_eq!(ids, [Some("0"), Some("14"), Some("165")]);
    assert_eq!(document.alternate_choices, 1);
    assert_eq!(document.alternate_fallbacks, 1);
}

#[test]
fn optional_unsupported_alternate_content_does_not_discard_standard_workbook_values() {
    let xml = br#"<r xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:extra="urn:unknown"><v>before</v><mc:AlternateContent><mc:Choice Requires="extra"><extra:feature/></mc:Choice></mc:AlternateContent><v>after</v></r>"#;
    let document = parse_xml(xml, &Limits::default()).unwrap();
    let values = document
        .root
        .children
        .iter()
        .map(|node| node.text.as_str())
        .collect::<Vec<_>>();
    assert_eq!(values, ["before", "after"]);
    assert!(document.namespace_uris.contains("urn:unknown"));
    let sheet = format!(
        r#"<worksheet xmlns="{MAIN}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:extra="urn:unknown"><sheetData><row r="1"><c r="A1"><v>42</v></c></row></sheetData><mc:AlternateContent><mc:Choice Requires="extra"><extra:feature/></mc:Choice></mc:AlternateContent></worksheet>"#
    );
    let workbook = extract_bytes(workbook_bytes(&sheet, &[], ""), &Limits::default()).unwrap();
    assert_eq!(
        workbook.sheets[0].cells[0].stored.value,
        Some(CellValue::Number(42.0))
    );
    assert!(
        workbook
            .coverage
            .iter()
            .any(|entry| entry.feature == "extensions"
                && entry.status == CoverageStatus::PresentButUnsupported)
    );
}

#[test]
fn relationship_resolution_is_canonical_and_rejects_root_escape() {
    assert_eq!(
        resolve_relationship_target("xl/worksheets/sheet1.xml", "../styles.xml").unwrap(),
        "xl/styles.xml"
    );
    assert_eq!(
        resolve_relationship_target("xl/workbook.xml", "/xl/./styles.xml").unwrap(),
        "xl/styles.xml"
    );
    assert_eq!(
        resolve_relationship_target("xl/workbook.xml", "foo%20bar.xml").unwrap(),
        "xl/foo bar.xml"
    );
    for target in [
        "../../outside.xml",
        "%2E%2E/%2e%2e/outside.xml",
        "https://example.invalid/a",
        "//example.invalid/a",
        "a%2fb",
        "a%5cb",
        "a%252fb",
        "a%00b",
        "a\\b",
        "a//b",
        "a?query",
    ] {
        assert!(
            resolve_relationship_target("xl/workbook.xml", target).is_err(),
            "accepted unsafe target {target}"
        );
    }
}

#[test]
fn package_rejects_case_aliases_unsafe_paths_and_corrupt_crc() {
    for name in [
        "XL/WORKBOOK.XML",
        "../escape",
        "/absolute",
        "xl/../escape",
        "xl//empty",
        "xl\\..\\escape",
        "xl\\workbook.xml",
        "C:drive",
    ] {
        assert!(
            Package::from_bytes(package_bytes(&[(name, b"payload")]), &Limits::default()).is_err(),
            "accepted {name}"
        );
    }
    let package = Package::from_bytes(
        package_bytes(&[("xl\\backslash", b"payload")]),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(package.read_part("xl/backslash").unwrap(), b"payload");
    assert!(package.compatibility_warnings().iter().any(|warning| {
        warning.code == "zip_backslash_separator" && warning.part.as_deref() == Some("xl/backslash")
    }));
    let mut bytes = package_bytes(&[("marker", b"UNIQUE_UNCOMPRESSED_DATA")]);
    let position = bytes
        .windows(b"UNIQUE_UNCOMPRESSED_DATA".len())
        .position(|window| window == b"UNIQUE_UNCOMPRESSED_DATA")
        .unwrap();
    bytes[position] ^= 1;
    assert!(Package::from_bytes(bytes, &Limits::default()).is_err());
}

#[test]
fn zip_limits_reject_entries_and_actual_expansion() {
    let bytes = package_bytes(&[("payload", &[b'z'; 8192])]);
    for limits in [
        Limits {
            max_input_bytes: 1,
            ..Limits::default()
        },
        Limits {
            max_zip_entries: 2,
            ..Limits::default()
        },
        Limits {
            max_expanded_bytes: 1024,
            ..Limits::default()
        },
        Limits {
            max_part_bytes: 1024,
            ..Limits::default()
        },
    ] {
        assert!(Package::from_bytes(bytes.clone(), &limits).is_err());
    }
    let mut lied = bytes;
    let central = lied
        .windows(4)
        .rposition(|window| window == b"PK\x01\x02")
        .unwrap();
    lied[central + 24..central + 28].copy_from_slice(&1u32.to_le_bytes());
    assert!(
        Package::from_bytes(
            lied,
            &Limits {
                max_part_bytes: 1024,
                ..Limits::default()
            }
        )
        .is_err()
    );
}

#[test]
fn package_checks_local_and_central_member_name_consistency() {
    let mut bytes = package_bytes(&[("marker", b"payload")]);
    let position = bytes
        .windows(4)
        .rposition(|window| window == b"PK\x03\x04")
        .unwrap();
    let name_len =
        u16::from_le_bytes(bytes[position + 26..position + 28].try_into().unwrap()) as usize;
    assert_eq!(&bytes[position + 30..position + 30 + name_len], b"marker");
    bytes[position + 30..position + 30 + name_len].copy_from_slice(b"hidden");
    assert!(
        Package::from_bytes(bytes, &Limits::default()).is_err(),
        "accepted different local and central names"
    );
}

#[test]
fn caches_blanks_empty_strings_and_shared_formula_indices_remain_distinct() {
    let bytes = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/synthetic/cell-semantics.cell"
    ))
    .unwrap();
    let workbook = extract_bytes(bytes.clone(), &Limits::default()).unwrap();
    let sheet = &workbook.sheets[0];
    let get = |address: &str| sheet.cell(address.parse().unwrap()).unwrap();
    assert!(sheet.cell("A1".parse().unwrap()).is_none());
    assert_eq!(get("A2").stored.value, Some(CellValue::Blank));
    assert_eq!(get("A2").stored.raw_value, RawValue::Missing);
    assert_eq!(
        get("A3").stored.value,
        Some(CellValue::String(String::new()))
    );
    assert_eq!(get("A3").stored.raw_value, RawValue::Missing);
    assert_eq!(get("A3").stored.source_text.as_deref(), Some(""));
    assert_eq!(get("A4").stored.value, Some(CellValue::Number(0.0)));
    let missing = &get("B1").formula.as_ref().unwrap().cache;
    assert_eq!(missing.raw, RawValue::Missing);
    assert_eq!(missing.value, None);
    assert_eq!(missing.freshness, CacheFreshness::Unknown);
    let empty_string = &get("B2").formula.as_ref().unwrap().cache;
    assert_eq!(empty_string.raw, RawValue::Empty);
    assert_eq!(empty_string.value, Some(CellValue::String(String::new())));
    let empty_number = &get("B8").formula.as_ref().unwrap().cache;
    assert_eq!(empty_number.raw, RawValue::Empty);
    assert_eq!(empty_number.value, None);
    assert_eq!(
        get("B3").formula.as_ref().unwrap().cache.value,
        Some(CellValue::Number(0.0))
    );
    let follower = get("C2").formula.as_ref().unwrap();
    assert_eq!(follower.kind, FormulaKind::Shared);
    assert_eq!(follower.shared_index, Some(0));
    assert!(follower.text.is_empty());
    assert_eq!(follower.derived_expression_text(), Some("A5+1"));
    assert_eq!(get("C3").formula.as_ref().unwrap().shared_index, None);
    let repeated = extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(workbook, repeated);
}

#[test]
fn sparse_distant_cells_and_bad_dimensions_never_create_dense_or_merged_values() {
    let sheet = worksheet(
        r#"<dimension ref="BAD_DIMENSION"/><sheetData><row r="1"><c r="A1"><v>42</v></c></row><row r="1048576"><c r="XFD1048576"><v>1</v></c></row></sheetData><mergeCells count="1"><mergeCell ref="A1:D1"/></mergeCells>"#,
    );
    let workbook = extract_bytes(workbook_bytes(&sheet, &[], ""), &Limits::default()).unwrap();
    let sheet = &workbook.sheets[0];
    assert_eq!(sheet.cells.len(), 2);
    assert_eq!(sheet.observed_bounds.unwrap().to_string(), "A1:XFD1048576");
    assert_eq!(sheet.declared_bounds, None);
    assert_eq!(sheet.declared_bounds_raw.as_deref(), Some("BAD_DIMENSION"));
    assert!(sheet.cell("B1".parse().unwrap()).is_none());
    assert_eq!(sheet.merges[0].anchor.to_string(), "A1");
}

#[test]
fn implicit_style_zero_uses_effective_mc_record_without_inventing_s_attribute() {
    let sheet = worksheet(
        r#"<sheetData><row r="1"><c r="A1"><v>61</v></c><c r="B1" s="1"><v>12</v></c></row></sheetData>"#,
    );
    let styles = format!(
        r#"<styleSheet xmlns="{MAIN}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:hc="urn:hancom"><cellXfs><mc:AlternateContent><mc:Choice Requires="hc"><xf numFmtId="99"/></mc:Choice><mc:Fallback><xf numFmtId="14"/></mc:Fallback></mc:AlternateContent><xf numFmtId="0"/></cellXfs></styleSheet>"#
    );
    let rel = format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="styles.xml"/>"#);
    let workbook = extract_bytes(
        workbook_bytes(&sheet, &[("xl/styles.xml", styles.as_bytes())], &rel),
        &Limits::default(),
    )
    .unwrap();
    let style = workbook.sheets[0]
        .cell("A1".parse().unwrap())
        .unwrap()
        .style
        .as_ref()
        .unwrap();
    assert_eq!(style.style_index, None);
    assert_eq!(style.number_format_id, Some(14));
    assert_eq!(workbook.styles.cell_formats.len(), 2);
}

#[test]
fn padded_styles_preserve_raw_alternatives_and_qualified_attributes() {
    let part = "xl/saved-styles.xml";
    let styles = format!(
        r#"<styleSheet xmlns="{MAIN}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:v="urn:outer"><cellXfs><mc:AlternateContent xmlns:v="urn:inner"><mc:Choice Requires="v"><xf numFmtId="99"/><v:saved>_x0041_</v:saved></mc:Choice><mc:Fallback><xf numFmtId="14"/></mc:Fallback></mc:AlternateContent><xf numFmtId="0" v:saved="v:Style"/></cellXfs></styleSheet>"#
    );
    let rel =
        format!(r#"<Relationship Id="styles" Type="{REL}/styles" Target="saved-styles.xml"/>"#);
    let sheet = worksheet("<sheetData/>");
    let extract = |xml: &str| {
        extract_bytes(
            workbook_bytes(&sheet, &[(part, xml.as_bytes())], &rel),
            &Limits::default(),
        )
        .unwrap()
    };
    let ordinary = extract(&styles);
    let padded = extract(&format!("{styles:4096}"));
    assert_eq!(padded.styles, ordinary.styles);
    assert_eq!(padded.coverage, ordinary.coverage);
    assert_eq!(padded.extension_content, ordinary.extension_content);
    assert_eq!(padded.styles.cell_formats[0].number_format_id, Some(14));
    let records: Vec<_> = padded
        .extension_content
        .iter()
        .filter(|record| record.source_part == part)
        .collect();
    assert_eq!(records.len(), 2);
    let alternatives = records[0];
    assert_eq!(alternatives.source_element_index, 3);
    assert_eq!(alternatives.namespace_bindings["v"], "urn:inner");
    assert_eq!(
        alternatives
            .ancestors
            .iter()
            .map(|name| name.local_name.as_str())
            .collect::<Vec<_>>(),
        ["styleSheet", "cellXfs"]
    );
    assert_eq!(
        alternatives.element.children[0].children[1].text_segments[0].text,
        "_x0041_"
    );
    let attributes = records[1];
    assert_eq!(attributes.source_element_index, 9);
    assert_eq!(attributes.namespace_bindings["v"], "urn:outer");
    assert_eq!(attributes.element.attributes[0].value, "v:Style");
}

#[test]
fn repeated_shared_strings_are_counted_in_the_decoded_model_budget() {
    let sheet = worksheet(
        r#"<sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>0</v></c><c r="C1" t="s"><v>0</v></c></row></sheetData>"#,
    );
    let strings = format!(
        r#"<sst xmlns="{MAIN}"><si><t>{}</t></si></sst>"#,
        "z".repeat(512)
    );
    let rel = format!(
        r#"<Relationship Id="sst" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/>"#
    );
    let bytes = workbook_bytes(
        &sheet,
        &[("xl/sharedStrings.xml", strings.as_bytes())],
        &rel,
    );
    let decoded_limit = Limits {
        max_decoded_text_bytes: 2000,
        ..Limits::default()
    };
    let single_sheet =
        worksheet(r#"<sheetData><row r="1"><c r="A1" t="s"><v>0</v></c></row></sheetData>"#);
    let single_bytes = workbook_bytes(
        &single_sheet,
        &[("xl/sharedStrings.xml", strings.as_bytes())],
        &rel,
    );
    assert!(
        extract_bytes(single_bytes, &decoded_limit).is_ok(),
        "one reference should fit this decoded text budget"
    );
    assert!(
        matches!(extract_bytes(bytes.clone(), &decoded_limit), Err(PackageError::Limit(error)) if error.resource == "decoded model text bytes")
    );
    assert!(matches!(
        extract_bytes(
            bytes.clone(),
            &Limits {
                max_shared_string_bytes: 500,
                ..Limits::default()
            }
        ),
        Err(PackageError::Limit(_))
    ));
    assert!(matches!(
        extract_bytes(
            bytes,
            &Limits {
                max_cells: 2,
                ..Limits::default()
            }
        ),
        Err(PackageError::Limit(_))
    ));
}

#[test]
fn foreign_relationship_types_do_not_select_a_standard_styles_part() {
    let sheet = worksheet(r#"<sheetData><row r="1"><c r="A1"><v>61</v></c></row></sheetData>"#);
    let rel = r#"<Relationship Id="pretend" Type="urn:evil/styles" Target="poison.xml"/>"#;
    let workbook = extract_bytes(
        workbook_bytes(&sheet, &[("xl/poison.xml", b"<poison/>")], rel),
        &Limits::default(),
    )
    .unwrap();
    assert!(workbook.styles.cell_formats.is_empty());
    assert!(
        workbook
            .coverage
            .iter()
            .any(|entry| entry.feature == "unrecognized_parts"
                && entry.status == CoverageStatus::PresentButUnsupported)
    );
}

#[test]
fn foreign_spreadsheet_markup_is_ignored_for_values_but_reported_as_extension_presence() {
    let sheet = format!(
        r#"<worksheet xmlns="{MAIN}" xmlns:vendor="urn:vendor"><sheetData><row r="1"><c r="A1" vendor:t="str"><v>42</v></c><vendor:c r="B1"><vendor:v>invented</vendor:v></vendor:c></row></sheetData><vendor:custom>unsupported</vendor:custom></worksheet>"#
    );
    let workbook = extract_bytes(workbook_bytes(&sheet, &[], ""), &Limits::default()).unwrap();
    assert_eq!(workbook.sheets[0].cells.len(), 1);
    assert_eq!(
        workbook.sheets[0].cells[0].stored.value,
        Some(CellValue::Number(42.0))
    );
    assert!(
        workbook
            .coverage
            .iter()
            .any(|entry| entry.feature == "extensions"
                && entry.status == CoverageStatus::PresentButUnsupported)
    );
}

#[test]
fn invalid_inline_formula_cannot_gain_a_cache_when_scalar_value_is_absent() {
    let sheet = worksheet(
        r#"<sheetData><row r="1"><c r="A1" t="inlineStr"><f>"x"</f><is><t>x</t></is></c></row></sheetData>"#,
    );
    match extract_bytes(workbook_bytes(&sheet, &[], ""), &Limits::default()) {
        Err(_) => (),
        Ok(workbook) => {
            let cache = &workbook.sheets[0].cells[0].formula.as_ref().unwrap().cache;
            assert_eq!(cache.raw, RawValue::Missing);
            assert_eq!(cache.value, None);
        }
    }
}

#[test]
fn malformed_nested_scalar_content_is_rejected_without_empty_values_or_formulas() {
    for cell in [
        r#"<c r="A1" t="inlineStr"><is><t><b>secret</b></t></is></c>"#,
        r#"<c r="A1" t="inlineStr"><is>secret</is></c>"#,
        r#"<c r="A1"><v><t>7</t></v></c>"#,
        r#"<c r="A1"><f><t>1+1</t></f><v>2</v></c>"#,
    ] {
        let sheet = worksheet(&format!("<sheetData><row r=\"1\">{cell}</row></sheetData>"));
        assert!(
            extract_bytes(workbook_bytes(&sheet, &[], ""), &Limits::default()).is_err(),
            "accepted malformed scalar: {cell}"
        );
    }
}

#[test]
fn content_type_inventory_finds_renamed_macro_and_unlinked_comments() {
    let sheet = worksheet(r#"<sheetData><row r="1"><c r="A1"><v>42</v></c></row></sheetData>"#);
    let comments = format!(
        r#"<comments xmlns="{MAIN}"><authors><author>Writer</author></authors><commentList><comment ref="A1" authorId="0"><text><t>Unlinked</t></text></comment></commentList></comments>"#
    );
    let bytes = workbook_bytes(
        &sheet,
        &[
            ("xl/payload.bin", b"inert marker"),
            ("xl/notes.xml", comments.as_bytes()),
        ],
        "",
    );
    let bytes = with_content_type(
        bytes,
        "xl/payload.bin",
        "application/vnd.ms-office.vbaProject",
    );
    let bytes = with_content_type(
        bytes,
        "xl/notes.xml",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml",
    );
    let workbook = extract_bytes(bytes, &Limits::default()).unwrap();
    for (feature, part) in [("macros", "xl/payload.bin"), ("comments", "xl/notes.xml")] {
        assert!(
            workbook
                .coverage
                .iter()
                .any(|entry| entry.feature == feature
                    && entry.status == CoverageStatus::PresentButUnsupported
                    && entry.parts.iter().any(|item| item == part)),
            "missing {feature} inventory for {part}"
        );
    }
    assert!(workbook.sheets[0].cells[0].comments.is_empty());
}

#[test]
fn hancell_singleton_comment_ranges_attach_to_one_original_coordinate() {
    let sheet = worksheet(r#"<sheetData><row r="1"><c r="A1"><v>42</v></c></row></sheetData>"#);
    let comments = format!(
        r#"<comments xmlns="{MAIN}"><authors><author>Writer</author></authors><commentList><comment ref="A1:A1" authorId="0"><text><t>Comment</t></text></comment></commentList></comments>"#
    );
    let mut bytes = workbook_bytes(&sheet, &[("xl/comments.xml", comments.as_bytes())], "");
    let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
    let mut parts = Vec::<(String, Vec<u8>)>::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut body = Vec::new();
        entry.read_to_end(&mut body).unwrap();
        parts.push((name, body));
    }
    let rels = format!(
        r#"<Relationships xmlns="{PKG_REL}"><Relationship Id="comment" Type="{REL}/comments" Target="../comments.xml"/></Relationships>"#
    );
    parts.push((
        "xl/worksheets/_rels/sheet1.xml.rels".into(),
        rels.into_bytes(),
    ));
    let borrowed = parts
        .iter()
        .map(|(name, body)| (name.as_str(), body.as_slice()))
        .collect::<Vec<_>>();
    bytes = zip_parts(&borrowed, CompressionMethod::Deflated);
    let workbook = extract_bytes(bytes, &Limits::default()).unwrap();
    let cell = workbook.sheets[0].cell("A1".parse().unwrap()).unwrap();
    assert_eq!(cell.comments.len(), 1);
    assert_eq!(cell.comments[0].text, "Comment");
    assert_eq!(workbook.sheets[0].cells.len(), 1);
}

#[test]
#[ignore = "requires local genuine HanCell corpus; original files are not cleared for distribution"]
fn genuine_hancell_witnesses_match_independently_checked_package_xml() {
    let directory = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/corpus/files"
    ));
    let load = |hash: &str| {
        let path = directory.join(format!("{hash}.cell"));
        let bytes =
            std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        extract_bytes(bytes, &Limits::default()).unwrap_or_else(|error| panic!("{hash}: {error}"))
    };
    let dates = load("01f95dd4c12bd0eb8c892b99b84178661cf8c561ff827014c5ad3038896fb7ac");
    let date_cell = dates.sheets[0].cell("E5".parse().unwrap()).unwrap();
    assert_eq!(date_cell.style.as_ref().unwrap().style_index, Some(8));
    assert_eq!(date_cell.style.as_ref().unwrap().number_format_id, Some(14));
    let vp = load("d1f772447c259665bbc45f8ed0ee1e82f0e60de7661deeaed7ab8a16fa73e34d");
    assert_eq!(vp.sheets.len(), 5);
    assert!(
        vp.coverage.iter().any(|entry| entry.feature == "macros"
            && entry.status == CoverageStatus::PresentButUnsupported)
    );
    let shared = load("14e61d5db091195d7c17ec94db0f4bd8347014461d33842a2d72ff69480f3d74");
    let anchor = shared.sheets[4]
        .cell("AA2".parse().unwrap())
        .unwrap()
        .formula
        .as_ref()
        .unwrap();
    assert_eq!(anchor.kind, FormulaKind::Shared);
    assert_eq!(anchor.reference.as_deref(), Some("AA2:AB3"));
    assert_eq!(anchor.shared_index, Some(0));
    let follower = shared.sheets[4]
        .cell("AB2".parse().unwrap())
        .unwrap()
        .formula
        .as_ref()
        .unwrap();
    assert_eq!(follower.shared_index, Some(0));
    assert!(follower.text.is_empty());
    let empty = &shared.sheets[0]
        .cell("B10".parse().unwrap())
        .unwrap()
        .formula
        .as_ref()
        .unwrap()
        .cache;
    assert_eq!(empty.raw, RawValue::Empty);
    assert_eq!(empty.value, Some(CellValue::String(String::new())));
    assert_eq!(empty.freshness, CacheFreshness::Unknown);
    let array = load("3e91685e427633ff51ba369722031a38ec27a9306153e9cad080a3cbf746ea84");
    let formula = array.sheets[2]
        .cell("F2".parse().unwrap())
        .unwrap()
        .formula
        .as_ref()
        .unwrap();
    assert_eq!(formula.kind, FormulaKind::Array);
    assert_eq!(formula.reference.as_deref(), Some("F2:F2"));
    let sadari = load("983cd9b1479bbf31577a3ef1132657a63c129b8441662b9cb5d96c26b86d102c");
    assert!(!sadari.sheets.is_empty());
    let picker = load("542caa9a46b94a34f78f9cbf2522b43dfa12dc0e1b9a25188af5f39eadd27da0");
    assert_eq!(
        picker
            .sheets
            .iter()
            .flat_map(|sheet| &sheet.cells)
            .filter(|cell| cell.formula.is_some())
            .count(),
        3
    );
    let olympic = load("cdc9f478dcf4876f29a02db6d800c97718ad3f7fc5e4c3cdb38a820287265a56");
    let formula = olympic.sheets[0]
        .cell("T16".parse().unwrap())
        .unwrap()
        .formula
        .as_ref()
        .unwrap();
    assert_eq!(formula.text, "S16/SUM($S$16:$S$30)");
    assert_eq!(
        formula.cache.value,
        Some(CellValue::Error("#DIV/0!".into()))
    );
    assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
}

#[test]
#[ignore = "requires local genuine corpus and extracts the 2,121,306-record workbook"]
fn largest_genuine_workbook_obeys_default_limits_with_streamed_rows() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../data/corpus/files/8ced3ab77562cb1c41ef6e0f0186fb81067536ded7ab9b83d07c4633e50519a4.cell"
    );
    let bytes = std::fs::read(path).unwrap();
    let started = std::time::Instant::now();
    match extract_bytes(bytes, &Limits::default()) {
        Ok(workbook) => {
            assert_eq!(
                workbook
                    .sheets
                    .iter()
                    .map(|sheet| sheet.cells.len())
                    .sum::<usize>(),
                2_121_306
            );
            eprintln!(
                "Largest genuine workbook: {} sheets, 2121306 records, {} ms",
                workbook.sheets.len(),
                started.elapsed().as_millis()
            );
        }
        Err(PackageError::Limit(error)) | Err(PackageError::Xml(XmlError::Limit(error))) => {
            assert_eq!(error.resource, "processing milliseconds");
            assert!(error.actual > error.limit);
            eprintln!(
                "Largest genuine workbook: explicit processing budget failure after {} ms: {error}",
                started.elapsed().as_millis()
            );
        }
        Err(error) => panic!("unexpected largest-workbook failure: {error}"),
    }
    assert!(
        started.elapsed().as_millis() <= Limits::default().max_processing_millis as u128 + 1000
    );
}
