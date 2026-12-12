use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};
use untack_core::{
    content::extract_saved_values_bytes,
    extract::extract_bytes,
    limits::Limits,
    model::CellValue,
    package::{Package, PackageError, PackageFormat},
};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn parts() -> Vec<(String, Vec<u8>)> {
    [
        ("[Content_Types].xml", r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#.to_owned()),
        ("_rels/.rels", format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="root" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#)),
        ("xl/workbook.xml", format!(r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets><sheet name="Evidence" sheetId="1" r:id="sheet"/></sheets></workbook>"#)),
        ("xl/_rels/workbook.xml.rels", format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="sheet" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#)),
        ("xl/worksheets/sheet1.xml", format!(r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>unchanged evidence</t></is></c><c r="B1"><v>42</v></c></row></sheetData></worksheet>"#)),
    ].into_iter().map(|(name, data)| (name.into(), data.into_bytes())).collect()
}

fn zip_parts(parts: &[(String, Vec<u8>)], method: CompressionMethod) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        writer
            .start_file(
                name,
                SimpleFileOptions::default().compression_method(method),
            )
            .unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn put16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn central_records(bytes: &[u8]) -> Vec<usize> {
    let end = bytes.len() - 22;
    assert_eq!(&bytes[end..end + 4], b"PK\x05\x06");
    let mut cursor = u32_at(bytes, end + 16) as usize;
    let mut records = Vec::new();
    for _ in 0..u16_at(bytes, end + 10) {
        assert_eq!(&bytes[cursor..cursor + 4], b"PK\x01\x02");
        records.push(cursor);
        cursor += 46
            + u16_at(bytes, cursor + 28) as usize
            + u16_at(bytes, cursor + 30) as usize
            + u16_at(bytes, cursor + 32) as usize;
    }
    records
}

fn local_record(bytes: &[u8], central: usize) -> usize {
    u32_at(bytes, central + 42) as usize
}

fn data_start(bytes: &[u8], local: usize) -> usize {
    local + 30 + u16_at(bytes, local + 26) as usize + u16_at(bytes, local + 28) as usize
}

fn assert_malformed(bytes: Vec<u8>, reason: &str) {
    let error = Package::from_bytes(bytes, &Limits::default()).unwrap_err();
    assert!(
        matches!(error, PackageError::MalformedPackage(_)),
        "{reason}: {error}"
    );
}

#[test]
fn spreadsheet_shape_recovers_missing_package_metadata() {
    for omitted in [
        &["[Content_Types].xml"][..],
        &["_rels/.rels"][..],
        &["[Content_Types].xml", "_rels/.rels"][..],
    ] {
        let mut entries = parts();
        entries.retain(|(name, _)| !omitted.contains(&name.as_str()));
        let bytes = zip_parts(&entries, CompressionMethod::Deflated);
        let hash = hex::encode(Sha256::digest(&bytes));
        let limits = Limits::default();
        let package = Package::from_bytes(bytes.clone(), &limits).unwrap();
        assert_eq!(package.sha256(), hash);
        assert_eq!(package.workbook_part(), "xl/workbook.xml");
        let warnings = package.compatibility_warnings();
        assert_eq!(warnings.len(), omitted.len());
        for part in omitted {
            assert!(
                warnings
                    .iter()
                    .any(|warning| warning.part.as_deref() == Some(part))
            );
            assert!(!package.contains(part));
        }
        let book = extract_saved_values_bytes(bytes, &limits).unwrap();
        assert_eq!(
            book.workbook().sheets[0].cells[1].stored.value,
            Some(CellValue::Number(42.0))
        );
    }
}

#[test]
fn a_generic_manifest_can_identify_one_unlinked_canonical_sheet() {
    let mut entries = parts();
    entries
        .retain(|(name, _)| !matches!(name.as_str(), "_rels/.rels" | "xl/_rels/workbook.xml.rels"));
    let (_, types) = entries
        .iter_mut()
        .find(|(name, _)| name == "[Content_Types].xml")
        .unwrap();
    *types = br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/></Types>"#.to_vec();
    let (_, workbook) = entries
        .iter_mut()
        .find(|(name, _)| name == "xl/workbook.xml")
        .unwrap();
    *workbook = format!(r#"<workbook xmlns="{MAIN}"><sheets><sheet name="Evidence" sheetId="1"/></sheets></workbook>"#).into_bytes();
    let limits = Limits::default();
    let book = extract_bytes(zip_parts(&entries, CompressionMethod::Stored), &limits).unwrap();
    let sheet = &book.sheets[0];
    assert!(sheet.relationship_id.is_none());
    assert_eq!(sheet.cells[1].stored.value, Some(CellValue::Number(42.0)));
    assert!(
        book.diagnostics
            .iter()
            .any(|warning| warning.code == "generic_workbook_content_type")
    );

    let (_, workbook) = entries
        .iter_mut()
        .find(|(name, _)| name == "xl/workbook.xml")
        .unwrap();
    *workbook = format!(r#"<workbook xmlns="{MAIN}"><sheets><sheet name="Evidence" sheetId="1"/><sheet name="Other" sheetId="2"/></sheets></workbook>"#).into_bytes();
    assert!(matches!(
        Package::from_bytes(zip_parts(&entries, CompressionMethod::Stored), &limits),
        Err(PackageError::UnsupportedFormat {
            format: PackageFormat::ZipWithoutWorkbook,
            ..
        })
    ));
}

#[test]
fn missing_workbook_relationships_allow_only_canonical_sheet_ids() {
    let mut entries = parts();
    entries.retain(|(name, _)| name != "xl/_rels/workbook.xml.rels");
    let limits = Limits::default();
    let book = extract_bytes(zip_parts(&entries, CompressionMethod::Stored), &limits).unwrap();
    assert_eq!(book.sheets[0].part, "xl/worksheets/sheet1.xml");
    assert_eq!(book.sheets[0].relationship_id.as_deref(), Some("sheet"));
    assert!(
        book.diagnostics
            .iter()
            .any(|warning| warning.code == "implicit_worksheet_part")
    );

    let (_, worksheet) = entries
        .iter_mut()
        .find(|(part, _)| part == "xl/worksheets/sheet1.xml")
        .unwrap();
    *worksheet = format!(r#"<chartsheet xmlns="{MAIN}"/>"#).into_bytes();
    let error = extract_bytes(zip_parts(&entries, CompressionMethod::Stored), &limits).unwrap_err();
    assert!(
        error.to_string().contains("invalid worksheet root"),
        "{error}"
    );

    let (name, _) = entries
        .iter_mut()
        .find(|(part, _)| part == "xl/worksheets/sheet1.xml")
        .unwrap();
    *name = "xl/worksheets/sheet2.xml".into();
    let error = extract_bytes(zip_parts(&entries, CompressionMethod::Stored), &limits).unwrap_err();
    assert!(
        error.to_string().contains("missing relationship"),
        "{error}"
    );
}

#[test]
fn recovery_never_uses_one_implicit_sheet_for_duplicate_source_ids() {
    use untack_core::spreadsheet::{OpenOptions, Selection, extract_bytes_with_options};

    let mut entries = parts();
    entries.retain(|(path, _)| path != "xl/_rels/workbook.xml.rels");
    let workbook = entries
        .iter_mut()
        .find(|(path, _)| path == "xl/workbook.xml")
        .unwrap();
    workbook.1 = format!(
        r#"<workbook xmlns="{MAIN}" xmlns:r="{REL}"><sheets>
          <sheet name="First" sheetId="1" r:id="first"/>
          <sheet name="Second" sheetId="1" r:id="second"/>
        </sheets></workbook>"#,
    )
    .into_bytes();
    entries.push((
        "xl/worksheets/sheet2.xml".into(),
        format!(
            r#"<worksheet xmlns="{MAIN}"><sheetData><row r="1"><c r="A1"><v>84</v></c></row></sheetData></worksheet>"#,
        ).into_bytes(),
    ));
    let limits = Limits::default();
    let snapshot = extract_bytes_with_options(
        zip_parts(&entries, CompressionMethod::Stored),
        &limits,
        OpenOptions {
            recover_sheets: true,
            sheet_indices: Some(vec![1]),
            ..OpenOptions::default()
        },
    )
    .unwrap();
    let view: serde_json::Value = serde_json::from_slice(
        &snapshot
            .bounded_json(Selection::default(), &limits)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(view["sheets"][1]["name"], "Second");
    assert_eq!(view["sheets"][1]["cells"], serde_json::json!([]));
    assert_eq!(
        view["sheets"][1]["diagnostics"][0]["code"],
        "missing_worksheet_binding"
    );
}

#[test]
fn incomplete_packages_keep_xml_relationship_and_format_validation() {
    let mut entries = parts();
    entries.retain(|(name, _)| !matches!(name.as_str(), "[Content_Types].xml" | "_rels/.rels"));
    let limits = Limits::default();
    let mut foreign = entries.clone();
    let (_, workbook) = foreign
        .iter_mut()
        .find(|(name, _)| name == "xl/workbook.xml")
        .unwrap();
    *workbook = String::from_utf8_lossy(workbook)
        .replace(MAIN, "urn:lookalike")
        .into_bytes();
    assert!(matches!(
        Package::from_bytes(zip_parts(&foreign, CompressionMethod::Stored), &limits),
        Err(PackageError::UnsupportedFormat {
            format: PackageFormat::ZipWithoutWorkbook,
            ..
        })
    ));

    let mut wrong_id = entries.clone();
    let (_, rels) = wrong_id
        .iter_mut()
        .find(|(name, _)| name == "xl/_rels/workbook.xml.rels")
        .unwrap();
    *rels = String::from_utf8_lossy(rels)
        .replace("Id=\"sheet\"", "Id=\"other\"")
        .into_bytes();
    assert!(matches!(
        Package::from_bytes(zip_parts(&wrong_id, CompressionMethod::Stored), &limits),
        Err(PackageError::UnsupportedFormat {
            format: PackageFormat::ZipWithoutWorkbook,
            ..
        })
    ));

    let (_, rels) = entries
        .iter_mut()
        .find(|(name, _)| name == "xl/_rels/workbook.xml.rels")
        .unwrap();
    *rels = String::from_utf8_lossy(rels)
        .replace("worksheets/sheet1.xml", "../../outside.xml")
        .into_bytes();
    assert_malformed(
        zip_parts(&entries, CompressionMethod::Stored),
        "relationship traversal without package metadata",
    );
}

#[test]
fn optional_recovery_reads_a_declared_unlinked_shared_string_part() {
    use untack_core::spreadsheet::{self, OpenOptions, Selection};

    let mut entries = parts();
    let (_, worksheet) = entries
        .iter_mut()
        .find(|(name, _)| name == "xl/worksheets/sheet1.xml")
        .unwrap();
    *worksheet = format!(
        r#"<x:worksheet xmlns:x="{MAIN}"><x:sheetData><x:row r="1"><x:c r="A1" t="s"><x:v>0</x:v></x:c></x:row></x:sheetData></x:worksheet>"#
    ).into_bytes();
    entries.push((
        "xl/sharedStrings.xml".into(),
        format!(r#"<x:sst xmlns:x="{MAIN}"><x:si><x:t>Shared evidence</x:t></x:si></x:sst>"#)
            .into_bytes(),
    ));
    let limits = Limits::default();
    let options = OpenOptions {
        recover_sheets: true,
        ..OpenOptions::default()
    };
    let untyped = zip_parts(&entries, CompressionMethod::Stored);
    assert!(spreadsheet::extract_bytes(untyped.clone(), &limits, false).is_err());
    let recovered =
        spreadsheet::extract_bytes_with_options(untyped, &limits, options.clone()).unwrap();
    for mode in [
        spreadsheet::ProjectionMode::All,
        spreadsheet::ProjectionMode::Cells,
    ] {
        let view = recovered
            .bounded_json(
                Selection {
                    sheet_index: Some(0),
                    mode,
                    ..Selection::default()
                },
                &limits,
            )
            .unwrap();
        let view: serde_json::Value = serde_json::from_slice(&view).unwrap();
        assert!(view["sheets"][0]["cells"][0][2].is_null());
        assert_eq!(view["sheets"][0]["cells"][0][3]["raw"], "0");
        if mode == spreadsheet::ProjectionMode::All {
            assert_eq!(
                view["sheets"][0]["diagnostics"][0]["code"],
                "unavailable_shared_string_value"
            );
        }
    }
    let (_, manifest) = entries
        .iter_mut()
        .find(|(name, _)| name == "[Content_Types].xml")
        .unwrap();
    *manifest = String::from_utf8_lossy(manifest).replace(
        "</Types>",
        r#"<Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/></Types>"#,
    ).into_bytes();
    let input = zip_parts(&entries, CompressionMethod::Stored);
    assert!(extract_bytes(input.clone(), &limits).is_err());
    assert!(extract_saved_values_bytes(input.clone(), &limits).is_err());
    let view = spreadsheet::extract_bytes_with_options(input, &limits, options)
        .unwrap()
        .bounded_json(Selection::default(), &limits)
        .unwrap();
    let view: serde_json::Value = serde_json::from_slice(&view).unwrap();
    assert_eq!(view["sheets"][0]["cells"][0][2], "Shared evidence");
    assert!(
        view["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic["code"] == "implicit_workbook_resource")
    );
}

#[test]
fn unlinked_canonical_workbook_parts_use_their_spreadsheet_contents() {
    let mut entries = parts();
    entries.retain(|(path, _)| !matches!(path.as_str(), "[Content_Types].xml" | "_rels/.rels"));
    let (_, worksheet) = entries
        .iter_mut()
        .find(|(name, _)| name == "xl/worksheets/sheet1.xml")
        .unwrap();
    *worksheet = format!(r#"<x:worksheet xmlns:x="{MAIN}"><x:mergeCells count="1"><x:mergeCell ref="A1:B1"/></x:mergeCells><x:sheetData><x:row><x:c t="s"><x:v>0</x:v></x:c><x:c s="1"><x:v>45306</x:v></x:c></x:row><x:row r="4"><x:c r="C4"><x:v>4</x:v></x:c><x:c t="inlineStr"><x:is><x:t><![CDATA[kept </row>]]></x:t></x:is></x:c></x:row><x:row><x:c><x:v>5</x:v></x:c></x:row></x:sheetData></x:worksheet>"#).into_bytes();
    entries.extend([
        ("xl/sharedStrings.xml".into(), format!(r#"<x:sst xmlns:x="{MAIN}"><x:si><x:r><x:t>漢字</x:t></x:r><x:rPh sb="0" eb="2"><x:t>かんじ</x:t></x:rPh></x:si></x:sst>"#).into_bytes()),
        ("xl/styles.xml".into(), format!(r#"<x:styleSheet xmlns:x="{MAIN}"><x:cellXfs count="2"><x:xf numFmtId="0"/><x:xf numFmtId="14"/></x:cellXfs></x:styleSheet>"#).into_bytes()),
    ]);
    let limits = Limits::default();
    let input = zip_parts(&entries, CompressionMethod::Stored);
    let result = extract_saved_values_bytes(input, &limits).unwrap();
    let book = result.workbook();
    let sheet = &book.sheets[0];
    let cells = &sheet.cells;
    assert_eq!(
        cells
            .iter()
            .map(|cell| cell.address.to_string())
            .collect::<Vec<_>>(),
        ["A1", "B1", "C4", "D4", "A5"]
    );
    assert_eq!(
        cells[0].stored.value,
        Some(CellValue::String("漢字".into()))
    );
    assert_eq!(cells[1].style.as_ref().unwrap().number_format_id, Some(14));
    assert_eq!(
        cells[3].stored.value,
        Some(CellValue::String("kept </row>".into()))
    );
    assert_eq!(sheet.merges[0].range.to_string(), "A1:B1");
    assert_eq!(
        book.diagnostics
            .iter()
            .filter(|warning| warning.code == "implicit_workbook_resource")
            .count(),
        2
    );

    let (_, rels) = entries
        .iter_mut()
        .find(|(name, _)| name == "xl/_rels/workbook.xml.rels")
        .unwrap();
    *rels = String::from_utf8_lossy(rels).replace("</Relationships>", &format!(r#"<Relationship Id="strings" Type="{REL}/sharedStrings" Target="missing.xml"/></Relationships>"#)).into_bytes();
    assert!(matches!(
        extract_bytes(zip_parts(&entries, CompressionMethod::Stored), &limits),
        Err(PackageError::MissingPart(part)) if part == "xl/missing.xml"
    ));
}

#[test]
fn implicit_workbook_parts_require_spreadsheet_root_qnames() {
    for (kind, root, error) in [
        (
            "sharedStrings",
            r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"/>"#,
            "invalid shared string root",
        ),
        (
            "styles",
            r#"<styleSheet xmlns="urn:vendor"/>"#,
            "invalid styles root",
        ),
    ] {
        let mut entries = parts();
        entries.retain(|(path, _)| path != "_rels/.rels");
        let path = format!("xl/{kind}.xml");
        entries.push((path.clone(), root.as_bytes().to_vec()));
        let limits = Limits::default();
        let input = zip_parts(&entries, CompressionMethod::Stored);
        let canonical = extract_bytes(input.clone(), &limits).unwrap();
        let compact = extract_saved_values_bytes(input, &limits).unwrap();
        for workbook in [&canonical, compact.workbook()] {
            assert_eq!(
                workbook.sheets[0].cells[1].stored.value,
                Some(CellValue::Number(42.0))
            );
            assert!(
                !workbook
                    .diagnostics
                    .iter()
                    .any(|warning| warning.code == "implicit_workbook_resource")
            );
        }

        let (_, relationships) = entries
            .iter_mut()
            .find(|(name, _)| name == "xl/_rels/workbook.xml.rels")
            .unwrap();
        *relationships = String::from_utf8_lossy(relationships)
            .replace("</Relationships>", &format!(r#"<Relationship Id="resource" Type="{REL}/{kind}" Target="{kind}.xml"/></Relationships>"#))
            .into_bytes();
        let input = zip_parts(&entries, CompressionMethod::Stored);
        for result in [
            extract_bytes(input.clone(), &limits).map(|_| ()),
            extract_saved_values_bytes(input, &limits).map(|_| ()),
        ] {
            assert!(matches!(
                result,
                Err(PackageError::MalformedPackage(message)) if message.contains(error) && message.contains(&path)
            ));
        }
    }
}

#[test]
fn windows_zip_separators_resolve_to_the_same_parts_and_preserve_original_hash() {
    let ordinary_parts = parts();
    let ordinary = extract_bytes(
        zip_parts(&ordinary_parts, CompressionMethod::Deflated),
        &Limits::default(),
    )
    .unwrap();
    let windows_parts: Vec<_> = ordinary_parts
        .iter()
        .map(|(name, data)| (name.replace('/', "\\"), data.clone()))
        .collect();
    let bytes = zip_parts(&windows_parts, CompressionMethod::Deflated);
    let hash = hex::encode(Sha256::digest(&bytes));
    let package = Package::from_bytes(bytes.clone(), &Limits::default()).unwrap();
    assert_eq!(package.sha256(), hash);
    assert_eq!(package.input_size(), bytes.len() as u64);
    assert_eq!(package.workbook_part(), "xl/workbook.xml");
    for (name, data) in &ordinary_parts {
        assert_eq!(package.read_part(name).unwrap(), *data);
    }
    assert_eq!(package.compatibility_warnings().len(), 4);
    assert!(package.compatibility_warnings().iter().all(|warning| {
        warning.code == "zip_backslash_separator"
            && warning
                .part
                .as_deref()
                .is_some_and(|part| !part.contains('\\'))
            && warning.message.contains("backslash")
    }));
    let windows = extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(windows.sheets, ordinary.sheets);
}

#[test]
fn separator_normalization_rejects_traversal_roots_and_aliases() {
    for name in [
        "..\\outside.xml",
        "xl\\..\\outside.xml",
        "\\outside.xml",
        "\\\\server\\outside.xml",
        "C:\\outside.xml",
        "xl\\\\outside.xml",
        "xl\\.\\outside.xml",
    ] {
        let mut entries = parts();
        entries.push((name.into(), b"evidence".to_vec()));
        assert_malformed(zip_parts(&entries, CompressionMethod::Stored), name);
    }
    for alias in ["xl\\workbook.xml", "XL\\WORKBOOK.XML"] {
        let mut entries = parts();
        entries.push((alias.into(), b"different evidence".to_vec()));
        assert_malformed(zip_parts(&entries, CompressionMethod::Stored), alias);
    }
}

#[test]
fn relationship_sources_resolve_unique_member_casing_without_losing_relationships() {
    let mut entries = parts();
    entries
        .iter_mut()
        .find(|(name, _)| name == "xl/worksheets/sheet1.xml")
        .unwrap()
        .0 = "xl/worksheets/Sheet1.xml".into();
    entries.push((
        "xl/worksheets/_rels/sheet1.xml.rels".into(),
        format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="image" Type="{REL}/image" Target="../media/image1.png"/></Relationships>"#).into_bytes(),
    ));
    entries.push(("xl/media/image1.png".into(), b"image evidence".to_vec()));
    let package = Package::from_bytes(
        zip_parts(&entries, CompressionMethod::Stored),
        &Limits::default(),
    )
    .unwrap();
    for name in ["xl/worksheets/Sheet1.xml", "xl/worksheets/sheet1.xml"] {
        let relationships = package.relationships(name).unwrap();
        assert_eq!(relationships.len(), 1);
        assert_eq!(relationships[0].id, "image");
        assert_eq!(
            relationships[0].resolved_target.as_deref(),
            Some("xl/media/image1.png")
        );
    }
    assert!(package.compatibility_warnings().iter().any(|warning| {
        warning.code == "relationship_source_case_mismatch"
            && warning.part.as_deref() == Some("xl/worksheets/_rels/sheet1.xml.rels")
    }));
}

#[test]
fn unaddressable_pivot_external_path_preserves_exact_xml_and_is_inventoried() {
    let mut entries = parts();
    let content_types = entries
        .iter_mut()
        .find(|(name, _)| name == "[Content_Types].xml")
        .unwrap();
    content_types.1 = String::from_utf8(content_types.1.clone()).unwrap().replace(
        "</Types>",
        r#"<Override PartName="/xl/pivotCache/pivotCacheDefinition1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheDefinition+xml"/></Types>"#,
    ).into_bytes();
    entries.push((
        "xl/pivotCache/pivotCacheDefinition1.xml".into(),
        format!(r#"<pivotCacheDefinition xmlns="{MAIN}"/>"#).into_bytes(),
    ));
    let lexical_xml = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="{PACKAGE_REL}"><Relationship Type = '{REL}/externalLinkPath' TargetMode="External" /></Relationships>"#
    );
    let relationships_part = "xl/pivotCache/_rels/pivotCacheDefinition1.xml.rels";
    entries.push((relationships_part.into(), lexical_xml.clone().into_bytes()));
    let bytes = zip_parts(&entries, CompressionMethod::Stored);
    let package_hash = hex::encode(Sha256::digest(&bytes));
    let part_hash = hex::encode(Sha256::digest(lexical_xml.as_bytes()));
    let package = Package::from_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(
        package
            .unaddressable_external_relationship_sources()
            .collect::<Vec<_>>(),
        ["xl/pivotCache/pivotCacheDefinition1.xml"]
    );
    assert!(
        package
            .relationships("xl/pivotCache/pivotCacheDefinition1.xml")
            .unwrap()
            .is_empty()
    );
    let warning = package
        .compatibility_warnings()
        .iter()
        .find(|warning| warning.code == "unaddressable_pivot_external_relationship")
        .unwrap();
    assert_eq!(warning.part.as_deref(), Some(relationships_part));
    assert!(warning.message.contains(&format!("{lexical_xml:?}")));
    assert!(warning.message.contains(&package_hash));
    assert!(warning.message.contains(&part_hash));
    assert_eq!(
        package.read_part(relationships_part).unwrap(),
        lexical_xml.as_bytes()
    );

    // The same malformed relation is still fatal for ordinary workbook parts.
    let mut required = parts();
    required.push((
        "xl/_rels/workbook.xml.rels".replace("workbook", "worksheet"),
        lexical_xml.into_bytes(),
    ));
    assert_malformed(
        zip_parts(&required, CompressionMethod::Stored),
        "required relationship attributes",
    );
    // Even unsupported pivot caches must reject an unsafe internal target.
    let rel = entries
        .iter_mut()
        .find(|(name, _)| name == relationships_part)
        .unwrap();
    rel.1 = format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="path" Type="{REL}/externalLinkPath" Target="../../../outside.xml"/></Relationships>"#).into_bytes();
    assert_malformed(
        zip_parts(&entries, CompressionMethod::Stored),
        "pivot-cache traversal",
    );
}

#[test]
fn ascii_utf8_flag_mismatch_is_accepted_with_a_warning_in_both_directions() {
    for central_utf8 in [false, true] {
        let mut bytes = zip_parts(&parts(), CompressionMethod::Deflated);
        let central = central_records(&bytes)[0];
        let local = local_record(&bytes, central);
        let flags = u16_at(&bytes, central + 8) & !0x800;
        put16(
            &mut bytes,
            central + 8,
            flags | (u16::from(central_utf8) * 0x800),
        );
        put16(
            &mut bytes,
            local + 6,
            flags | (u16::from(!central_utf8) * 0x800),
        );
        let package = Package::from_bytes(bytes, &Limits::default()).unwrap();
        let warnings = package.compatibility_warnings();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].code, "zip_ascii_encoding_flag_mismatch");
        assert_eq!(warnings[0].part.as_deref(), Some("[Content_Types].xml"));
    }
}

#[test]
fn ascii_encoding_flag_recovery_rejects_alternate_unicode_path_metadata() {
    let mut bytes = zip_parts(&parts(), CompressionMethod::Stored);
    let central = central_records(&bytes)[0];
    let local = local_record(&bytes, central);
    let flags = u16_at(&bytes, local + 6) ^ 0x800;
    put16(&mut bytes, local + 6, flags);
    let old_end = bytes.len() - 22;
    let old_central_size = u32_at(&bytes, old_end + 12);
    let extra_len = u16_at(&bytes, central + 30);
    let insert = central + 46 + u16_at(&bytes, central + 28) as usize + extra_len as usize;
    // Unicode-path field with a version, CRC and alternate path. Even an
    // invalid CRC must not broaden the narrow encoding-flag exception.
    let extra = [0x75, 0x70, 6, 0, 1, 0, 0, 0, 0, b'x'];
    bytes.splice(insert..insert, extra);
    put16(&mut bytes, central + 30, extra_len + extra.len() as u16);
    put32(
        &mut bytes,
        old_end + extra.len() + 12,
        old_central_size + extra.len() as u32,
    );
    let error = Package::from_bytes(bytes, &Limits::default()).unwrap_err();
    assert!(
        error.to_string().contains("Unicode path extra field"),
        "{error}"
    );
}

#[test]
fn non_ascii_names_other_flags_compression_and_local_name_mismatches_still_fail() {
    let mut entries = parts();
    entries.push(("evidence-한글.xml".into(), b"evidence".to_vec()));
    let mut bytes = zip_parts(&entries, CompressionMethod::Stored);
    let central = *central_records(&bytes).last().unwrap();
    let local = local_record(&bytes, central);
    let flags = u16_at(&bytes, local + 6) ^ 0x800;
    put16(&mut bytes, local + 6, flags);
    assert_malformed(bytes, "non-ASCII encoding mismatch");

    for bit in [0x2, 0x8, 0x10, 0x1000] {
        let mut bytes = zip_parts(&parts(), CompressionMethod::Stored);
        let central = central_records(&bytes)[0];
        let local = local_record(&bytes, central);
        let flags = u16_at(&bytes, local + 6) ^ bit;
        put16(&mut bytes, local + 6, flags);
        assert_malformed(bytes, "other flag mismatch");
    }
    let mut bytes = zip_parts(&parts(), CompressionMethod::Stored);
    let central = central_records(&bytes)[0];
    let local = local_record(&bytes, central);
    put16(&mut bytes, local + 8, 8);
    assert_malformed(bytes, "compression mismatch");

    let mut bytes = zip_parts(&parts(), CompressionMethod::Stored);
    let central = central_records(&bytes)[2];
    let local = local_record(&bytes, central);
    bytes[local + 32] = b'\\';
    assert_malformed(bytes, "local and central separator mismatch");
}

#[test]
fn crc_size_overlap_and_resource_checks_survive_separator_compatibility() {
    let mut entries: Vec<_> = parts()
        .into_iter()
        .map(|(name, data)| (name.replace('/', "\\"), data))
        .collect();
    entries.push(("payload".into(), vec![b'z'; 8192]));
    let bytes = zip_parts(&entries, CompressionMethod::Stored);
    let central = *central_records(&bytes).last().unwrap();
    let local = local_record(&bytes, central);
    let start = data_start(&bytes, local);
    let mut corrupt = bytes.clone();
    corrupt[start] ^= 1;
    assert_malformed(corrupt, "CRC corruption");
    for size in [8191, 8193] {
        let mut corrupt = bytes.clone();
        put32(&mut corrupt, central + 24, size);
        put32(&mut corrupt, local + 22, size);
        assert_malformed(corrupt, "declared expanded size mismatch");
    }

    let mut overlap = bytes.clone();
    let records = central_records(&overlap);
    let first_local = local_record(&overlap, records[0]);
    let next_local = local_record(&overlap, records[1]);
    let overlapping_size = next_local + 1 - data_start(&overlap, first_local);
    put32(&mut overlap, records[0] + 20, overlapping_size as u32);
    let error = Package::from_bytes(overlap, &Limits::default()).unwrap_err();
    assert!(
        error.to_string().contains("headers or data overlap"),
        "{error}"
    );

    for limits in [
        Limits {
            max_input_bytes: 100,
            ..Limits::default()
        },
        Limits {
            max_zip_entries: 2,
            ..Limits::default()
        },
        Limits {
            max_part_bytes: 1024,
            ..Limits::default()
        },
        Limits {
            max_expanded_bytes: 1024,
            ..Limits::default()
        },
    ] {
        assert!(Package::from_bytes(bytes.clone(), &limits).is_err());
    }
    let compressed = zip_parts(&entries, CompressionMethod::Deflated);
    let mut corrupt = compressed.clone();
    let central = *central_records(&corrupt).last().unwrap();
    let local = local_record(&corrupt, central);
    put32(&mut corrupt, central + 24, 1);
    put32(&mut corrupt, local + 22, 1);
    assert!(
        Package::from_bytes(
            corrupt,
            &Limits {
                max_part_bytes: 1024,
                ..Limits::default()
            }
        )
        .is_err()
    );
}
