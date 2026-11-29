//! Authored OLE property sets exercise public CFB dispatch and metadata bounds.
use std::io::{Cursor, Write};
use untack_core::{extract, limits::Limits, package::PackageError};

fn put32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn wide(value: &str) -> Vec<u8> {
    let units = value.encode_utf16().chain([0]).collect::<Vec<_>>();
    let mut bytes = 31u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for unit in units {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes
}

fn narrow(value: &[u8]) -> Vec<u8> {
    let mut bytes = 30u32.to_le_bytes().to_vec();
    bytes.extend_from_slice(&(value.len() as u32 + 1).to_le_bytes());
    bytes.extend_from_slice(value);
    bytes.push(0);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes
}

fn property_set(properties: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut bytes = vec![0; 56 + properties.len() * 8];
    bytes[..2].copy_from_slice(&[0xfe, 0xff]);
    put32(&mut bytes, 24, 1);
    bytes[28..44].copy_from_slice(&[
        0xe0, 0x85, 0x9f, 0xf2, 0xf9, 0x4f, 0x68, 0x10, 0xab, 0x91, 8, 0, 0x2b, 0x27, 0xb3, 0xd9,
    ]);
    put32(&mut bytes, 44, 48);
    put32(&mut bytes, 52, properties.len() as u32);
    for (i, (id, payload)) in properties.iter().enumerate() {
        let offset = bytes.len() as u32 - 48;
        put32(&mut bytes, 56 + i * 8, *id);
        put32(&mut bytes, 60 + i * 8, offset);
        bytes.extend_from_slice(payload);
    }
    let size = bytes.len() as u32 - 48;
    put32(&mut bytes, 48, size);
    bytes
}

fn input(summary: &[u8], native: bool, path: &str) -> Vec<u8> {
    let mut compound = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    let version: u16 = if native { 0x1001 } else { 0x0600 };
    let mut workbook = vec![9, 8, 16, 0];
    workbook.extend_from_slice(&version.to_le_bytes());
    workbook.extend_from_slice(&[5, 0]);
    workbook.extend_from_slice(&[0; 12]);
    let mut sheet_bof = workbook.clone();
    sheet_bof[6] = 0x10;
    let bound_at = workbook.len() + 4;
    let mut bound = vec![0; 6];
    bound.extend_from_slice(if native {
        &[1, 1, b'S', 0]
    } else {
        &[1, 0, b'S']
    });
    workbook.extend_from_slice(&[0x85, 0]);
    workbook.extend_from_slice(&(bound.len() as u16).to_le_bytes());
    workbook.extend_from_slice(&bound);
    workbook.extend_from_slice(&[10, 0, 0, 0]);
    let sheet_offset = workbook.len() as u32;
    put32(&mut workbook, bound_at, sheet_offset);
    workbook.extend_from_slice(&sheet_bof);
    workbook.extend_from_slice(&[10, 0, 0, 0]);
    compound
        .create_stream("Workbook")
        .unwrap()
        .write_all(&workbook)
        .unwrap();
    if path.contains('/') {
        compound.create_storage("Embedded").unwrap();
    }
    compound
        .create_stream(path)
        .unwrap()
        .write_all(summary)
        .unwrap();
    compound.into_inner().into_inner()
}

const PATH: &str = "\u{5}SummaryInformation";

#[test]
fn native_producer_keeps_application_and_app_version_separate_from_format_version() {
    let summary = property_set(&[
        (18, wide("한컴오피스 😀")),
        (254, wide("8.5.8.1445")),
        (255, wide("8.0.5.0.1")),
    ]);
    let workbook = extract::extract_bytes(input(&summary, true, PATH), &Limits::default()).unwrap();
    let producer = workbook.producer.unwrap();
    assert_eq!(producer.application.as_deref(), Some("한컴오피스 😀"));
    assert_eq!(producer.version.as_deref(), Some("8.5.8.1445"));
    assert_eq!(producer.source_part, PATH);
    assert_eq!(workbook.format_version.as_deref(), Some("Cell8 (0x1001)"));
}

#[test]
fn generic_biff_uses_declared_codepage_without_interpreting_native_property_ids() {
    let summary = property_set(&[
        (18, narrow(b"Caf\xe9")),
        (254, wide("unrelated")),
        (1, vec![2, 0, 0, 0, 0xe4, 4, 0, 0]), // CP1252, after the string.
    ]);
    let workbook =
        extract::extract_bytes(input(&summary, false, PATH), &Limits::default()).unwrap();
    let producer = workbook.producer.unwrap();
    assert_eq!(producer.application.as_deref(), Some("Café"));
    assert_eq!(producer.version, None);
}

#[test]
fn unicode_codepage_strings_use_byte_counts_and_preserve_embedded_nulls() {
    let mut raw = Vec::new();
    for unit in "A\0😀".encode_utf16() {
        raw.extend_from_slice(&unit.to_le_bytes());
    }
    raw.extend_from_slice(&[0, 0]);
    let mut value = vec![30, 0, 0, 0];
    value.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    value.extend_from_slice(&raw);
    value.resize(value.len().next_multiple_of(4), 0);
    let summary = property_set(&[(1, vec![2, 0, 0, 0, 0xb0, 4, 0, 0]), (18, value)]);
    let workbook =
        extract::extract_bytes(input(&summary, false, PATH), &Limits::default()).unwrap();
    assert_eq!(
        workbook.producer.unwrap().application.as_deref(),
        Some("A\0😀")
    );
}

#[test]
fn missing_and_present_empty_producer_strings_stay_distinct() {
    for value in [wide(""), vec![31, 0, 0, 0, 0, 0, 0, 0]] {
        let summary = property_set(&[(18, value)]);
        let workbook =
            extract::extract_bytes(input(&summary, false, PATH), &Limits::default()).unwrap();
        assert_eq!(workbook.producer.unwrap().application.as_deref(), Some(""));
    }
    let summary = property_set(&[(255, wide("8.0.5.0.1"))]);
    let workbook = extract::extract_bytes(input(&summary, true, PATH), &Limits::default()).unwrap();
    assert!(workbook.producer.is_none());
}

#[test]
fn property_lengths_cannot_consume_neighboring_metadata() {
    let mut value = wide("A");
    put32(&mut value, 4, 8);
    let summary = property_set(&[(18, value), (254, wide("8.5"))]);
    let workbook = extract::extract_bytes(input(&summary, true, PATH), &Limits::default()).unwrap();
    let producer = workbook.producer.unwrap();
    assert_eq!(producer.application, None);
    assert_eq!(producer.version.as_deref(), Some("8.5"));
}

#[test]
fn truncated_ambiguous_or_wrong_property_sets_leave_workbook_readable() {
    let valid = property_set(&[(18, wide("App"))]);
    let mut malformed = (0..valid.len())
        .map(|end| valid[..end].to_vec())
        .collect::<Vec<_>>();
    for offset in [0, 24, 28, 44, 48, 52, 60] {
        let mut changed = valid.clone();
        put32(&mut changed, offset, u32::MAX);
        malformed.push(changed);
    }
    malformed.push(property_set(&[(18, wide("First")), (18, wide("Second"))]));
    let mut duplicate_offset = property_set(&[(18, wide("App")), (254, wide("Version"))]);
    let first = duplicate_offset[60..64].to_vec();
    duplicate_offset[68..72].copy_from_slice(&first);
    malformed.push(duplicate_offset);
    malformed.push(property_set(&[(
        18,
        vec![31, 0, 0, 0, 2, 0, 0, 0, 0, 0xd8, 0, 0],
    )]));
    malformed.push(property_set(&[(18, narrow(b"missing codepage"))]));
    for summary in malformed {
        let workbook =
            extract::extract_bytes(input(&summary, true, PATH), &Limits::default()).unwrap();
        assert!(workbook.producer.is_none(), "{summary:?}");
    }
}

#[test]
fn nested_summary_does_not_identify_the_outer_workbook_producer() {
    let summary = property_set(&[(18, wide("Embedded app"))]);
    let workbook = extract::extract_bytes(
        input(&summary, false, "Embedded/\u{5}SummaryInformation"),
        &Limits::default(),
    )
    .unwrap();
    assert!(workbook.producer.is_none());
}

#[test]
fn producer_text_and_property_tables_obey_limits() {
    let summary = property_set(&[(18, wide(&"x".repeat(100)))]);
    for limits in [
        Limits {
            max_string_bytes: 99,
            ..Limits::default()
        },
        Limits {
            max_decoded_text_bytes: 99,
            ..Limits::default()
        },
        Limits {
            max_metadata_items: 0,
            ..Limits::default()
        },
    ] {
        assert!(matches!(
            extract::extract_bytes(input(&summary, true, PATH), &limits),
            Err(PackageError::Limit(_))
        ));
    }
}

#[test]
fn summary_property_entries_have_their_own_allocation_bound() {
    let properties = (100..132).map(|id| (id, vec![0; 4])).collect::<Vec<_>>();
    let summary = property_set(&properties);
    let error = extract::extract_bytes(
        input(&summary, true, PATH),
        &Limits {
            max_metadata_items: 16,
            ..Limits::default()
        },
    )
    .unwrap_err();
    assert!(matches!(error, PackageError::Limit(_)));
    assert!(error.to_string().contains("summary property entries"));
}

#[test]
fn unknown_and_biff_only_codepage_defaults_are_not_guessed() {
    for codepage in [0u16, 32768, 32769, 65535] {
        let mut cp = vec![2, 0, 0, 0];
        cp.extend_from_slice(&codepage.to_le_bytes());
        cp.extend_from_slice(&[0, 0]);
        let summary = property_set(&[(1, cp), (18, narrow(b"App"))]);
        let workbook =
            extract::extract_bytes(input(&summary, false, PATH), &Limits::default()).unwrap();
        assert!(workbook.producer.is_none());
    }
}
