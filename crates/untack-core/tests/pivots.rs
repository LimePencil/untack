use sha2::{Digest, Sha256};
use std::{io::Cursor, io::Write, path::PathBuf};
use untack_core::{
    extract::{extract_bytes, extract_path},
    limits::Limits,
    model::{CoverageStatus, PivotValue, PivotValueKind},
};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn package(source: &str, records: &str, axis_index: &str) -> Vec<u8> {
    let parts = vec![
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/pivotTables/pivotTable1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.pivotTable+xml"/><Override PartName="/xl/pivotCache/pivotCacheDefinition1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheDefinition+xml"/><Override PartName="/xl/pivotCache/pivotCacheRecords1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheRecords+xml"/></Types>"#.to_owned(),
        ),
        ("_rels/.rels", format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="root" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#)),
        ("xl/workbook.xml", format!(r#"<workbook xmlns="{NS}" xmlns:r="{REL}"><sheets><sheet name="Report" sheetId="1" r:id="sheet"/></sheets><pivotCaches><pivotCache cacheId="7" r:id="cache"/></pivotCaches></workbook>"#)),
        ("xl/_rels/workbook.xml.rels", format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="sheet" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="cache" Type="{REL}/pivotCacheDefinition" Target="pivotCache/pivotCacheDefinition1.xml"/></Relationships>"#)),
        ("xl/worksheets/sheet1.xml", format!(r#"<worksheet xmlns="{NS}" xmlns:r="{REL}"><sheetData/></worksheet>"#)),
        ("xl/worksheets/_rels/sheet1.xml.rels", format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="pivot" Type="{REL}/pivotTable" Target="../pivotTables/pivotTable1.xml"/></Relationships>"#)),
        ("xl/pivotTables/pivotTable1.xml", format!(r#"<pivotTableDefinition xmlns="{NS}" name="SavedPivot" cacheId="7" dataCaption="Values" compact="0"><location ref="B4:D8" firstHeaderRow="0" firstDataRow="1" firstDataCol="1"/><pivotFields count="2"><pivotField axis="axisRow"><items count="2"><item x="0"/><item t="default" h="1"/></items></pivotField><pivotField dataField="1"/></pivotFields><rowFields count="1"><field x="0"/></rowFields><colFields count="1"><field x="-2"/></colFields><rowItems count="2"><i><x v="{axis_index}"/></i><i t="grand"><x/></i></rowItems><pageFields count="1"><pageField fld="0" item="1" hier="-1"/></pageFields><dataFields count="1"><dataField name="Average" fld="1" subtotal="average" showDataAs="normal" baseField="-1" baseItem="0" numFmtId="2"/></dataFields><pivotTableStyleInfo name="PivotStyleLight1" showRowHeaders="1"/><filters count="1"><filter fld="0" type="captionEqual" stringValue1="Alpha"/></filters></pivotTableDefinition>"#)),
        ("xl/pivotCache/pivotCacheDefinition1.xml", format!(r#"<pivotCacheDefinition xmlns="{NS}" xmlns:r="{REL}" r:id="records" recordCount="4294967295" refreshOnLoad="1"><cacheSource type="worksheet">{source}</cacheSource><cacheFields count="2"><cacheField name="Category"><sharedItems count="3"><s v="Alpha"/><s v=""/><s/></sharedItems><fieldGroup base="0"><rangePr groupBy="months"/></fieldGroup></cacheField><cacheField name="Amount" numFmtId="2" formula="1+1"><sharedItems containsNumber="1"/></cacheField></cacheFields></pivotCacheDefinition>"#)),
        ("xl/pivotCache/_rels/pivotCacheDefinition1.xml.rels", format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="records" Type="{REL}/pivotCacheRecords" Target="pivotCacheRecords1.xml"/><Relationship Id="external" Type="{REL}/externalLinkPath" Target="https://example.invalid/source.xlsx" TargetMode="External"/></Relationships>"#)),
        ("xl/pivotCache/pivotCacheRecords1.xml",format!(r#"<pivotCacheRecords xmlns="{NS}" count="4294967295">{records}</pivotCacheRecords>"#)),
    ];
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in parts {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn stored_pivots_preserve_identity_layout_cache_indices_and_lexical_values() {
    let bytes = package(
        r#"<worksheetSource sheet="Source" ref="A1:B4" r:id="external"/>"#,
        r##"<r><x v="0"/><n v="12.50"/></r><r><x v="1"/><b v="false"/></r><r><s v=""/><d v="2026-10-19T12:00:00"/><e v="#N/A"/><m/><n v="NaN"/><b v="bad"/></r>"##,
        "1",
    );
    let workbook = extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(workbook.pivot_caches.len(), 1);
    let cache = &workbook.pivot_caches[0];
    assert_eq!(cache.cache_id, 7);
    assert_eq!(cache.declared_record_count, Some(u32::MAX));
    let source = cache.source.as_ref().unwrap().worksheet.as_ref().unwrap();
    assert_eq!(source.sheet.as_deref(), Some("Source"));
    assert_eq!(source.range, Some("A1:B4".parse().unwrap()));
    assert_eq!(source.relationship_id.as_deref(), Some("external"));
    assert!(
        cache
            .relationships
            .iter()
            .any(|rel| rel.external && rel.target == "https://example.invalid/source.xlsx")
    );
    assert_eq!(cache.fields[0].name.as_deref(), Some("Category"));
    let shared = &cache.fields[0].shared_items.as_ref().unwrap().items;
    assert_eq!(shared[0].raw_value.as_deref(), Some("Alpha"));
    assert_eq!(shared[1].raw_value.as_deref(), Some(""));
    assert_eq!(shared[2].raw_value, None);
    assert_eq!(cache.fields[0].metadata[0].element, "fieldGroup");
    assert_eq!(cache.fields[1].formula.as_deref(), Some("1+1"));
    let records = cache.records.as_ref().unwrap();
    assert_eq!(records.declared_count, Some(u32::MAX));
    assert_eq!(records.rows.len(), 3);
    assert_eq!(records.rows[0][0].shared_index, Some(0));
    assert_eq!(records.rows[0][1].numeric_value, Some(12.5));
    assert_eq!(records.rows[0][1].raw_value.as_deref(), Some("12.50"));
    assert_eq!(records.rows[1][1].boolean_value, Some(false));
    assert_eq!(records.rows[2][1].kind, PivotValueKind::DateTime);
    assert_eq!(records.rows[2][2].kind, PivotValueKind::Error);
    assert_eq!(records.rows[2][3].kind, PivotValueKind::Missing);
    assert_eq!(records.rows[2][4].numeric_value, None);
    assert_eq!(records.rows[2][4].raw_value.as_deref(), Some("NaN"));
    assert_eq!(records.rows[2][5].boolean_value, None);
    let table = &workbook.sheets[0].pivot_tables[0];
    assert_eq!(table.name.as_deref(), Some("SavedPivot"));
    assert_eq!(table.cache_id, Some(7));
    assert_eq!(
        table.location.as_ref().unwrap().range,
        Some("B4:D8".parse().unwrap())
    );
    assert_eq!(table.row_fields, [0]);
    assert_eq!(table.column_fields, [-2]);
    assert_eq!(
        table.fields[0].items[1].item_type.as_deref(),
        Some("default")
    );
    assert_eq!(table.fields[0].items[1].hidden, Some(true));
    assert_eq!(table.row_items[0].item_indices, [Some(1)]);
    assert_eq!(table.row_items[1].item_indices, [None]);
    assert_eq!(table.page_fields[0].hierarchy, Some(-1));
    assert_eq!(table.data_fields[0].subtotal.as_deref(), Some("average"));
    assert_eq!(table.data_fields[0].base_field, Some(-1));
    assert_eq!(table.metadata[0].element, "filters");
    assert_eq!(
        workbook
            .coverage
            .iter()
            .find(|entry| entry.feature == "pivot_structures")
            .unwrap()
            .status,
        CoverageStatus::Extracted
    );
    assert_eq!(
        workbook
            .coverage
            .iter()
            .find(|entry| entry.feature == "pivot_tables")
            .unwrap()
            .status,
        CoverageStatus::PresentButUnsupported
    );
}

#[test]
fn pivot_axis_accepts_signed_zero_without_defaulting_omitted_indices() {
    for lexical in ["0", "-0", "&#x9; -000 &#xA;", "+000"] {
        let workbook = extract_bytes(
            package(r#"<worksheetSource name="Source"/>"#, "", lexical),
            &Limits::default(),
        )
        .unwrap();
        let rows = &workbook.sheets[0].pivot_tables[0].row_items;
        assert_eq!(rows[0].item_indices, [Some(0)], "{lexical}");
        assert_eq!(rows[1].item_indices, [None]);
    }
    for lexical in ["-", "-+0", "-0 0"] {
        let error = extract_bytes(
            package(r#"<worksheetSource name="Source"/>"#, "", lexical),
            &Limits::default(),
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("malformed package: invalid v: {lexical}")
        );
    }
}

#[test]
fn pivot_cache_indexes_interpret_signed_zero_and_preserve_source_spelling() {
    let workbook = extract_bytes(
        package(
            r#"<worksheetSource name="Source"/>"#,
            r#"<r><x v="-0"/><x v="-1"/><x v="4294967295"/><x v="4294967296"/></r>"#,
            "0",
        ),
        &Limits::default(),
    )
    .unwrap();
    let row = &workbook.pivot_caches[0].records.as_ref().unwrap().rows[0];
    let actual: Vec<_> = row
        .iter()
        .map(|value| (value.raw_value.as_deref(), value.shared_index))
        .collect();
    assert_eq!(
        actual,
        [
            (Some("-0"), Some(0)),
            (Some("-1"), None),
            (Some("4294967295"), Some(u32::MAX)),
            (Some("4294967296"), None),
        ]
    );
}

#[test]
fn pivot_extensions_below_typed_fields_and_collection_wrappers_keep_their_scope() {
    let bytes = package(
        r#"<worksheetSource sheet="Source"><e:source xmlns:e="urn:stored-extension" id="7"/></worksheetSource>"#,
        r#"<r xmlns:e="urn:stored-extension" e:identity="row"><n v="1"/></r>"#,
        "1",
    );
    let mut input = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..input.len() {
        let mut part = input.by_index(index).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut part, &mut text).unwrap();
        if part.name().unwrap().as_ref() == "xl/pivotTables/pivotTable1.xml" {
            text = text.replace("<item x=\"0\"/>",
                r#"<item x="0"><e:item xmlns:e="urn:stored-extension" value="saved"/></item>"#)
                .replace("</pivotFields>", r#"<e:fields xmlns:e="urn:stored-extension"/></pivotFields>"#)
                .replace("<field x=\"0\"/>", r#"<field x="0" xmlns:e="urn:stored-extension" e:identity="axis"/>"#)
                .replace("<x v=\"1\"/>", r#"<x v="1" xmlns:e="urn:stored-extension" e:identity="item"/>"#)
                .replace("numFmtId=\"2\"/></dataFields>", r#"numFmtId="2"><extLst><ext uri="saved"><e:data xmlns:e="urn:stored-extension" baseField="0"/></ext></extLst></dataField></dataFields>"#);
        }
        if part.name().unwrap().as_ref() == "xl/pivotCache/pivotCacheDefinition1.xml" {
            text = text.replace(
                "</cacheFields>",
                r#"<e:cache-fields xmlns:e="urn:stored-extension"/></cacheFields>"#,
            );
        }
        output
            .start_file(
                part.name().unwrap(),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        output.write_all(text.as_bytes()).unwrap();
    }
    let book = extract_bytes(output.finish().unwrap().into_inner(), &Limits::default()).unwrap();
    let cache = &book.pivot_caches[0];
    let records = cache.records.as_ref().unwrap();
    assert_eq!(
        records.row_metadata[&0].attributes["{urn:stored-extension}identity"],
        "row"
    );
    assert!(records.row_metadata[&0].children.is_empty());
    let source = cache.source.as_ref().unwrap();
    assert_eq!(source.metadata[0].element, "worksheetSource");
    assert_eq!(source.metadata[0].children[0].element, "source");
    assert_eq!(cache.metadata[0].element, "cacheFields");
    assert_eq!(cache.metadata[0].children.len(), 1);
    assert_eq!(cache.metadata[0].children[0].element, "cache-fields");
    let table = &book.sheets[0].pivot_tables[0];
    assert_eq!(table.fields[0].items.len(), 2);
    let item_scope = &table.fields[0].metadata[0];
    assert_eq!(item_scope.element, "items");
    assert_eq!(item_scope.children.len(), 1);
    assert_eq!(item_scope.children[0].attributes["x"], "0");
    assert_eq!(item_scope.children[0].children[0].element, "item");
    let fields = table
        .metadata
        .iter()
        .find(|node| node.element == "pivotFields")
        .unwrap();
    assert_eq!(fields.children.len(), 1);
    assert_eq!(fields.children[0].element, "fields");
    let data = table
        .metadata
        .iter()
        .find(|node| node.element == "dataFields")
        .unwrap();
    assert_eq!(data.children[0].attributes["fld"], "1");
    assert_eq!(data.children[0].children[0].element, "extLst");
    assert!(
        table
            .metadata
            .iter()
            .any(|node| node.element == "rowFields")
    );
    assert!(table.metadata.iter().any(|node| node.element == "rowItems"));
}

#[test]
fn pivot_items_share_the_global_metadata_and_text_budgets() {
    let bytes = package(
        r#"<worksheetSource name="NamedSource"/>"#,
        r#"<r><s v="first"/><s v="second"/></r>"#,
        "1",
    );
    let limits = Limits {
        max_metadata_items: 5,
        ..Limits::default()
    };
    let error = extract_bytes(bytes.clone(), &limits)
        .unwrap_err()
        .to_string();
    assert!(error.contains("metadata items"), "{error}");
    let limits = Limits {
        max_decoded_text_bytes: 4,
        ..Limits::default()
    };
    let error = extract_bytes(bytes, &limits).unwrap_err().to_string();
    assert!(error.contains("decoded model text bytes"), "{error}");
}

#[test]
fn cache_record_streaming_preserves_selected_compatibility_order_and_namespaces() {
    let records = format!(
        r#"<r><n v="1"/></r><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice Requires="foreign" xmlns:foreign="urn:not-supported"><r><n v="99"/></r></mc:Choice><mc:Fallback><r><n v="2"/></r></mc:Fallback></mc:AlternateContent><r><n v="3"/><fake:n xmlns:fake="urn:foreign" v="7"/></r>"#
    );
    let workbook = extract_bytes(
        package(r#"<worksheetSource name="A"/>"#, &records, "1"),
        &Limits::default(),
    )
    .unwrap();
    let rows = &workbook.pivot_caches[0].records.as_ref().unwrap().rows;
    assert_eq!(
        rows.iter()
            .map(|row| row[0].numeric_value.unwrap())
            .collect::<Vec<_>>(),
        [1.0, 2.0, 3.0]
    );
    assert_eq!(rows[2][1].kind, PivotValueKind::Unknown);
    assert_eq!(
        rows[2][1].metadata[0].namespace.as_deref(),
        Some("urn:foreign")
    );
}

#[test]
fn strict_spreadsheetml_pivot_parts_and_relationships_are_supported() {
    let bytes = package(
        r#"<worksheetSource ref="A1:B2" sheet="Source"/>"#,
        r#"<r><x v="0"/><n v="1"/></r>"#,
        "1",
    );
    let mut input = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..input.len() {
        let mut part = input.by_index(i).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut part, &mut text).unwrap();
        let text = text
            .replace(NS, "http://purl.oclc.org/ooxml/spreadsheetml/main")
            .replace(
                REL,
                "http://purl.oclc.org/ooxml/officeDocument/relationships",
            );
        zip.start_file(
            part.name().unwrap(),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    let workbook = extract_bytes(zip.finish().unwrap().into_inner(), &Limits::default()).unwrap();
    assert_eq!(workbook.sheets[0].pivot_tables[0].cache_id, Some(7));
    assert_eq!(
        workbook.pivot_caches[0]
            .records
            .as_ref()
            .unwrap()
            .rows
            .len(),
        1
    );
}

#[test]
#[ignore = "requires downloaded genuine XLSX corpus"]
fn genuine_pivots_have_independently_inspected_cache_and_layout() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let workbook = extract_path(
        root.join("data/all-spreadsheets-20261019/xlsx/calamine/pivots.xlsx"),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(workbook.pivot_caches.len(), 2);
    assert_eq!(
        workbook
            .sheets
            .iter()
            .map(|sheet| sheet.pivot_tables.len())
            .sum::<usize>(),
        5
    );
    let cache = workbook
        .pivot_caches
        .iter()
        .find(|cache| cache.cache_id == 65)
        .unwrap();
    assert_eq!(cache.fields.len(), 12);
    assert_eq!(
        cache
            .source
            .as_ref()
            .unwrap()
            .worksheet
            .as_ref()
            .unwrap()
            .reference
            .as_deref(),
        Some("A1:J11")
    );
    assert_eq!(cache.records.as_ref().unwrap().rows.len(), 10);
    let first = workbook
        .sheets
        .iter()
        .flat_map(|sheet| &sheet.pivot_tables)
        .find(|table| table.source_part == "xl/pivotTables/pivotTable1.xml")
        .unwrap();
    assert_eq!(first.data_fields.len(), 4);
    assert_eq!(first.data_fields[1].subtotal.as_deref(), Some("average"));
    assert_eq!(first.page_fields[0].field_index, Some(5));
}

fn values_digest<'a>(values: impl Iterator<Item = &'a PivotValue>) -> (usize, String) {
    let mut digest = Sha256::new();
    let mut count = 0;
    for value in values {
        digest.update(serde_json::to_vec(&(value.kind, &value.raw_value)).unwrap());
        digest.update(b"\n");
        count += 1;
    }
    (count, hex::encode(digest.finalize()))
}

#[test]
#[ignore = "writes a compact extraction projection for independent original XML verification"]
fn genuine_pivot_corpus_projection() {
    use serde_json::json;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let corpus = root.join("data/all-spreadsheets-20261019/xlsx");
    let output = root.join("data/full-features-20261019/pivots/projections");
    std::fs::create_dir_all(&output).unwrap();
    let files = [
        "calamine/pivots.xlsx",
        "poi/54436.xlsx",
        "poi/64450.xlsx",
        "poi/DataTableCities.xlsx",
        "poi/ExcelPivotTableSample.xlsx",
        "poi/LIBRE_OFFICE-116306-0.xlsx",
        "poi/LIBRE_OFFICE-128382-0.xlsx",
        "poi/WithChartSheet.xlsx",
    ];
    for path in files {
        let limits = Limits {
            max_processing_millis: 120_000,
            ..Limits::default()
        };
        let workbook = extract_path(corpus.join(path), &limits).unwrap();
        let mut caches = Vec::new();
        for cache in &workbook.pivot_caches {
            let fields: Vec<_> = cache.fields.iter().map(|field| {
                let shared = field.shared_items.as_ref().map(|shared| {
                    let (count, sha256) = values_digest(shared.items.iter());
                    json!({"attributes": shared.attributes, "declared_count": shared.declared_count, "count": count, "sha256": sha256})
                });
                json!({"index": field.index, "name": field.name, "caption": field.caption, "formula": field.formula,
                    "number_format_id": field.number_format_id, "attributes": field.attributes, "shared_items": shared,
                    "metadata": field.metadata})
            }).collect();
            let records = cache.records.as_ref().map(|records| {
                let (count, sha256) = values_digest(records.rows.iter().flatten());
                json!({"source_part": records.source_part, "relationship_id": records.relationship_id, "attributes": records.attributes,
                    "declared_count": records.declared_count, "row_lengths": records.rows.iter().map(Vec::len).collect::<Vec<_>>(),
                    "value_count": count, "sha256": sha256, "metadata": records.metadata})
            });
            caches.push(json!({"cache_id": cache.cache_id, "relationship_id": cache.relationship_id,
                "source_part": cache.source_part, "attributes": cache.attributes, "registration_attributes": cache.registration_attributes,
                "declared_record_count": cache.declared_record_count, "source": cache.source, "fields": fields,
                "fields_attributes": cache.fields_attributes, "records": records, "relationships": cache.relationships,
                "metadata": cache.metadata}));
        }
        let projection = json!({"path": path, "source_sha256": workbook.source.sha256,
            "caches": caches, "sheets": workbook.sheets.iter().map(|sheet| json!({"id": sheet.id, "part": sheet.part, "tables": sheet.pivot_tables})).collect::<Vec<_>>()});
        std::fs::write(
            output.join(path.replace('/', "__") + ".json"),
            serde_json::to_vec_pretty(&projection).unwrap(),
        )
        .unwrap();
    }
}

#[test]
#[ignore = "requires independent LibreOffice XLS originals and writes native pivot evidence"]
fn genuine_native_pivot_corpus_projection() {
    use serde_json::json;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let corpus = root.join("data/full-features-20261019/corpus/originals/libreoffice-xls");
    let output = root.join("data/full-features-20261019/pivots/native-projections");
    std::fs::create_dir_all(&output).unwrap();
    for path in [
        "pivottable_empty_item.xls",
        "pivot_row_header.xls",
        "pivottable_bool_field_filter.xls",
        "pivottable_number_grouping.xls",
        "pivot-getpivotdata.xls",
        "pivottable_date_field_filter.xls",
    ] {
        let workbook = extract_path(corpus.join(path), &Limits::default()).unwrap();
        assert!(!workbook.binary_pivot_caches.is_empty(), "{path}");
        assert!(
            workbook
                .binary_pivot_caches
                .iter()
                .all(|cache| cache.data.as_ref().is_some_and(|data| data.rows_decoded)),
            "{path}"
        );
        let projection = json!({"path": path, "source_sha256": workbook.source.sha256,
            "caches": workbook.binary_pivot_caches,
            "sheets": workbook.sheets.iter().map(|sheet| json!({"id": sheet.id, "name": sheet.name, "tables": sheet.binary_pivot_tables})).collect::<Vec<_>>()});
        std::fs::write(
            output.join(path.to_owned() + ".json"),
            serde_json::to_vec_pretty(&projection).unwrap(),
        )
        .unwrap();
    }
}

#[test]
#[ignore = "requires genuine Excel95 and routed Cell8 pivot originals"]
fn older_and_cell8_pivot_original_projections() {
    use serde_json::json;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let directory = root.join("data/older-extensions-20261019/pivots");
    let output = directory.join("projections");
    std::fs::create_dir_all(&output).unwrap();
    let mut paths = Vec::new();
    for name in [
        "pivottable_datasource_import_biff5.xls",
        "pivottable_layout_import_biff5.xls",
        "pivottable_grouping_import_biff5.xls",
    ] {
        paths.push(directory.join("originals").join(name));
    }
    let routes: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("data/older-extensions-20261019/corpus/routes/pivots.json"))
            .unwrap(),
    )
    .unwrap();
    for item in routes["inputs"].as_array().unwrap() {
        if item["dialect"].as_str() == Some("Cell8") {
            paths.push(root.join(item["path"].as_str().unwrap()));
        }
    }
    for path in paths {
        let workbook = extract_path(&path, &Limits::default()).unwrap();
        let count = workbook
            .sheets
            .iter()
            .map(|sheet| sheet.binary_pivot_tables.len())
            .sum::<usize>();
        assert!(count > 0, "{}", path.display());
        let projection = json!({"path": path.strip_prefix(&root).unwrap().to_string_lossy(),
            "source_sha256": workbook.source.sha256, "format_version": workbook.format_version,
            "caches": workbook.binary_pivot_caches, "sheets": workbook.sheets.iter().map(|sheet| json!({"id": sheet.id,
                "name": sheet.name, "tables": sheet.binary_pivot_tables})).collect::<Vec<_>>()});
        std::fs::write(
            output.join(path.file_name().unwrap().to_string_lossy().to_string() + ".json"),
            serde_json::to_vec_pretty(&projection).unwrap(),
        )
        .unwrap();
        eprintln!("{}: {count} pivot views", path.display());
    }
}

#[test]
#[ignore = "requires twelve independent OOXML pivot-extension originals"]
fn pivot_extension_original_projections() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let route: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("data/older-extensions-20261019/corpus/routes/pivots.json"))
            .unwrap(),
    )
    .unwrap();
    // This research-only fixture includes a large workbook; preserve normal
    // model/memory limits while allowing its debug-build verification time.
    let research_limits = Limits {
        max_processing_millis: 180_000,
        ..Limits::default()
    };
    let destination = root.join("data/older-extensions-20261019/pivots/extension-projections");
    std::fs::create_dir_all(&destination).unwrap();
    for file in route["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|file| file["kind"] == "zip")
    {
        let relative = file["path"].as_str().unwrap();
        let workbook = extract_path(root.join(relative), &research_limits).unwrap();
        let projection = serde_json::json!({
            "path": relative,
            "source_sha256": workbook.source.sha256.to_string(),
            "tables": workbook.sheets.iter().flat_map(|sheet| &sheet.pivot_tables).collect::<Vec<_>>(),
            "caches": workbook.pivot_caches.iter().map(|cache| serde_json::json!({
                "source_part": cache.source_part,
                "attributes": cache.attributes,
                "metadata": cache.metadata,
                "source": cache.source,
                "fields": cache.fields.iter().map(|field| serde_json::json!({
                    "index": field.index, "attributes": field.attributes, "metadata": field.metadata,
                    "shared_metadata": field.shared_items.iter().flat_map(|pool| &pool.items)
                        .filter(|value| !value.metadata.is_empty()).map(|value| &value.metadata).collect::<Vec<_>>()
                })).collect::<Vec<_>>(),
                "records_metadata": cache.records.as_ref().map(|records| &records.metadata)
            })).collect::<Vec<_>>()
        });
        std::fs::write(
            destination.join(format!("{}.json", file["sha256"].as_str().unwrap())),
            serde_json::to_vec(&projection).unwrap(),
        )
        .unwrap();
        eprintln!("{relative}: pivot extension projection");
    }
}

#[test]
#[ignore = "writes updated pivot projections for independent verification of 34 native originals"]
fn remaining_native_pivot_original_projections() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let directory = root.join("data/remaining-coverage-20261019/pivots");
    let census: serde_json::Value =
        serde_json::from_slice(&std::fs::read(directory.join("source-census.json")).unwrap())
            .unwrap();
    let output = directory.join("projections");
    std::fs::create_dir_all(&output).unwrap();
    let mut complete = 0;
    let mut rows = 0;
    for item in census["files"].as_array().unwrap() {
        let path = item["path"].as_str().unwrap();
        let workbook = extract_path(root.join(path), &Limits::default()).unwrap();
        assert_eq!(
            workbook.source.sha256.to_string(),
            item["sha256"].as_str().unwrap()
        );
        assert_eq!(
            workbook.binary_pivot_caches.len(),
            item["caches"].as_u64().unwrap() as usize
        );
        for cache in &workbook.binary_pivot_caches {
            let data = cache.data.as_ref().unwrap();
            assert!(data.rows_decoded, "{path}: {} remains partial", data.stream);
            complete += 1;
            rows += data.rows.len();
        }
        let projection = serde_json::json!({"path": path, "source_sha256": workbook.source.sha256,
            "format_version": workbook.format_version, "caches": workbook.binary_pivot_caches,
            "sheets": workbook.sheets.iter().map(|s| serde_json::json!({"id":s.id,"name":s.name,"tables":s.binary_pivot_tables})).collect::<Vec<_>>()});
        std::fs::write(
            output.join(format!("{}.json", workbook.source.sha256)),
            serde_json::to_vec(&projection).unwrap(),
        )
        .unwrap();
    }
    assert_eq!(complete, 73);
    assert_eq!(rows, 752);
    eprintln!("34 native originals: {complete} complete caches, {rows} stored rows");
}

#[test]
fn pivot_decorations_are_omitted_from_models_and_extension_trees() {
    for namespace in [
        NS,
        "http://purl.oclc.org/ooxml/spreadsheetml/main",
        "http://schemas.microsoft.com/office/excel/2006/2",
        "http://schemas.openxmlformats.org/spreadsheetml/2006/5/main",
        "http://schemas.openxmlformats.org/spreadsheetml/2006/7/main",
    ] {
        let attrs = r#" b="discard-bold" bc="discard-background" fc="discard-foreground" i="discard-italic" st="discard-strike" un="discard-underline" c="caption" cp="4" f="1" u="1" in="7" xmlns:z="urn:foreign" z:bc="foreign-color""#;
        let data = package(
            r#"<worksheetSource ref="A1:B4" sheet="Source"/>"#,
            &format!(r##"<r><n v="12.50"{attrs}/><s v=""{attrs}/><e v="#N/A"{attrs}/><m/></r>"##),
            "1",
        );
        let mut input = zip::ZipArchive::new(Cursor::new(data)).unwrap();
        let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for index in 0..input.len() {
            let mut part = input.by_index(index).unwrap();
            let mut text = String::new();
            std::io::Read::read_to_string(&mut part, &mut text).unwrap();
            if part.name().unwrap().as_ref() == "xl/pivotTables/pivotTable1.xml" {
                let decoration = [
                    "autoFormatId",
                    "useAutoFormatting",
                    "applyBorderFormats",
                    "applyFontFormats",
                    "applyPatternFormats",
                    "applyAlignmentFormats",
                    "applyWidthHeightFormats",
                    "pageStyle",
                    "pivotTableStyle",
                    "vacatedStyle",
                    "preserveFormatting",
                    "chartFormat",
                ]
                .map(|name| format!(" {name}=\"discard-{name}\""))
                .join("");
                text = text.replace("compact=\"0\"", &format!(r#"compact="0" applyNumberFormats="1" errorCaption="error-caption" missingCaption="missing-caption" grandTotalCaption="total-caption" xmlns:z="urn:foreign" z:pageStyle="foreign-style"{decoration}"#));
                text = text.replace("</pivotTableDefinition>", r#"<formats count="1"><format dxfId="3"><pivotArea ref="A1"/></format></formats><chartFormats><chartFormat chart="0"/></chartFormats><conditionalFormats><conditionalFormat scope="data"/></conditionalFormats><extLst><ext uri="content"><z:content>before<formats><format>discard-nested</format></formats>after<z:formats>foreign-formats</z:formats></z:content></ext></extLst></pivotTableDefinition>"#);
            }
            if part.name().unwrap().as_ref() == "xl/pivotCache/pivotCacheDefinition1.xml" {
                text = text.replace("<s v=\"Alpha\"/>", &format!("<s v=\"Alpha\"{attrs}/>"));
            }
            text = text.replace(NS, namespace);
            output
                .start_file(
                    part.name().unwrap(),
                    zip::write::SimpleFileOptions::default(),
                )
                .unwrap();
            output.write_all(text.as_bytes()).unwrap();
        }
        let data = output.finish().unwrap().into_inner();
        let digest = hex::encode(Sha256::digest(&data));
        let book = extract_bytes(data, &Limits::default()).unwrap();
        assert_eq!(book.source.sha256.to_string(), digest);
        let table = &book.sheets[0].pivot_tables[0];
        assert_eq!(table.attributes["applyNumberFormats"], "1");
        assert_eq!(table.attributes["errorCaption"], "error-caption");
        assert_eq!(table.attributes["{urn:foreign}pageStyle"], "foreign-style");
        assert_eq!(table.data_fields[0].number_format_id, Some(2));
        let cache = &book.pivot_caches[0];
        assert_eq!(cache.fields[1].number_format_id, Some(2));
        let values = &cache.records.as_ref().unwrap().rows[0];
        assert_eq!(values.len(), 4);
        assert_eq!(values[0].numeric_value, Some(12.5));
        assert_eq!(values[1].raw_value.as_deref(), Some(""));
        assert_eq!(values[2].raw_value.as_deref(), Some("#N/A"));
        assert_eq!(values[3].raw_value, None);
        for value in values[..3]
            .iter()
            .chain(cache.fields[0].shared_items.as_ref().unwrap().items[..1].iter())
        {
            for (key, expected) in [
                ("c", "caption"),
                ("cp", "4"),
                ("f", "1"),
                ("u", "1"),
                ("in", "7"),
                ("{urn:foreign}bc", "foreign-color"),
            ] {
                assert_eq!(value.attributes[key], expected);
            }
            for key in ["b", "bc", "fc", "i", "st", "un"] {
                assert!(!value.attributes.contains_key(key));
            }
        }
        let json = serde_json::to_string(&book).unwrap();
        assert!(!json.contains("discard-"));
        assert!(
            json.contains("foreign-formats") && json.contains("before") && json.contains("after")
        );
        assert!(book.sheets[0].cells.is_empty());
    }
}
