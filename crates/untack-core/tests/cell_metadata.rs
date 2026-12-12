use std::{
    io::{Cursor, Read, Write},
    path::PathBuf,
};
use untack_core::{
    content,
    extract::{extract_bytes, extract_path},
    limits::Limits,
    model::*,
};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const DYNAMIC: &str = "http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray";
const RICH: &str = "http://schemas.microsoft.com/office/spreadsheetml/2017/richdata";

// Reduced vocabulary from the pinned Excel-produced xlookup/Spill originals.
fn metadata() -> String {
    format!(
        r#"<metadata xmlns="{NS}" xmlns:xda="{DYNAMIC}" xmlns:rd="{RICH}"><metadataTypes count="2"><metadataType name="XLDAPR" cellMeta="1"/><metadataType name="XLRICHVALUE"/></metadataTypes><futureMetadata name="XLDAPR" count="1"><bk><extLst><ext uri="{{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}}"><xda:dynamicArrayProperties fDynamic="1" fCollapsed="0"/></ext></extLst></bk></futureMetadata><futureMetadata name="XLRICHVALUE" count="1"><bk><extLst><ext uri="{{3e2802c4-a4d2-4d8b-9148-e3be6c30e623}}"><rd:rvb i="0"/></ext></extLst></bk></futureMetadata><cellMetadata count="1"><bk><rc t="1" v="0"/></bk></cellMetadata><valueMetadata count="1"><bk><rc t="2" v="0"/></bk></valueMetadata></metadata>"#
    )
}

fn package(sheet_body: &str, metadata: &str) -> Vec<u8> {
    let files = vec![
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/metadata.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheetMetadata+xml"/></Types>"#.to_string(),
        ),
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="book" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{NS}" xmlns:r="{REL}"><sheets><sheet name="Saved" sheetId="1" r:id="s"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="s" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="meta" Type="{REL}/sheetMetadata" Target="metadata.xml"/><Relationship Id="data" Type="http://schemas.microsoft.com/office/2017/06/relationships/rdRichValue" Target="rich/data.xml"/><Relationship Id="structure" Type="http://schemas.microsoft.com/office/2017/06/relationships/rdRichValueStructure" Target="rich/structure.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(
                r#"<worksheet xmlns="{NS}"><sheetData><row r="1">{sheet_body}</row></sheetData></worksheet>"#
            ),
        ),
        ("xl/metadata.xml", metadata.into()),
        (
            "xl/rich/data.xml",
            format!(
                r#"<rvData xmlns="{RICH}" count="1"><rv s="0"><v>0</v><v>8</v><v>3</v><v>1</v></rv></rvData>"#
            ),
        ),
        (
            "xl/rich/structure.xml",
            format!(
                r#"<rvStructures xmlns="{RICH}" count="1"><s t="_error"><k n="colOffset" t="i"/><k n="errorType" t="i"/><k n="rwOffset" t="i"/><k n="subType" t="i"/></s></rvStructures>"#
            ),
        ),
    ];
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in files {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn change_part(bytes: Vec<u8>, target: &str, old: &str, new: &str) -> Vec<u8> {
    let mut input = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..input.len() {
        let mut part = input.by_index(index).unwrap();
        let name = part.name().unwrap().to_string();
        let mut text = String::new();
        part.read_to_string(&mut text).unwrap();
        if name == target {
            text = text.replace(old, new);
        }
        output
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        output.write_all(text.as_bytes()).unwrap();
    }
    output.finish().unwrap().into_inner()
}

fn status(book: &Workbook, feature: &str) -> CoverageStatus {
    book.coverage
        .iter()
        .find(|item| item.feature == feature)
        .unwrap()
        .status
}

#[test]
fn saved_metadata_links_do_not_recalculate_or_replace_cached_values() {
    let bytes = package(
        r#"<c r="A1" cm="1" vm="1" t="e"><f t="array" ref="A1:B1">_xlfn.SEQUENCE(1,2)</f><v>#SPILL!</v></c><c r="B1" cm="0" vm="0"/><c r="C1"/>"#,
        &metadata(),
    );
    let book = extract_bytes(bytes.clone(), &Limits::default()).unwrap();
    assert_eq!(book.cell_metadata.len(), 1);
    let part = &book.cell_metadata[0];
    assert_eq!(part.metadata_types[1].index, 2);
    assert_eq!(part.metadata_types[1].name.as_deref(), Some("XLRICHVALUE"));
    assert_eq!(
        part.value_metadata[0].records[0].metadata_type_index,
        Some(2)
    );
    assert_eq!(
        part.value_metadata[0].records[0].metadata_record_index,
        Some(0)
    );
    let dynamic = &part.future_metadata[0].blocks[0].dynamic_arrays[0];
    assert_eq!(dynamic.dynamic, Some(true));
    assert_eq!(dynamic.collapsed, Some(false));
    assert_eq!(
        part.future_metadata[1].blocks[0].rich_value_indices,
        vec![Some(0)]
    );
    let cells = &book.sheets[0].cells;
    assert_eq!(cells.len(), 3);
    assert_eq!(cells[0].stored.raw_value.as_text(), Some("#SPILL!"));
    assert!(cells[0].stored.value.is_none());
    assert_eq!(
        cells[0].metadata.as_ref().unwrap().cell_metadata_index,
        Some(1)
    );
    assert_eq!(
        cells[0].metadata.as_ref().unwrap().metadata_part.as_deref(),
        Some("xl/metadata.xml")
    );
    assert_eq!(
        cells[1].metadata.as_ref().unwrap().value_metadata_index,
        Some(0)
    );
    assert!(cells[2].metadata.is_none());
    assert_eq!(status(&book, "cell_metadata"), CoverageStatus::Extracted);
    assert_eq!(status(&book, "dynamic_arrays"), CoverageStatus::Extracted);
    assert_eq!(status(&book, "rich_values"), CoverageStatus::Extracted);
    let compact = content::extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(compact.workbook().cell_metadata, book.cell_metadata);
    assert_eq!(compact.workbook().rich_value_parts, book.rich_value_parts);
    assert_eq!(
        compact.workbook().sheets[0].cells[0].metadata,
        cells[0].metadata
    );
    assert_eq!(
        serde_json::from_value::<Workbook>(serde_json::to_value(&book).unwrap()).unwrap(),
        book
    );
}

#[test]
fn signed_zero_metadata_indices_preserve_source_spelling() {
    let xml = metadata().replace(r#"<rc t="2" v="0"/>"#, r#"<rc t="2" v="-0"/>"#);
    let bytes = package(
        r#"<c r="A1" cm="&#x9; -000 &#xA;" vm="-0"><v>42</v></c>"#,
        &xml,
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let cell = &book.sheets[0].cells[0];
    let refs = cell.metadata.as_ref().unwrap();
    assert_eq!(refs.cell_metadata_index, Some(0));
    assert_eq!(refs.value_metadata_index, Some(0));
    assert_eq!(refs.attributes["cm"], "\t -000 \n");
    assert_eq!(refs.attributes["vm"], "-0");
    assert_eq!(cell.stored.value, Some(CellValue::Number(42.0)));
    let record = &book.cell_metadata[0].value_metadata[0].records[0];
    assert_eq!(record.metadata_record_index, Some(0));
    assert_eq!(record.attributes["v"], "-0");
    assert_eq!(status(&book, "cell_metadata"), CoverageStatus::Extracted);
}

#[test]
fn signed_zero_rich_value_indices_link_saved_records() {
    let xml = metadata().replace(r#"<rd:rvb i="0"/>"#, r#"<rd:rvb i="-0"/>"#);
    let bytes = package(r#"<c r="A1" vm="1" t="e"><v>#VALUE!</v></c>"#, &xml);
    let bytes = change_part(bytes, "xl/rich/data.xml", r#"s="0""#, r#"s="-0""#);
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let RichValueContent::Data { values } = &book
        .rich_value_parts
        .iter()
        .find(|part| part.source_part == "xl/rich/data.xml")
        .unwrap()
        .content
    else {
        panic!("data")
    };
    assert_eq!(values[0].structure_index, Some(0));
    assert_eq!(values[0].attributes["s"], "-0");
    assert_eq!(values[0].values[1].source_text, "8");
    assert_eq!(
        book.cell_metadata[0].future_metadata[1].blocks[0].rich_value_indices,
        [Some(0)]
    );
    assert_eq!(status(&book, "rich_values"), CoverageStatus::Extracted);
}

#[test]
fn empty_rich_value_data_accepts_a_signed_zero_count() {
    let bytes = package("", &format!(r#"<metadata xmlns="{NS}"/>"#));
    let bytes = change_part(
        bytes,
        "xl/rich/data.xml",
        r#"count="1"><rv s="0"><v>0</v><v>8</v><v>3</v><v>1</v></rv></rvData>"#,
        r#"count="-0"/>"#,
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let data = &book.rich_value_parts[0];
    let RichValueContent::Data { values } = &data.content else {
        panic!("data")
    };
    assert!(values.is_empty());
    assert_eq!(data.attributes["count"], "-0");
    assert_eq!(status(&book, "rich_values"), CoverageStatus::Extracted);
}

#[test]
fn malformed_and_out_of_range_indices_remain_lexical_and_partial() {
    let xml = metadata().replace("<rc t=\"2\" v=\"0\"/>", "<rc t=\"99\" v=\"0\"/>");
    let book = extract_bytes(
        package(r#"<c r="A1" cm=" 99 " vm="bogus"><v>42</v></c>"#, &xml),
        &Limits::default(),
    )
    .unwrap();
    let cell = &book.sheets[0].cells[0];
    let refs = cell.metadata.as_ref().unwrap();
    assert_eq!(refs.cell_metadata_index, Some(99));
    assert_eq!(refs.value_metadata_index, None);
    assert_eq!(refs.attributes["cm"], " 99 ");
    assert_eq!(refs.attributes["vm"], "bogus");
    assert_eq!(cell.stored.value, Some(CellValue::Number(42.0)));
    assert_eq!(
        status(&book, "cell_metadata"),
        CoverageStatus::PresentButUnsupported
    );
    assert!(
        book.diagnostics
            .iter()
            .any(|item| item.code == "unresolved_cell_metadata_reference")
    );
}

#[test]
fn unknown_future_payloads_keep_evidence_and_partial_coverage() {
    let xml = metadata().replace(
        "<xda:dynamicArrayProperties",
        "<xda:unknownFutureProperties",
    );
    let book = extract_bytes(
        package(r#"<c r="A1" cm="1"><v>7</v></c>"#, &xml),
        &Limits::default(),
    )
    .unwrap();
    assert!(
        book.cell_metadata[0].future_metadata[0].blocks[0]
            .dynamic_arrays
            .is_empty()
    );
    assert_eq!(
        status(&book, "cell_metadata"),
        CoverageStatus::PresentButUnsupported
    );
    assert_eq!(
        status(&book, "dynamic_arrays"),
        CoverageStatus::PresentButUnsupported
    );
    assert!(
        serde_json::to_string(&book.extension_content)
            .unwrap()
            .contains("unknownFutureProperties")
    );
    assert!(
        serde_json::to_string(&book.cell_metadata[0].properties)
            .unwrap()
            .contains("unknownFutureProperties")
    );
}

#[test]
fn unselected_mc_cell_metadata_is_inventoried_without_creating_a_cell() {
    let cells = r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:u="urn:future"><mc:Choice Requires="u"><c r="A1" cm="99"><v>99</v></c></mc:Choice><mc:Fallback><c r="A1"><v>7</v></c></mc:Fallback></mc:AlternateContent>"#;
    let book = extract_bytes(package(cells, &metadata()), &Limits::default()).unwrap();
    assert_eq!(book.sheets[0].cells.len(), 1);
    assert!(book.sheets[0].cells[0].metadata.is_none());
    assert_eq!(
        book.sheets[0].cells[0].stored.value,
        Some(CellValue::Number(7.0))
    );
    assert_eq!(
        status(&book, "cell_metadata"),
        CoverageStatus::PresentButUnsupported
    );
    let evidence = serde_json::to_string(&book.extension_content).unwrap();
    assert!(evidence.contains("cm") && evidence.contains("99"));
}

#[test]
fn dangling_rich_structure_indices_remain_saved_and_partial() {
    let bytes = package(r#"<c r="A1" vm="1" t="e"><v>#SPILL!</v></c>"#, &metadata());
    let bytes = change_part(bytes, "xl/rich/data.xml", "s=\"0\"", "s=\"4294967295\"");
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let RichValueContent::Data { values } = &book
        .rich_value_parts
        .iter()
        .find(|part| part.source_part == "xl/rich/data.xml")
        .unwrap()
        .content
    else {
        panic!("data")
    };
    assert_eq!(values[0].structure_index, Some(u32::MAX));
    assert_eq!(values[0].values[1].source_text, "8");
    assert_eq!(
        status(&book, "rich_values"),
        CoverageStatus::PresentButUnsupported
    );
    assert_eq!(
        book.sheets[0].cells[0].stored.raw_value.as_text(),
        Some("#SPILL!")
    );
}

#[test]
fn counts_are_hints_and_rich_text_escapes_keep_their_original_spelling() {
    let bytes = package(r#"<c r="A1" vm="1" t="e"><v>#VALUE!</v></c>"#, &metadata());
    let bytes = change_part(bytes, "xl/rich/data.xml", "<v>3</v>", "<v>한_x0041_😀</v>");
    let bytes = change_part(
        bytes,
        "xl/rich/data.xml",
        "count=\"1\"",
        "count=\"4294967295\"",
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let RichValueContent::Data { values } = &book
        .rich_value_parts
        .iter()
        .find(|part| part.source_part == "xl/rich/data.xml")
        .unwrap()
        .content
    else {
        panic!("data")
    };
    assert_eq!(values.len(), 1);
    assert_eq!(values[0].values[2].source_text, "한_x0041_😀");
    assert_eq!(values[0].values[2].text, "한A😀");
    assert_eq!(
        status(&book, "rich_values"),
        CoverageStatus::PresentButUnsupported
    );
    assert_eq!(
        book.sheets[0].cells[0].stored.raw_value.as_text(),
        Some("#VALUE!")
    );
}

#[test]
fn external_metadata_relationships_are_never_read() {
    let bytes = package(r#"<c r="A1" cm="1"><v>7</v></c>"#, &metadata());
    let bytes = change_part(
        bytes,
        "xl/_rels/workbook.xml.rels",
        "Target=\"metadata.xml\"",
        "Target=\"https://example.invalid/metadata\" TargetMode=\"External\"",
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    assert!(book.cell_metadata.is_empty());
    assert_eq!(
        status(&book, "cell_metadata"),
        CoverageStatus::PresentButUnsupported
    );
    assert!(
        book.sheets[0].cells[0]
            .metadata
            .as_ref()
            .unwrap()
            .metadata_part
            .is_none()
    );
    assert!(
        book.diagnostics
            .iter()
            .any(|item| item.code == "external_cell_metadata_part")
    );
}

#[test]
fn metadata_projection_obeys_model_item_and_text_budgets() {
    let bytes = package(r#"<c r="A1" cm="1"><v>7</v></c>"#, &metadata());
    let limits = Limits {
        max_metadata_items: 12,
        ..Limits::default()
    };
    assert!(extract_bytes(bytes.clone(), &limits).is_err());
    let limits = Limits {
        max_string_bytes: 512,
        ..Limits::default()
    };
    let bytes = change_part(
        bytes,
        "xl/rich/data.xml",
        "<v>3</v>",
        &format!("<v>{}</v>", "x".repeat(513)),
    );
    assert!(extract_bytes(bytes, &limits).is_err());
}

#[test]
#[ignore = "requires the six pinned genuine metadata originals"]
fn original_metadata_dynamic_arrays_and_rich_values_match_saved_xml() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sources = [
        (
            "data/all-spreadsheets-20261019/xlsx/calamine/picture_richdata.xlsx",
            "d530b333405b18ce9f29fcc5be54b7a7b0d3a9e1cdfea1d1b91f65991377c585",
            false,
            4,
            1,
        ),
        (
            "data/all-spreadsheets-20261019/xlsx/calamine/pictures_in_cell_and_over_cell.xlsx",
            "3460ee84d72a1b5d43bc0ef6676b5712868e1292060dbfd67a646ea477703c4a",
            false,
            4,
            2,
        ),
        (
            "data/all-spreadsheets-20261019/xlsx/poi/xlookup.xlsx",
            "4d8fd3db6469df14f280964b3a447e0be027eda0e2195ca62693e92d8d353910",
            true,
            0,
            1,
        ),
        (
            "data/full-features-20261019/corpus/originals/libreoffice-xlsx/SimpleSpillOperatorFixture.xlsx",
            "87d624ad9e4493a4481ec84d14336757085088f9cfca382b89b4c0d9d1cb98d1",
            true,
            0,
            3,
        ),
        (
            "data/full-features-20261019/corpus/originals/libreoffice-xlsx/Spill.xlsx",
            "c1e17e7d0d8b8f1cae95461eb9145e025a9a151efc52718f72596283b5da20b0",
            true,
            3,
            6,
        ),
        (
            "data/full-features-20261019/corpus/originals/libreoffice-xlsx/external-ref-wholecol-xlookup.xlsx",
            "4ef073b06fd06a7751a0b22d767dde4af3cab9ac454b770708193fba57e54a41",
            true,
            3,
            1,
        ),
    ];
    for (path, hash, dynamic, rich_parts, linked_cells) in sources {
        let book = extract_path(root.join(path), &Limits::default()).unwrap();
        assert_eq!(book.source.sha256.as_str(), hash, "{path}");
        assert_eq!(book.cell_metadata.len(), 1, "{path}");
        assert_eq!(book.rich_value_parts.len(), rich_parts, "{path}");
        assert_eq!(
            book.sheets
                .iter()
                .flat_map(|sheet| &sheet.cells)
                .filter(|cell| cell.metadata.is_some())
                .count(),
            linked_cells,
            "{path}"
        );
        assert_eq!(
            status(&book, "cell_metadata"),
            CoverageStatus::Extracted,
            "{path}"
        );
        assert_eq!(
            status(&book, "dynamic_arrays"),
            if dynamic {
                CoverageStatus::Extracted
            } else {
                CoverageStatus::NotPresent
            },
            "{path}"
        );
        assert_eq!(
            status(&book, "rich_values"),
            if rich_parts > 0 {
                CoverageStatus::Extracted
            } else {
                CoverageStatus::NotPresent
            },
            "{path}"
        );
        if dynamic {
            let dynamic = &book.cell_metadata[0].future_metadata[0].blocks[0].dynamic_arrays[0];
            assert_eq!(
                (dynamic.dynamic, dynamic.collapsed),
                (Some(true), Some(false))
            );
        }
        for part in &book.rich_value_parts {
            match &part.content {
                RichValueContent::Relationships { relationships } => {
                    for (index, relationship) in relationships.iter().enumerate() {
                        assert_eq!(relationship.index, index as u32);
                        assert_eq!(
                            relationship.relationship_id.as_deref(),
                            Some(format!("rId{}", index + 1).as_str())
                        );
                        assert_eq!(
                            relationship
                                .relationship
                                .as_ref()
                                .unwrap()
                                .resolved_part
                                .as_deref(),
                            Some(format!("xl/media/image{}.png", index + 1).as_str())
                        );
                        assert!(!relationship.relationship.as_ref().unwrap().external);
                    }
                }
                RichValueContent::Data { values } => {
                    assert_eq!(values[0].structure_index, Some(0));
                    assert_eq!(values[0].values[0].source_text, "0");
                    assert_eq!(
                        values[0].values[1].source_text,
                        if dynamic { "8" } else { "5" }
                    );
                    if path.contains("pictures_in_cell") {
                        assert_eq!(values.len(), 2);
                        assert_eq!(values[1].values[2].text, "Some text");
                    }
                }
                RichValueContent::Structures { structures } => {
                    assert_eq!(
                        structures[0].value_type.as_deref(),
                        Some(if dynamic { "_error" } else { "_localImage" })
                    );
                    assert_eq!(
                        structures[0].keys[0].name.as_deref(),
                        Some(if dynamic {
                            "colOffset"
                        } else {
                            "_rvRel:LocalImageIdentifier"
                        })
                    );
                }
                RichValueContent::Types { global_key_flags } => {
                    assert_eq!(global_key_flags.len(), 10);
                    assert_eq!(global_key_flags[0].name.as_deref(), Some("_Self"));
                    assert_eq!(global_key_flags[0].flags.len(), 2);
                    assert_eq!(
                        global_key_flags[0].flags[0].name.as_deref(),
                        Some("ExcludeFromFile")
                    );
                    assert_eq!(global_key_flags[0].flags[0].value, Some(true));
                }
            }
        }
        let compact = content::extract_path(root.join(path), &Limits::default()).unwrap();
        assert_eq!(compact.workbook().cell_metadata, book.cell_metadata);
        assert_eq!(compact.workbook().rich_value_parts, book.rich_value_parts);
    }
}
