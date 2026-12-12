//! Authored records exercise physical evidence, not recalculation or cache freshness.
use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};
use untack_core::{
    extract::extract_bytes,
    limits::Limits,
    model::{BinaryRecalculationIdKind, CoverageStatus, Workbook},
    package::PackageError,
    query::{InspectRequest, QueryOptions, ReadRequest, inspect, read},
};

fn record(id: u16, data: &[u8]) -> Vec<u8> {
    [
        id.to_le_bytes().as_slice(),
        &(data.len() as u16).to_le_bytes(),
        data,
    ]
    .concat()
}
fn workbook(version: u16, globals: &[Vec<u8>], sheet: &[Vec<u8>]) -> Vec<u8> {
    let mut bof = vec![0; 16];
    bof[..2].copy_from_slice(&version.to_le_bytes());
    bof[2] = 5;
    let mut stream = record(0x809, &bof);
    stream.extend(globals.iter().flatten());
    let pointer = stream.len() + 4;
    let mut bound = vec![0, 0, 0, 0, 0, 0, 1, 0, b'S'];
    if version == 0x1001 {
        bound.push(0);
    }
    stream.extend(record(0x85, &bound));
    stream.extend(record(0xa, &[]));
    let offset = stream.len() as u32;
    stream[pointer..pointer + 4].copy_from_slice(&offset.to_le_bytes());
    bof[2] = 0x10;
    stream.extend(record(0x809, &bof));
    stream.extend(sheet.iter().flatten());
    stream.extend(record(0xa, &[]));
    let mut cfb = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    cfb.create_stream("/Workbook")
        .unwrap()
        .write_all(&stream)
        .unwrap();
    cfb.into_inner().into_inner()
}
fn biff(value: u32, reserved: u16) -> Vec<u8> {
    record(
        0x1c1,
        &[
            0x1c1u16.to_le_bytes().as_slice(),
            &reserved.to_le_bytes(),
            &value.to_le_bytes(),
        ]
        .concat(),
    )
}
fn parse(bytes: Vec<u8>) -> Workbook {
    extract_bytes(bytes, &Limits::default()).unwrap()
}

#[test]
fn identifiers_preserve_namespaces_unsigned_values_duplicates_and_source_bytes() {
    for version in [0x600, 0x1001] {
        let mut records = [
            record(0xa101, &0u32.to_le_bytes()),
            biff(904, 0xbeef),
            record(0xa101, &1u32.to_le_bytes()),
            record(0xa101, &904u32.to_le_bytes()),
            biff(u32::MAX, 0),
        ];
        if version == 0x1001 {
            // The retained evidence includes the extended physical header too.
            records[0] = [
                0xa101u16.to_le_bytes().as_slice(),
                &0x8004u16.to_le_bytes(),
                &0u16.to_le_bytes(),
                &0u32.to_le_bytes(),
            ]
            .concat();
        }
        let bytes = workbook(version, &records, &[]);
        let hash = hex::encode(Sha256::digest(&bytes));
        let model = parse(bytes);
        assert_eq!(model.source.sha256.as_str(), hash);
        assert!(model.calculation_properties.is_none());
        assert!(model.sheets[0].cells.is_empty());
        assert_eq!(
            model
                .binary_recalculation_ids
                .iter()
                .map(|r| r.identifier)
                .collect::<Vec<_>>(),
            [0, 904, 1, 904, u32::MAX]
        );
        let mut offset = 20;
        for (index, (item, raw)) in model
            .binary_recalculation_ids
            .iter()
            .zip(&records)
            .enumerate()
        {
            assert_eq!(item.source.offset, offset);
            assert_eq!(item.source.raw_hex, hex::encode(raw));
            assert_eq!(item.source.stream, "Workbook");
            assert!(item.source.raw_offset.is_none());
            assert_eq!(
                item.kind,
                if [1, 4].contains(&index) {
                    BinaryRecalculationIdKind::BiffRecalcId
                } else {
                    BinaryRecalculationIdKind::HanCellCalcId
                }
            );
            offset += raw.len() as u64;
        }
        assert_eq!(
            model
                .coverage
                .iter()
                .find(|c| c.feature == "binary_recalculation_ids")
                .unwrap()
                .status,
            CoverageStatus::Extracted
        );
        assert!(
            !model
                .coverage
                .iter()
                .any(|c| c.feature == "legacy_extension_records")
        );
    }
}

#[test]
fn truncated_oversized_and_wrong_embedded_identifiers_are_rejected_only_in_globals() {
    for version in [0x600, 0x1001] {
        for (id, size) in [(0xa101, 4), (0x1c1, 8)] {
            for length in (0..size).chain([size + 1]) {
                let raw = record(id, &vec![0; length]);
                assert!(matches!(
                    extract_bytes(
                        workbook(version, std::slice::from_ref(&raw), &[]),
                        &Limits::default()
                    ),
                    Err(PackageError::MalformedPackage(_))
                ));
                assert!(
                    parse(workbook(version, &[], &[raw]))
                        .binary_recalculation_ids
                        .is_empty()
                );
            }
        }
        assert!(
            extract_bytes(
                workbook(version, &[record(0x1c1, &[0; 8])], &[]),
                &Limits::default()
            )
            .is_err()
        );
    }
}

#[test]
fn identifier_evidence_obeys_metadata_raw_text_and_processing_limits() {
    let records = vec![record(0xa101, &904u32.to_le_bytes()); 100];
    for limits in [
        Limits {
            max_metadata_items: 50,
            ..Limits::default()
        },
        Limits {
            max_decoded_text_bytes: 500,
            ..Limits::default()
        },
        Limits {
            max_processing_millis: 0,
            ..Limits::default()
        },
    ] {
        assert!(matches!(
            extract_bytes(workbook(0x1001, &records, &[]), &limits),
            Err(PackageError::Limit(_))
        ));
    }
    assert!(matches!(
        extract_bytes(
            workbook(0x600, &[biff(904, 0)], &[]),
            &Limits {
                max_string_bytes: 23,
                ..Limits::default()
            }
        ),
        Err(PackageError::Limit(_))
    ));
}

#[test]
fn identifiers_are_bounded_document_metadata_and_absent_in_older_json() {
    let model = parse(workbook(
        0x1001,
        &[record(0xa101, &904u32.to_le_bytes()), biff(123456, 0)],
        &[],
    ));
    let limits = Limits::default();
    let mut request = InspectRequest {
        preview_cells: 0,
        options: QueryOptions {
            page_size: 1,
            text_limit: 3,
            ..QueryOptions::default()
        },
    };
    let mut found = Vec::new();
    loop {
        let response = inspect(&model, &request, &limits).unwrap();
        found.extend(
            response
                .items
                .into_iter()
                .filter(|i| i.kind == "binary_recalculation_id"),
        );
        request.options.continuation = response.continuation;
        if request.options.continuation.is_none() {
            break;
        }
    }
    assert_eq!(found.len(), 2);
    for (i, item) in found.iter().enumerate() {
        assert_eq!(item.data["record_index"], i);
        assert!(item.source.sheet_id.is_none() && item.source.range.is_none());
        assert_eq!(item.source.file_hash, model.source.sha256);
        assert!(
            item.text_windows
                .iter()
                .any(|w| w.original_path == "/source/raw_hex" && w.next_offset == Some(3))
        );
    }
    let response = read(
        &model,
        &ReadRequest {
            cells_only: false,
            options: QueryOptions::default(),
            sheet: "sheet1".into(),
            range: "A1:B2".parse().unwrap(),
        },
        &limits,
    )
    .unwrap();
    assert_eq!(
        response
            .items
            .iter()
            .filter(|i| i.kind == "binary_recalculation_id")
            .count(),
        2
    );
    let summary = response
        .items
        .iter()
        .find(|i| i.kind == "workbook")
        .unwrap();
    assert_eq!(
        summary.data["formula_results"],
        "saved_only_freshness_unknown"
    );
    assert_eq!(summary.data["binary_recalculation_id_count"], 2);
    let empty = parse(workbook(0x600, &[], &[]));
    let mut value = serde_json::to_value(&empty).unwrap();
    assert!(value.get("binary_recalculation_ids").is_none());
    value
        .as_object_mut()
        .unwrap()
        .remove("binary_recalculation_ids");
    assert!(
        serde_json::from_value::<Workbook>(value)
            .unwrap()
            .binary_recalculation_ids
            .is_empty()
    );
}
