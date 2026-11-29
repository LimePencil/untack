use std::{
    io::{Cursor, Read, Write},
    path::PathBuf,
};
use untack_core::{
    extract::{extract_bytes, extract_path},
    limits::Limits,
    model::*,
};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MAP: &str = r#"<Map ID="7" Name="Saved" RootElement="entry" SchemaID="s" ShowImportExportValidationErrors="false" AutoFit="true" Append="false" PreserveSortAFLayout="1" PreserveFormat="0"><DataBinding DataBindingName="offline" FileBinding="true" FileBindingName="https://invalid.example/unopened.xml" ConnectionID="90" DataBindingLoadMode="1"/></Map>"#;
const SINGLE: &str = r#"<singleXmlCell id="2" r="Z99" connectionId="90"><xmlCellPr id="3" uniqueName="saved-name"><xmlPr mapId="7" xpath="/p:entry/@value" xmlDataType="string"/></xmlCellPr></singleXmlCell>"#;
const COLUMN: &str = r#"<tableColumn id="900" name="heading"><xmlColumnPr mapId="7" xpath="/p:entry/p:value" xmlDataType="string" denormalized="false"/></tableColumn>"#;

fn package(map_body: &str, single_body: &str, column: &str) -> Vec<u8> {
    custom_package(
        map_body,
        single_body,
        column,
        &format!(r#"<Relationship Id="m" Type="{REL}/xmlMaps" Target="maps.xml"/>"#),
        &format!(
            r#"<Relationship Id="single" Type="{REL}/tableSingleCells" Target="../single.xml"/><Relationship Id="table" Type="{REL}/table" Target="../table.xml"/>"#
        ),
        r#"<tableParts count="1"><tablePart r:id="table"/></tableParts>"#,
    )
}

fn custom_package(
    map_body: &str,
    single_body: &str,
    column: &str,
    book_rels: &str,
    sheet_rels: &str,
    sheet_body: &str,
) -> Vec<u8> {
    let parts = vec![
        (
            "[Content_Types].xml",
            format!(
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#
            ),
        ),
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="b" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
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
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="s" Type="{REL}/worksheet" Target="worksheets/s.xml"/>{book_rels}</Relationships>"#
            ),
        ),
        (
            "xl/worksheets/s.xml",
            format!(
                r#"<worksheet xmlns="{NS}" xmlns:r="{REL}"><sheetData/>{sheet_body}</worksheet>"#
            ),
        ),
        (
            "xl/worksheets/_rels/s.xml.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{sheet_rels}</Relationships>"#
            ),
        ),
        (
            "xl/maps.xml",
            format!(
                r#"<MapInfo xmlns="{NS}" xmlns:xsd="http://www.w3.org/2001/XMLSchema" SelectionNamespaces="xmlns:p='urn:entry'"><Schema ID="s" Namespace="urn:entry" SchemaRef="https://invalid.example/schema.xsd"><xsd:schema targetNamespace="urn:entry"><xsd:import schemaLocation="https://invalid.example/unopened.xsd"/></xsd:schema></Schema>{map_body}</MapInfo>"#
            ),
        ),
        (
            "xl/single.xml",
            format!(r#"<singleXmlCells xmlns="{NS}">{single_body}</singleXmlCells>"#),
        ),
        (
            "xl/table.xml",
            format!(
                r#"<table xmlns="{NS}" id="33" name="SavedTable" displayName="SavedTable" ref="C4:C9"><tableColumns count="1">{column}</tableColumns></table>"#
            ),
        ),
    ];
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (path, text) in parts {
        writer
            .start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(text.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn mapping_status(book: &Workbook) -> CoverageStatus {
    book.coverage
        .iter()
        .find(|coverage| coverage.feature == "xml_mappings")
        .unwrap()
        .status
}

fn change_parts(bytes: Vec<u8>, changes: Vec<(&str, String)>) -> Vec<u8> {
    let mut source = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut parts = std::collections::BTreeMap::new();
    for index in 0..source.len() {
        let mut part = source.by_index(index).unwrap();
        let path = part.name().unwrap().to_string();
        let mut text = String::new();
        part.read_to_string(&mut text).unwrap();
        parts.insert(path, text);
    }
    for (path, text) in changes {
        parts.insert(path.to_string(), text);
    }
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (path, text) in parts {
        writer
            .start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(text.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn saved_xml_mapping_ids_and_worksheet_bindings_do_not_create_cells() {
    let book = extract_bytes(package(MAP, SINGLE, COLUMN), &Limits::default()).unwrap();
    assert_eq!(mapping_status(&book), CoverageStatus::Extracted);
    let info = &book.xml_maps[0];
    assert_eq!(info.source_part, "xl/maps.xml");
    assert_eq!(info.relationship_id, "m");
    assert_eq!(info.source_element_index, 1);
    assert_eq!(
        info.selection_namespaces.as_deref(),
        Some("xmlns:p='urn:entry'")
    );
    let schema = &info.schemas[0];
    assert_eq!(schema.id.as_deref(), Some("s"));
    assert_eq!(
        schema.schema_ref.as_deref(),
        Some("https://invalid.example/schema.xsd")
    );
    assert_eq!(
        schema.properties[0].children[0].attributes["schemaLocation"],
        "https://invalid.example/unopened.xsd"
    );
    let map = &info.maps[0];
    assert_eq!(map.id, Some(7));
    assert_eq!(map.preserve_sort_af_layout, Some(true));
    assert_eq!(map.preserve_format, Some(false));
    let data = map.data_binding.as_ref().unwrap();
    assert_eq!(data.connection_id, Some(90));
    assert_eq!(data.file_binding, Some(true));
    assert_eq!(data.load_mode, Some(1));
    let sheet = &book.sheets[0];
    assert!(sheet.cells.is_empty());
    assert_eq!(sheet.observed_bounds, None);
    let cell = &sheet.xml_cell_bindings[0];
    assert_eq!(cell.range, Some("Z99".parse().unwrap()));
    assert_eq!(cell.id, Some(2));
    assert_eq!(cell.cell_property_id, Some(3));
    assert_eq!(
        cell.mapping.as_ref().unwrap().xpath.as_deref(),
        Some("/p:entry/@value")
    );
    assert_eq!(cell.source_element_index, 2);
    let table = &sheet.xml_table_bindings[0];
    assert_eq!(table.table_range, Some("C4:C9".parse().unwrap()));
    assert_eq!(table.column_index, 0);
    assert_eq!(table.column_id, Some(900));
    assert_eq!(table.mapping.map_id, Some(7));
    assert_eq!(table.denormalized, Some(false));
    assert!(table.source_element_index > cell.source_element_index);
    assert_eq!(
        book.coverage
            .iter()
            .find(|item| item.feature == "tables")
            .unwrap()
            .status,
        CoverageStatus::PresentButUnsupported
    );
}

#[test]
fn invalid_and_ambiguous_xml_mapping_fields_remain_source_evidence() {
    let map = MAP
        .replace("ID=\"7\"", "ID=\"bad\"")
        .replace("AutoFit=\"true\"", "AutoFit=\"maybe\"");
    let single = SINGLE.replace("r=\"Z99\"", "r=\"A1:B2\"").replace("<xmlPr mapId=\"7\" xpath=\"/p:entry/@value\" xmlDataType=\"string\"/>", "<xmlPr mapId=\"7\" xpath=\"first\" xmlDataType=\"string\"/><xmlPr mapId=\"8\" xpath=\"second\" xmlDataType=\"string\"/>");
    let book = extract_bytes(package(&map, &single, COLUMN), &Limits::default()).unwrap();
    assert_eq!(mapping_status(&book), CoverageStatus::PresentButUnsupported);
    assert_eq!(book.xml_maps[0].maps[0].id, None);
    assert_eq!(book.xml_maps[0].maps[0].attributes["ID"], "bad");
    assert_eq!(book.xml_maps[0].maps[0].auto_fit, None);
    let cell = &book.sheets[0].xml_cell_bindings[0];
    assert_eq!(cell.reference.as_deref(), Some("A1:B2"));
    assert_eq!(cell.range, None);
    assert!(cell.mapping.is_none());
    assert_eq!(cell.properties[0].children.len(), 2);
    assert!(book.sheets[0].diagnostics.iter().any(|diagnostic| {
        diagnostic
            .message
            .contains("no unique saved workbook map ID")
    }));
    assert!(book.sheets[0].cells.is_empty());
}

#[test]
fn duplicate_map_id_and_schema_id_do_not_imply_unique_associations() {
    let book = extract_bytes(
        package(&format!("{MAP}{MAP}<Schema ID=\"s\"/>"), SINGLE, COLUMN),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(book.xml_maps[0].maps.len(), 2);
    assert_eq!(book.xml_maps[0].schemas.len(), 2);
    assert_eq!(mapping_status(&book), CoverageStatus::PresentButUnsupported);
    assert!(book.sheets[0].diagnostics.iter().any(|diagnostic| {
        diagnostic
            .message
            .contains("no unique saved workbook map ID")
    }));
}

#[test]
fn xml_map_compatibility_selection_preserves_fallback_as_raw_source() {
    let selected = format!(
        r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:s="{NS}"><mc:Choice Requires="s">{MAP}</mc:Choice><mc:Fallback>{}</mc:Fallback></mc:AlternateContent>"#,
        MAP.replace("Saved", "Fallback")
    );
    let book = extract_bytes(package(&selected, SINGLE, COLUMN), &Limits::default()).unwrap();
    assert_eq!(book.xml_maps[0].maps.len(), 1);
    assert_eq!(book.xml_maps[0].maps[0].name.as_deref(), Some("Saved"));
    assert_eq!(mapping_status(&book), CoverageStatus::PresentButUnsupported);
    let serialized = serde_json::to_string(&book.extension_content).unwrap();
    assert!(serialized.contains("Fallback"));
}

#[test]
fn external_xml_mapping_relationships_are_retained_without_opening_targets() {
    let bytes = custom_package(
        MAP,
        SINGLE,
        COLUMN,
        &format!(
            r#"<Relationship Id="m" Type="{REL}/xmlMaps" Target="https://invalid.example/maps.xml" TargetMode="External"/>"#
        ),
        &format!(
            r#"<Relationship Id="single" Type="{REL}/tableSingleCells" Target="https://invalid.example/single.xml" TargetMode="External"/>"#
        ),
        "",
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(mapping_status(&book), CoverageStatus::PresentButUnsupported);
    assert!(book.xml_maps.is_empty());
    assert!(book.sheets[0].xml_cell_bindings.is_empty());
    assert_eq!(book.external_references.len(), 2);
}

#[test]
fn table_bindings_follow_explicit_saved_relationships_and_duplicate_parts_are_partial() {
    let bytes = custom_package(
        MAP,
        SINGLE,
        COLUMN,
        &format!(r#"<Relationship Id="m" Type="{REL}/xmlMaps" Target="maps.xml"/>"#),
        &format!(r#"<Relationship Id="table" Type="{REL}/table" Target="../table.xml"/>"#),
        r#"<tableParts><tablePart/><tablePart r:id="missing"/><tablePart r:id="table"/><tablePart r:id="table"/></tableParts>"#,
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(book.sheets[0].xml_table_bindings.len(), 1);
    assert_eq!(mapping_status(&book), CoverageStatus::PresentButUnsupported);
}

#[test]
fn orphan_xml_column_bindings_have_presence_without_a_guessed_worksheet() {
    let bytes = change_parts(
        package(MAP, SINGLE, COLUMN),
        vec![(
            "xl/worksheets/s.xml",
            format!(r#"<worksheet xmlns="{NS}" xmlns:r="{REL}"><sheetData/></worksheet>"#),
        )],
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    assert!(book.sheets[0].xml_table_bindings.is_empty());
    assert_eq!(book.sheets[0].xml_cell_bindings.len(), 1);
    assert_eq!(mapping_status(&book), CoverageStatus::PresentButUnsupported);
    assert!(
        book.coverage
            .iter()
            .find(|item| item.feature == "xml_mappings")
            .unwrap()
            .parts
            .contains(&"xl/table.xml".to_owned())
    );
}

#[test]
fn an_unresolved_ordinary_table_does_not_invent_xml_mapping_presence() {
    let bytes = change_parts(
        custom_package(
            "",
            "",
            r#"<tableColumn id="1" name="A"/>"#,
            "",
            "",
            r#"<tableParts><tablePart r:id="missing"/></tableParts>"#,
        ),
        vec![
            ("xl/maps.xml", "<ordinary/>".to_owned()),
            ("xl/single.xml", "<ordinary/>".to_owned()),
        ],
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    assert!(book.xml_maps.is_empty());
    assert!(book.sheets[0].xml_table_bindings.is_empty());
    assert_eq!(mapping_status(&book), CoverageStatus::NotPresent);
}

#[test]
fn worksheet_compatibility_selection_keeps_xml_mapping_coverage_partial() {
    let bytes = change_parts(
        package(MAP, SINGLE, COLUMN),
        vec![(
            "xl/worksheets/s.xml",
            format!(
                r#"<worksheet xmlns="{NS}" xmlns:s="{NS}" xmlns:r="{REL}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><sheetData/><mc:AlternateContent><mc:Choice Requires="s"><tableParts><tablePart r:id="table"/></tableParts></mc:Choice><mc:Fallback><tableParts><tablePart r:id="unselected"/></tableParts></mc:Fallback></mc:AlternateContent></worksheet>"#
            ),
        )],
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(book.sheets[0].xml_table_bindings.len(), 1);
    assert_eq!(mapping_status(&book), CoverageStatus::PresentButUnsupported);
}

#[test]
fn invalid_table_ranges_and_reused_source_parts_preserve_only_saved_associations() {
    let sheet = format!(r#"<worksheet xmlns="{NS}"><sheetData/></worksheet>"#);
    let bytes = change_parts(
        package(MAP, SINGLE, COLUMN),
        vec![
            (
                "xl/workbook.xml",
                format!(
                    r#"<workbook xmlns="{NS}" xmlns:r="{REL}"><sheets><sheet name="First" sheetId="1" r:id="s"/><sheet name="Second" sheetId="2" r:id="s2"/></sheets></workbook>"#
                ),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="s" Type="{REL}/worksheet" Target="worksheets/s.xml"/><Relationship Id="s2" Type="{REL}/worksheet" Target="worksheets/s2.xml"/><Relationship Id="m" Type="{REL}/xmlMaps" Target="maps.xml"/></Relationships>"#
                ),
            ),
            ("xl/worksheets/s2.xml", sheet),
            (
                "xl/worksheets/_rels/s2.xml.rels",
                format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="single2" Type="{REL}/tableSingleCells" Target="../single.xml"/></Relationships>"#
                ),
            ),
            (
                "xl/table.xml",
                format!(
                    r#"<table xmlns="{NS}" id="33" name="SavedTable" ref="invalid"><tableColumns>{COLUMN}</tableColumns></table>"#
                ),
            ),
        ],
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(mapping_status(&book), CoverageStatus::PresentButUnsupported);
    assert_eq!(
        book.sheets[0].xml_table_bindings[0]
            .table_reference
            .as_deref(),
        Some("invalid")
    );
    assert_eq!(book.sheets[0].xml_table_bindings[0].table_range, None);
    for sheet in &book.sheets {
        assert_eq!(sheet.xml_cell_bindings.len(), 1);
        assert!(sheet.cells.is_empty());
        assert!(
            sheet
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("worksheet owner"))
        );
    }
}

#[test]
fn xml_mapping_schema_evidence_obeys_shared_limits_and_dtd_rejection() {
    let bytes = package(MAP, SINGLE, COLUMN);
    let limits = Limits {
        max_metadata_items: 4,
        ..Limits::default()
    };
    assert!(
        extract_bytes(bytes, &limits)
            .unwrap_err()
            .to_string()
            .contains("metadata items")
    );
    let dtd = package(&format!("{MAP}<!DOCTYPE Schema>"), SINGLE, COLUMN);
    assert!(extract_bytes(dtd, &Limits::default()).is_err());
}

/// Emits only parsed stored XML-map evidence for comparison by an independent
/// stdlib XML reader. Genuine source files are pinned by the corpus ledger.
#[test]
#[ignore = "requires pinned original POI XML map corpus and writes independent-comparison evidence"]
fn original_xml_mapping_projections() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let corpus = root.join("data/all-spreadsheets-20261019/xlsx/poi");
    let output = root.join("data/remaining-coverage-20261019/vendor/original-projections");
    std::fs::create_dir_all(&output).unwrap();
    for name in [
        "CustomXMLMappings.xlsx",
        "CustomXmlMappings-inverse-order.xlsx",
        "CustomXMLMappings-complex-type.xlsx",
        "CustomXMLMapping-singleattributenamespace.xlsx",
        "55850.xlsx",
        "55864.xlsx",
        "55923.xlsx",
        "55924.xlsx",
        "55926.xlsx",
        "55927.xlsx",
        "56169.xlsx",
        "56730.xlsx",
        "57890.xlsx",
        "59026.xlsx",
        "61281.xlsx",
        "xxe_in_schema.xlsx",
    ] {
        let book = extract_path(&corpus.join(name), &Limits::default()).unwrap();
        assert!(!book.xml_maps.is_empty(), "{name}");
        let sheets: Vec<_> = book
            .sheets
            .iter()
            .map(|sheet| {
                serde_json::json!({
                    "part": sheet.part, "xml_cell_bindings": sheet.xml_cell_bindings,
                    "xml_table_bindings": sheet.xml_table_bindings,
                })
            })
            .collect();
        let value = serde_json::json!({ "source": book.source, "xml_maps": book.xml_maps, "sheets": sheets,
            "coverage": book.coverage.iter().filter(|item| item.feature == "xml_mappings").collect::<Vec<_>>() });
        std::fs::write(
            output.join(format!("{name}.json")),
            serde_json::to_vec_pretty(&value).unwrap(),
        )
        .unwrap();
    }
}
