use std::io::{Cursor, Read, Write};
use untack_core::{
    extract::extract_bytes,
    limits::Limits,
    model::{CacheFreshness, CoverageStatus, Workbook},
    query::{self, InspectRequest, QueryOptions, ReadRequest},
};

fn workbook_bytes(extra: &str) -> Vec<u8> {
    let fixture = include_bytes!("../../../fixtures/synthetic/cell-semantics.cell");
    let mut archive = zip::ZipArchive::new(Cursor::new(fixture)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let name = part.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        part.read_to_end(&mut bytes).unwrap();
        if name == "xl/workbook.xml" {
            bytes = String::from_utf8(bytes)
                .unwrap()
                .replace("</workbook>", &format!("{extra}</workbook>"))
                .into_bytes();
        }
        output
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        output.write_all(&bytes).unwrap();
    }
    output.finish().unwrap().into_inner()
}

fn extract(extra: &str) -> Workbook {
    extract_bytes(workbook_bytes(extra), &Limits::default()).unwrap()
}

#[test]
fn calculation_attributes_remain_observed_lexical_evidence() {
    let workbook = extract(
        r#"<calcPr calcMode="manual" calcId="00042" fullCalcOnLoad="1" forceFullCalc="true" calcOnSave="0" iterate="false" iterateCount="00100" iterateDelta="1e-7" futureOption="A&amp;B"/>"#,
    );
    let properties = workbook.calculation_properties.as_ref().unwrap();
    assert_eq!(properties.source_part, "xl/workbook.xml");
    assert_eq!(properties.attributes.len(), 9);
    for (name, value) in [
        ("calcMode", "manual"),
        ("calcId", "00042"),
        ("fullCalcOnLoad", "1"),
        ("forceFullCalc", "true"),
        ("calcOnSave", "0"),
        ("iterate", "false"),
        ("iterateCount", "00100"),
        ("iterateDelta", "1e-7"),
        ("futureOption", "A&B"),
    ] {
        assert_eq!(properties.attributes[name], value);
    }
    assert_eq!(
        workbook
            .coverage
            .iter()
            .find(|c| c.feature == "calculation_properties")
            .unwrap()
            .status,
        CoverageStatus::Extracted
    );
    for formula in workbook
        .sheets
        .iter()
        .flat_map(|s| &s.cells)
        .filter_map(|c| c.formula.as_ref())
    {
        assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
    }
    let json = serde_json::to_value(&workbook).unwrap();
    assert_eq!(serde_json::from_value::<Workbook>(json).unwrap(), workbook);
}

#[test]
fn missing_and_empty_properties_do_not_invent_defaults() {
    let absent = extract("");
    assert!(absent.calculation_properties.is_none());
    let json = serde_json::to_value(&absent).unwrap();
    assert!(json.get("calculation_properties").is_none());
    assert!(
        serde_json::from_value::<Workbook>(json)
            .unwrap()
            .calculation_properties
            .is_none()
    );
    let empty = extract("<calcPr/>");
    assert!(empty.calculation_properties.unwrap().attributes.is_empty());
    let lexical = extract(r#"<calcPr calcMode="future" calcId="invalid" iterateDelta="NaN"/>"#);
    assert_eq!(
        lexical.calculation_properties.unwrap().attributes["iterateDelta"],
        "NaN"
    );
}

#[test]
fn calculation_properties_are_in_inspect_and_read_metadata() {
    let workbook = extract(r#"<calcPr calcMode="manual"/>"#);
    let limits = Limits::default();
    let inspect = query::inspect(&workbook, &InspectRequest::default(), &limits).unwrap();
    let read = query::read(
        &workbook,
        &ReadRequest {
            cells_only: false,
            options: QueryOptions::default(),
            sheet: workbook.sheets[0].id.clone(),
            range: "A1:C3".parse().unwrap(),
        },
        &limits,
    )
    .unwrap();
    for response in [inspect, read] {
        let summary = response
            .items
            .iter()
            .find(|item| item.kind == "workbook")
            .unwrap();
        assert_eq!(
            summary.data["calculation_properties"]["attributes"]["calcMode"],
            "manual"
        );
        assert_eq!(
            summary.data["formula_results"],
            "saved_only_freshness_unknown"
        );
    }
}

#[test]
fn unknown_attribute_map_is_recoverable_through_metadata_windows() {
    let attributes: String = (0..40)
        .map(|i| format!(" future{i:02}=\"value{i:02}\""))
        .collect();
    let workbook = extract(&format!("<calcPr{attributes}/>"));
    let mut request = InspectRequest {
        preview_cells: 0,
        options: QueryOptions {
            object_limit: 32,
            ..QueryOptions::default()
        },
    };
    let limits = Limits::default();
    let first = query::inspect(&workbook, &request, &limits).unwrap();
    let first = first.items.iter().find(|i| i.kind == "workbook").unwrap();
    let window = first
        .object_windows
        .iter()
        .find(|w| w.original_path == "/calculation_properties/attributes")
        .unwrap();
    assert_eq!(window.total_entries, 40);
    assert_eq!(window.next_offset, Some(32));
    let mut recovered = first.data["calculation_properties"]["attributes"]
        .as_object()
        .unwrap()
        .clone();
    request
        .options
        .window_offsets
        .insert(window.original_path.clone(), 32);
    request.options.expected_file_hash = Some(workbook.source.sha256.clone());
    let next = query::inspect(&workbook, &request, &limits).unwrap();
    let next = next.items.iter().find(|i| i.kind == "workbook").unwrap();
    recovered.extend(
        next.data["calculation_properties"]["attributes"]
            .as_object()
            .unwrap()
            .clone(),
    );
    assert_eq!(
        serde_json::Value::Object(recovered),
        serde_json::to_value(&workbook.calculation_properties.unwrap().attributes).unwrap()
    );
}

#[test]
fn calculation_properties_are_a_singleton_at_the_workbook_root() {
    let nested = extract(r#"<extLst><ext uri="future"><calcPr calcMode="manual"/></ext></extLst>"#);
    assert!(nested.calculation_properties.is_none());
    assert!(
        extract_bytes(
            workbook_bytes(r#"<calcPr calcMode="manual"/><calcPr calcMode="auto"/>"#),
            &Limits::default()
        )
        .is_err()
    );
}

#[test]
fn calculation_attribute_values_obey_retention_limits() {
    let bytes = workbook_bytes(&format!(
        "<calcPr futureOption=\"{}\"/>",
        "x".repeat(16_384)
    ));
    let limits = Limits {
        max_string_bytes: 8192,
        ..Limits::default()
    };
    assert!(extract_bytes(bytes, &limits).is_err());
}
