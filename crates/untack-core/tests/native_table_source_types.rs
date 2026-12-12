//! Authored native table SourceType annotations and their evidence boundaries.
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read};
use untack_core::{
    extract::extract_bytes,
    limits::Limits,
    model::Workbook,
    query::{InspectRequest, QueryOptions, ReadRequest, inspect, read},
};

#[path = "support/native_tables.rs"]
mod support;

use support::{column, definition, parse, record, string, style, workbook};

#[test]
fn native_table_source_labels_preserve_payload_words_and_both_header_widths() {
    for extended in [false, true] {
        for (code, label) in [
            (0u32, Some("range")),
            (1, Some("web_provider_list")),
            (2, Some("xml_mapper")),
            (3, Some("external_data_query")),
            (4, None),
            (0x10000, None),
            (u32::MAX, None),
        ] {
            let mut payload = definition();
            payload[16..20].copy_from_slice(&code.to_le_bytes());
            // Annotation is independent of these counts and any table association.
            payload[24..28].copy_from_slice(&2u32.to_le_bytes());
            payload[28..32].copy_from_slice(&3u32.to_le_bytes());
            if extended {
                let units = u32::from_le_bytes(payload[64..68].try_into().unwrap()) as usize;
                payload.splice(64..68 + units * 2, string(Some(&"x".repeat(20_000))));
            }
            let encoded = record(0xb005, &payload);
            let header_size = if extended { 6 } else { 4 };
            assert_eq!(encoded.len(), payload.len() + header_size);
            let bytes = workbook(0x1001, std::slice::from_ref(&encoded), &[]);
            let model = parse(bytes.clone());
            let item = &model.native_table_records[0];
            assert_eq!(
                item.fields,
                payload[..64]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .copied()
                    .map(u32::from_le_bytes)
                    .collect::<Vec<_>>()
            );
            let named = item.definition_properties.as_ref().unwrap();
            assert_eq!(named.table_type_code, code);
            assert_eq!((named.header_row_count, named.totals_row_count), (2, 3));
            assert_eq!(item.table_id, Some(42));
            assert_eq!(item.range.unwrap().to_string(), "B18:H21");
            assert_eq!(item.source.raw_hex, hex::encode(&encoded));
            assert_eq!(item.source.stream, "Workbook");
            assert_eq!(item.source.record_id, 0xb005);
            assert_eq!(
                model.source.sha256.to_string(),
                hex::encode(Sha256::digest(&bytes))
            );
            let mut stream = Vec::new();
            cfb::CompoundFile::open(Cursor::new(&bytes))
                .unwrap()
                .open_stream("/Workbook")
                .unwrap()
                .read_to_end(&mut stream)
                .unwrap();
            let source_offset = item.source.offset as usize;
            assert_eq!(
                stream[source_offset..source_offset + encoded.len()],
                encoded
            );
            let field_offset = source_offset + header_size + 16;
            assert_eq!(&stream[field_offset..field_offset + 4], &code.to_le_bytes());
            assert!(model.sheets[0].native_table_associations.is_empty());
            let mut serialized = serde_json::to_value(&model).unwrap();
            assert_eq!(
                serialized["native_table_records"][0]["definition_properties"]
                    .get("source_type")
                    .and_then(|v| v.as_str()),
                label
            );
            assert_eq!(
                model,
                serde_json::from_value::<Workbook>(serialized.clone()).unwrap()
            );
            serialized["native_table_records"][0]["definition_properties"]
                .as_object_mut()
                .unwrap()
                .remove("source_type");
            let old: Workbook = serde_json::from_value(serialized.clone()).unwrap();
            assert_eq!(
                old.native_table_records[0]
                    .definition_properties
                    .as_ref()
                    .unwrap()
                    .source_type,
                None
            );
            assert_eq!(old.native_table_records[0].fields[4], code);
            // Deserializing old evidence neither recomputes nor serializes an alias.
            assert_eq!(serde_json::to_value(old).unwrap(), serialized);
        }
    }
}

#[test]
fn source_type_annotations_stay_on_native_global_definitions() {
    let mut payload = definition();
    payload[16..20].copy_from_slice(&3u32.to_le_bytes());
    // Supplement the existing malformed-scope tests with otherwise valid data.
    for version in [0x0600, 0x1001] {
        let model = parse(workbook(version, &[], &[record(0xb005, &payload)]));
        assert!(model.native_table_records.is_empty());
        assert!(model.sheets[0].native_table_records.is_empty());
    }
    let other = parse(workbook(0x0600, &[record(0xb005, &payload)], &[]));
    assert!(other.native_table_records.is_empty());
    let model = parse(workbook(
        0x1001,
        &[
            record(0xb00b, &column()),
            record(0xb00c, &style()),
            record(0xb00d, &[]),
        ],
        &[record(0xb00a, &42u32.to_le_bytes())],
    ));
    for item in model
        .native_table_records
        .iter()
        .chain(&model.sheets[0].native_table_records)
    {
        assert!(item.definition_properties.is_none());
        assert!(!serde_json::to_string(item).unwrap().contains("source_type"));
    }
}

#[test]
fn source_type_labels_are_recoverable_through_bounded_inspect_and_read_windows() {
    let labels = [
        Some("range"),
        Some("web_provider_list"),
        Some("xml_mapper"),
        Some("external_data_query"),
        None,
    ];
    let definitions: Vec<_> = (0..5u32)
        .map(|code| {
            let mut payload = definition();
            payload[16..20].copy_from_slice(&code.to_le_bytes());
            record(0xb005, &payload)
        })
        .collect();
    let model = parse(workbook(0x1001, &definitions, &[]));
    assert!(model.sheets[0].native_table_associations.is_empty());
    for range_read in [false, true] {
        let mut recovered = vec![String::new(); labels.len()];
        for offset in (0..19).step_by(3) {
            let mut options = QueryOptions {
                page_size: 1,
                text_limit: 3,
                text_offset: offset,
                array_limit: 32,
                max_output_bytes: 4096,
                expected_file_hash: Some(model.source.sha256.clone()),
                ..QueryOptions::default()
            };
            let mut records = Vec::new();
            let mut pages = 0;
            loop {
                pages += 1;
                assert!(pages < 100);
                let page = if range_read {
                    read(
                        &model,
                        &ReadRequest {
                            cells_only: false,
                            sheet: "sheet1".into(),
                            range: "Z99".parse().unwrap(),
                            options: options.clone(),
                        },
                        &Limits::default(),
                    )
                    .unwrap()
                } else {
                    inspect(
                        &model,
                        &InspectRequest {
                            preview_cells: 0,
                            options: options.clone(),
                        },
                        &Limits::default(),
                    )
                    .unwrap()
                };
                assert!(page.items.len() <= 1);
                assert!(
                    (serde_json::to_vec(&page).unwrap().len() as u64) < options.max_output_bytes
                );
                records.extend(
                    page.items
                        .into_iter()
                        .filter(|item| item.kind == "native_table_record"),
                );
                let Some(next) = page.continuation else { break };
                assert_ne!(options.continuation.as_ref(), Some(&next));
                options.continuation = Some(next);
            }
            assert_eq!(records.len(), labels.len());
            for (index, (item, label)) in records.iter().zip(labels).enumerate() {
                assert_eq!(item.source.file_hash, model.source.sha256);
                assert!(item.source.sheet_id.is_none() && item.source.range.is_none());
                let properties = &item.data["definition_properties"];
                assert_eq!(properties["table_type_code"], index);
                if let Some(label) = label {
                    let fragment: String = label.chars().skip(offset as usize).take(3).collect();
                    assert_eq!(properties["source_type"], fragment);
                    recovered[index].push_str(&fragment);
                    let window = item
                        .text_windows
                        .iter()
                        .find(|w| w.original_path == "/definition_properties/source_type")
                        .unwrap();
                    assert_eq!(window.total_chars, label.len() as u64);
                } else {
                    assert!(properties.get("source_type").is_none());
                }
            }
        }
        for (got, expected) in recovered.iter().zip(labels) {
            assert_eq!(got, expected.unwrap_or(""));
        }
    }
}

#[test]
fn source_type_labels_add_no_resource_charge_or_content_behavior() {
    use untack_core::{
        content, export,
        package::PackageError,
        query::{FindRequest, find},
    };
    fn minimum_budget(bytes: &[u8], limits: impl Fn(u64) -> Limits) -> u64 {
        let (mut low, mut high) = (0, 4096);
        extract_bytes(bytes.to_vec(), &limits(high)).unwrap();
        while low < high {
            let middle = low + (high - low) / 2;
            match extract_bytes(bytes.to_vec(), &limits(middle)) {
                Ok(_) => high = middle,
                Err(PackageError::Limit(_)) => low = middle + 1,
                Err(error) => panic!("unexpected extraction error: {error}"),
            }
        }
        low
    }
    let mut number = vec![0; 8];
    number.extend(42.0f64.to_le_bytes());
    let number = record(0x203, &number);
    let mut unknown = definition();
    unknown[16..20].copy_from_slice(&4u32.to_le_bytes());
    let control_bytes = workbook(
        0x1001,
        &[record(0xb005, &unknown)],
        std::slice::from_ref(&number),
    );
    let exact_text = minimum_budget(&control_bytes, |value| Limits {
        max_decoded_text_bytes: value,
        ..Limits::default()
    });
    let exact_string = minimum_budget(&control_bytes, |value| Limits {
        max_string_bytes: value,
        ..Limits::default()
    });
    assert!(exact_text > 0 && exact_string > 0);
    // One physical table record and its existing native_tables coverage item.
    let exact_metadata_items = 2;
    let limits = Limits {
        max_metadata_items: exact_metadata_items,
        max_string_bytes: exact_string,
        max_decoded_text_bytes: exact_text,
        ..Limits::default()
    };
    extract_bytes(control_bytes.clone(), &limits).unwrap();
    content::extract_bytes(control_bytes.clone(), &limits).unwrap();
    content::extract_saved_values_bytes(control_bytes.clone(), &limits).unwrap();
    let insufficient_limits = [
        Limits {
            max_metadata_items: exact_metadata_items - 1,
            ..limits.clone()
        },
        Limits {
            max_decoded_text_bytes: exact_text - 1,
            ..limits.clone()
        },
        Limits {
            max_string_bytes: exact_string - 1,
            ..limits.clone()
        },
    ];
    for insufficient in &insufficient_limits {
        assert!(matches!(
            extract_bytes(control_bytes.clone(), insufficient),
            Err(PackageError::Limit(_))
        ));
        assert!(matches!(
            content::extract_bytes(control_bytes.clone(), insufficient),
            Err(PackageError::Limit(_))
        ));
        assert!(matches!(
            content::extract_saved_values_bytes(control_bytes.clone(), insufficient),
            Err(PackageError::Limit(_))
        ));
    }
    for code in 0..4u32 {
        let mut payload = definition();
        payload[16..20].copy_from_slice(&code.to_le_bytes());
        let bytes = workbook(
            0x1001,
            &[record(0xb005, &payload)],
            std::slice::from_ref(&number),
        );
        // The same exact limits as an unknown code suffice for every annotation.
        let model = extract_bytes(bytes.clone(), &limits).unwrap();
        assert!(
            model.native_table_records[0]
                .definition_properties
                .as_ref()
                .unwrap()
                .source_type
                .is_some()
        );
        for insufficient in &insufficient_limits {
            assert!(matches!(
                extract_bytes(bytes.clone(), insufficient),
                Err(PackageError::Limit(_))
            ));
            assert!(matches!(
                content::extract_bytes(bytes.clone(), insufficient),
                Err(PackageError::Limit(_))
            ));
            assert!(matches!(
                content::extract_saved_values_bytes(bytes.clone(), insufficient),
                Err(PackageError::Limit(_))
            ));
        }
        let mut old_json = serde_json::to_value(&model).unwrap();
        old_json["native_table_records"][0]["definition_properties"]
            .as_object_mut()
            .unwrap()
            .remove("source_type");
        let old: Workbook = serde_json::from_value(old_json).unwrap();
        let output_limits = Limits::default();
        let expected = export::markdown(&old, None, &output_limits).unwrap();
        assert!(expected.contains("42"));
        assert_eq!(
            export::markdown(&model, None, &output_limits).unwrap(),
            expected
        );
        assert_eq!(model.sheets[0].cells, old.sheets[0].cells);
        assert_eq!(model.styles, old.styles);
        assert_eq!(
            model.sheets[0].native_table_associations,
            old.sheets[0].native_table_associations
        );
        for compact in [
            content::extract_bytes(bytes.clone(), &limits).unwrap(),
            content::extract_saved_values_bytes(bytes.clone(), &limits).unwrap(),
        ] {
            assert_eq!(
                compact.workbook().native_table_records,
                model.native_table_records
            );
            assert_eq!(
                export::markdown(compact.workbook(), None, &output_limits).unwrap(),
                expected
            );
        }
        let request = FindRequest {
            query: "42".into(),
            sheet: None,
            case_sensitive: false,
            include_formulas: true,
            context_radius: 0,
            options: QueryOptions::default(),
        };
        assert_eq!(
            serde_json::to_value(find(&model, &request, &output_limits).unwrap()).unwrap(),
            serde_json::to_value(find(&old, &request, &output_limits).unwrap()).unwrap()
        );
    }
}
