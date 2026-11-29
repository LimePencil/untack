//! Shared authored Cell8 table payloads and compound-workbook fixtures.
use std::io::{Cursor, Write};
use untack_core::{extract::extract_bytes, limits::Limits, model::Workbook};

pub(super) fn record(id: u16, bytes: &[u8]) -> Vec<u8> {
    let mut out = id.to_le_bytes().to_vec();
    if bytes.len() >= 0x8000 {
        out.extend(((bytes.len() as u16 & 0x7fff) | 0x8000).to_le_bytes());
        out.extend(((bytes.len() >> 15) as u16).to_le_bytes());
    } else {
        out.extend((bytes.len() as u16).to_le_bytes());
    }
    out.extend(bytes);
    out
}

pub(super) fn string(value: Option<&str>) -> Vec<u8> {
    let Some(value) = value else {
        return u32::MAX.to_le_bytes().to_vec();
    };
    let units: Vec<_> = value.encode_utf16().collect();
    let mut bytes = (units.len() as u32).to_le_bytes().to_vec();
    bytes.extend(units.into_iter().flat_map(u16::to_le_bytes));
    bytes
}

pub(super) fn definition() -> Vec<u8> {
    let mut bytes: Vec<_> = [
        17u32,
        20,
        1,
        7,
        0,
        42,
        1,
        0,
        0,
        15,
        14,
        u32::MAX,
        13,
        u32::MAX,
        u32::MAX,
        0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    for text in [
        Some("표😀"),
        Some("Display"),
        None,
        Some(""),
        Some(""),
        Some(""),
    ] {
        bytes.extend(string(text));
    }
    bytes
}

pub(super) fn column() -> Vec<u8> {
    let mut bytes: Vec<_> = [1u32, 9, u32::MAX, 16, u32::MAX, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    for text in [
        Some("Column"),
        None,
        Some("Total"),
        Some(""),
        Some(""),
        Some(""),
    ] {
        bytes.extend(string(text));
    }
    // Unknown flag bits and truncated formula bytes remain explicit evidence.
    bytes.extend([0x83, 0xde, 0xad, 0xbe, 0xef]);
    bytes
}

pub(super) fn style() -> Vec<u8> {
    [4u16.to_le_bytes().to_vec(), string(Some("Style 1"))].concat()
}

pub(super) fn workbook(version: u16, global: &[Vec<u8>], sheet: &[Vec<u8>]) -> Vec<u8> {
    workbook_sheets(version, global, &[sheet])
}

pub(super) fn workbook_sheets(version: u16, global: &[Vec<u8>], sheets: &[&[Vec<u8>]]) -> Vec<u8> {
    let names: Vec<_> = (0..sheets.len())
        .map(|index| char::from(b'S' + index as u8).to_string())
        .collect();
    workbook_named_sheets(version, global, sheets, &names)
}

pub(super) fn workbook_named_sheets(
    version: u16,
    global: &[Vec<u8>],
    sheets: &[&[Vec<u8>]],
    names: &[String],
) -> Vec<u8> {
    assert_eq!(sheets.len(), names.len());
    let mut bof = vec![0; 16];
    bof[..2].copy_from_slice(&version.to_le_bytes());
    bof[2] = 5;
    let mut out = record(0x809, &bof);
    out.extend(global.iter().flatten());
    let mut pointers = Vec::new();
    for name in names {
        pointers.push(out.len() + 4);
        let mut bound = vec![0, 0, 0, 0, 0, 0, name.encode_utf16().count() as u8, 0];
        if version == 0x1001 {
            bound.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        } else {
            bound.extend(name.bytes());
        }
        out.extend(record(0x85, &bound));
    }
    out.extend(record(0xa, &[]));
    bof[2] = 0x10;
    for (sheet, pointer) in sheets.iter().zip(pointers) {
        let offset = out.len() as u32;
        out[pointer..pointer + 4].copy_from_slice(&offset.to_le_bytes());
        out.extend(record(0x809, &bof));
        out.extend(sheet.iter().flatten());
        out.extend(record(0xa, &[]));
    }
    let mut container = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    container
        .create_stream("/Workbook")
        .unwrap()
        .write_all(&out)
        .unwrap();
    container.into_inner().into_inner()
}

pub(super) fn parse(bytes: Vec<u8>) -> Workbook {
    extract_bytes(bytes, &Limits::default()).unwrap()
}
