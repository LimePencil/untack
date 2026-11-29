use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};
use untack_core::{
    extract::extract_bytes,
    limits::Limits,
    query::{InspectRequest, QueryOptions, inspect},
};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PKG: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

fn package(fields: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in [
        ("[Content_Types].xml", r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#.to_owned()),
        ("_rels/.rels", format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="root" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#)),
        ("xl/workbook.xml", format!(r#"<workbook xmlns="{NS}" xmlns:r="{REL}"><sheets/><pivotCaches><pivotCache cacheId="7" r:id="cache"/></pivotCaches></workbook>"#)),
        ("xl/_rels/workbook.xml.rels", format!(r#"<Relationships xmlns="{PKG}"><Relationship Id="cache" Type="{REL}/pivotCacheDefinition" Target="pivotCache/pivotCacheDefinition1.xml"/></Relationships>"#)),
        ("xl/pivotCache/pivotCacheDefinition1.xml", format!(r#"<pivotCacheDefinition xmlns="{NS}"><cacheFields>{fields}</cacheFields></pivotCacheDefinition>"#)),
    ] {
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn cache_field_projections_decode_once_and_preserve_original_attributes() {
    let bytes = package(
        r#"<cacheField name="년수_x000A_기준" caption="_x005F_x0041_" formula="_xD83D__xDE00_+1" propertyName="_x0000_"/><cacheField name=""/><cacheField/><cacheField name="plain"/>"#,
    );
    let book = extract_bytes(bytes.clone(), &Limits::default()).unwrap();
    assert_eq!(
        book.source.sha256.as_str(),
        hex::encode(Sha256::digest(&bytes))
    );
    let fields = &book.pivot_caches[0].fields;
    let field = &fields[0];
    assert_eq!(field.name.as_deref(), Some("년수_x000A_기준"));
    assert_eq!(field.caption.as_deref(), Some("_x005F_x0041_"));
    assert_eq!(field.formula.as_deref(), Some("_xD83D__xDE00_+1"));
    assert_eq!(field.attributes["propertyName"], "_x0000_");
    for (key, expected) in [
        ("name", "년수\n기준"),
        ("caption", "_x0041_"),
        ("formula", "😀+1"),
        ("propertyName", "\0"),
    ] {
        assert_eq!(field.decoded_attributes[key], expected);
    }
    assert_eq!(fields[1].name.as_deref(), Some(""));
    assert_eq!(fields[2].name, None);
    assert!(!fields[2].attributes.contains_key("name"));
    for field in &fields[1..] {
        assert!(field.decoded_attributes.is_empty());
        assert!(
            serde_json::to_value(field)
                .unwrap()
                .get("decoded_attributes")
                .is_none()
        );
    }
    assert!(
        !book
            .diagnostics
            .iter()
            .any(|d| d.code == "unsupported_ooxml_text_escapes")
    );
    assert_eq!(
        book.coverage
            .iter()
            .find(|entry| entry.feature == "ooxml_text_escapes")
            .unwrap()
            .status,
        untack_core::model::CoverageStatus::Extracted
    );
    // Older serialized models without the additive projection still load.
    let mut old = serde_json::to_value(field).unwrap();
    old.as_object_mut().unwrap().remove("decoded_attributes");
    let old: untack_core::model::PivotCacheField = serde_json::from_value(old).unwrap();
    assert!(old.decoded_attributes.is_empty());
}

#[test]
fn unresolved_and_unselected_pivot_escapes_keep_the_diagnostic() {
    let cases = [
        r#"<cacheField name="_x0041__xD800_"/>"#,
        r#"<cacheField name="_xDC00_"/>"#,
        r#"<cacheField name="_X0041_"/>"#,
        r#"<cacheField name="_x0041_" unknown="_x0042_"/>"#,
        r#"<cacheField xmlns:e="urn:foreign" name="_x0041_" e:name="_x0042_"/>"#,
        r#"<cacheField name="_x0041_"><sharedItems><s v="_x0042_"/></sharedItems></cacheField>"#,
        r#"<cacheField name="_x0041_">_x0042_</cacheField>"#,
        r#"<cacheField name="_x0041_">_x00<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:e="urn:foreign"><mc:Choice Requires="e"/><mc:Fallback>42_</mc:Fallback></mc:AlternateContent></cacheField>"#,
        r#"<cacheField name="_x0041_"><cacheField name="_x0042_"/></cacheField>"#,
        r#"<e:cacheField xmlns:e="urn:foreign" name="_x0041_"/>"#,
        r#"<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:e="urn:foreign"><mc:Choice Requires="e"><cacheField name="_x0042_"/></mc:Choice><mc:Fallback><cacheField name="_x0041_"/></mc:Fallback></mc:AlternateContent>"#,
    ];
    for fields in cases {
        let book = extract_bytes(package(fields), &Limits::default()).unwrap();
        assert!(
            book.diagnostics
                .iter()
                .any(|d| d.code == "unsupported_ooxml_text_escapes"),
            "{fields}"
        );
    }
    let book = extract_bytes(package(cases[0]), &Limits::default()).unwrap();
    assert_eq!(
        book.pivot_caches[0].fields[0].decoded_attributes["name"],
        "A_xD800_"
    );
    for literal in ["_xZZZZ_", "_x004", "_X0041_", "_xD800_"] {
        let book = extract_bytes(
            package(&format!(r#"<cacheField name="{literal}"/>"#)),
            &Limits::default(),
        )
        .unwrap();
        assert!(book.pivot_caches[0].fields[0].decoded_attributes.is_empty());
        assert_eq!(
            book.pivot_caches[0].fields[0].name.as_deref(),
            Some(literal)
        );
    }
}

#[test]
fn decoded_pivot_fields_survive_bounded_metadata_pagination_without_model_changes() {
    let book = extract_bytes(
        package(r#"<cacheField name="_x0041_"/><cacheField name="_x0042_"/>"#),
        &Limits::default(),
    )
    .unwrap();
    let before = serde_json::to_value(&book).unwrap();
    let mut request = InspectRequest {
        options: QueryOptions {
            page_size: 1,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut fields = Vec::new();
    loop {
        let page = inspect(&book, &request, &Limits::default()).unwrap();
        let value = serde_json::to_value(&page).unwrap();
        for item in value["items"].as_array().unwrap() {
            if item["kind"] == "pivot_cache_field" {
                fields.push(item.clone());
            }
        }
        request.options.continuation = page.continuation;
        if request.options.continuation.is_none() {
            break;
        }
    }
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0]["data"]["decoded_attributes"]["name"], "A");
    assert_eq!(fields[1]["data"]["decoded_attributes"]["name"], "B");
    assert_eq!(serde_json::to_value(&book).unwrap(), before);
}
