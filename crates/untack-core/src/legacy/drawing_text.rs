//! Saved drawing paragraphs from Cell8 direct-string and BIFF8 continued TXO records.

use super::{
    Budget, comments, diagnostic,
    record::{Record, malformed, read_u16},
};
use crate::{
    limits::Limits,
    model::{DrawingText, Severity, Sheet},
    package::PackageError,
};

pub(super) const BIFF8_UNRESOLVED: &str = "legacy_biff8_drawing_text_unresolved";

#[derive(Clone, Copy)]
pub(super) struct TextLocation {
    pub txo_offset: usize,
    pub diagnostic_index: usize,
}

pub(super) fn is_textbox_marker(records: &[Record<'_>], index: usize) -> bool {
    let Some(object_index) = index.checked_sub(1) else {
        return false;
    };
    let object = records[object_index];
    let marker = records[index];
    object.id == 0x005d
        && object.data.len() >= 22
        && object.data.starts_with(&[0x15, 0, 18, 0])
        && matches!(marker.id, 0x00ec | 0x003c)
        && marker.data == [0, 0, 0x0d, 0xf0, 0, 0, 0, 0]
        && records.get(index + 1).is_some_and(|next| next.id == 0x01b6)
}

pub(super) fn is_shape_textbox_marker(records: &[Record<'_>], index: usize) -> bool {
    // FtCmo types 2 and 6 denote rectangles and text boxes.
    is_textbox_marker(records, index) && matches!(records[index - 1].data[4..6], [2 | 6, 0])
}

pub(super) fn extract_biff8(
    records: &[Record<'_>],
    index: usize,
    stream_name: &str,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
) -> Result<bool, PackageError> {
    if index == 0 || !is_shape_textbox_marker(records, index - 1) {
        return Ok(false);
    }
    let offset = records[index].offset;
    let (code, severity, message) = match comments::biff8_saved_shape_text(records, index, budget) {
        Ok(text) if text.is_empty() => return Ok(false),
        Ok(text) => {
            sheet
                .drawing_text
                .push(saved_paragraphs(&text, stream_name, budget)?);
            (
                "legacy_drawing_text_source",
                Severity::Info,
                format!(
                    "Drawing text decoded from BIFF8 TXO and continuations at Workbook byte {offset}; geometry and object identity are unresolved"
                ),
            )
        }
        Err(PackageError::MalformedPackage(reason)) => (
            BIFF8_UNRESOLVED,
            Severity::Warning,
            format!("BIFF8 drawing text at Workbook byte {offset} could not be decoded: {reason}"),
        ),
        Err(error) => return Err(error),
    };
    sheet
        .diagnostics
        .push(diagnostic(code, severity, stream_name, message, budget)?);
    Ok(severity == Severity::Info)
}

/// Decode the direct-string Cell8 TXO layout. The caller accounts for aggregate
/// decoded text and records the original stream offset in a diagnostic.
pub(super) fn parse_cell8_txo(
    payload: &[u8],
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<DrawingText, PackageError> {
    let limits = budget.limits;
    Limits::check(
        "legacy drawing record bytes",
        payload.len() as u64,
        limits.max_part_bytes,
    )?;
    // Flags, rotation, two producer-specific bytes, and two formatting counts.
    let format_runs = read_u16(payload, 6)? as usize;
    let paragraph_runs = read_u16(payload, 8)? as usize;
    let units = read_u16(payload, 10)? as usize;
    Limits::check(
        "drawing text code units",
        units as u64,
        limits.max_string_bytes,
    )?;
    // Byte 12 is a string flag byte. Cell8's direct string is always
    // UTF-16LE, including in the genuine records whose flag is zero.
    if payload.get(12).is_none() {
        return Err(malformed("truncated Cell8 TXO string flag"));
    }
    let text_end = 13usize
        .checked_add(
            units
                .checked_mul(2)
                .ok_or_else(|| malformed("Cell8 TXO text length overflow"))?,
        )
        .ok_or_else(|| malformed("Cell8 TXO text length overflow"))?;
    let bytes = payload
        .get(13..text_end)
        .ok_or_else(|| malformed("truncated Cell8 TXO UTF-16 text"))?;
    let formatting_bytes = format_runs
        .checked_add(paragraph_runs)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| malformed("Cell8 TXO formatting length overflow"))?;
    let formatting_end = text_end
        .checked_add(formatting_bytes)
        .ok_or_else(|| malformed("Cell8 TXO formatting length overflow"))?;
    if payload.get(text_end..formatting_end).is_none() {
        return Err(malformed("truncated Cell8 TXO formatting runs"));
    }
    // Some objects carry a formula after their saved text and formatting. Its
    // contents remain unsupported; even its optional presence word must fit.
    if formatting_end < payload.len() && payload.len() - formatting_end < 2 {
        return Err(malformed("truncated Cell8 TXO trailing field"));
    }
    let mut text = String::new();
    for character in char::decode_utf16(
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes([b[0], b[1]])),
    ) {
        text.push(character.map_err(|_| malformed("invalid Cell8 TXO UTF-16 text"))?);
    }
    Limits::check(
        "individual string bytes",
        text.len() as u64,
        limits.max_string_bytes,
    )?;
    Limits::check(
        "decoded model text bytes",
        text.len() as u64,
        limits.max_decoded_text_bytes,
    )?;
    saved_paragraphs(&text, stream_name, budget)
}

fn saved_paragraphs(
    text: &str,
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<DrawingText, PackageError> {
    budget.metadata_item()?;
    budget.text(stream_name)?;
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut paragraphs = Vec::new();
    for paragraph in text.split('\n') {
        budget.metadata_item()?;
        paragraphs.push(paragraph.to_owned());
    }
    Ok(DrawingText {
        hidden: None,
        name: None,
        anchor: None,
        paragraphs,
        source_part: stream_name.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_budget(limits: &Limits) -> Budget<'_> {
        Budget {
            limits,
            started: std::time::Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        }
    }

    fn txo(text: &str) -> Vec<u8> {
        let units = text.encode_utf16().collect::<Vec<_>>();
        let mut bytes = vec![0; 10];
        bytes.extend_from_slice(&(units.len() as u16).to_le_bytes());
        bytes.push(0);
        for unit in units {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn direct_utf16_keeps_paragraphs_and_has_no_invented_anchor() {
        let drawing = parse_cell8_txo(
            &txo("제목\r\n\r\n설명\r끝\n"),
            "Workbook",
            &mut test_budget(&Limits::default()),
        )
        .unwrap();
        assert_eq!(drawing.paragraphs, ["제목", "", "설명", "끝", ""]);
        assert_eq!(drawing.source_part, "Workbook");
        assert!(drawing.name.is_none());
        assert!(drawing.anchor.is_none());
    }

    #[test]
    fn truncated_invalid_and_over_budget_records_are_rejected() {
        let valid = txo("가");
        for end in 0..valid.len() {
            assert!(
                parse_cell8_txo(
                    &valid[..end],
                    "Workbook",
                    &mut test_budget(&Limits::default())
                )
                .is_err()
            );
        }
        let mut runs = valid.clone();
        runs[6..8].copy_from_slice(&1u16.to_le_bytes());
        assert!(parse_cell8_txo(&runs, "Workbook", &mut test_budget(&Limits::default())).is_err());
        let mut invalid = txo("a");
        invalid[13..15].copy_from_slice(&0xd800u16.to_le_bytes());
        assert!(
            parse_cell8_txo(&invalid, "Workbook", &mut test_budget(&Limits::default())).is_err()
        );
        let limits = Limits {
            max_string_bytes: 2,
            ..Limits::default()
        };
        assert!(parse_cell8_txo(&valid, "Workbook", &mut test_budget(&limits)).is_err());
    }

    #[test]
    fn biff8_text_requires_its_shape_marker_and_malformed_text_keeps_other_data() {
        let mut object = [0; 22];
        object[..6].copy_from_slice(&[0x15, 0, 18, 0, 2, 0]);
        let marker = [0, 0, 0x0d, 0xf0, 0, 0, 0, 0];
        let header = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 16, 0, 0, 0, 0, 0];
        let records = [
            Record {
                id: 0x005d,
                offset: 0,
                header_size: 4,
                data: &object,
            },
            Record {
                id: 0x00ec,
                offset: 26,
                header_size: 4,
                data: &marker,
            },
            Record {
                id: 0x01b6,
                offset: 38,
                header_size: 4,
                data: &header,
            },
        ];
        let limits = Limits::default();
        let mut budget = test_budget(&limits);
        let mut sheet = Sheet::new("sheet1", "Drawing", 0, "Workbook");
        extract_biff8(&records[1..], 1, "Workbook", &mut sheet, &mut budget).unwrap();
        assert!(sheet.diagnostics.is_empty());
        extract_biff8(&records, 2, "Workbook", &mut sheet, &mut budget).unwrap();
        assert!(sheet.drawing_text.is_empty());
        assert_eq!(sheet.diagnostics.len(), 1);
        assert_eq!(sheet.diagnostics[0].code, BIFF8_UNRESOLVED);
        assert!(sheet.diagnostics[0].message.contains("byte 38"));
    }

    #[test]
    fn available_genuine_itq_txo_titles_are_preserved() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/legacy-research/public/16e1a8d7fc9724c30461f7b8074c00efdce04e4eba502d669a6b34e9f6a1d82b.cell");
        if !path.is_file() {
            return;
        }
        let bytes = std::fs::read(path).unwrap();
        let limits = Limits::default();
        let stream = crate::legacy::cfb::extract_workbook_stream(&bytes, &limits).unwrap();
        let records =
            super::super::record::frame(&stream.bytes, true, &limits, std::time::Instant::now())
                .unwrap();
        let titles = records
            .iter()
            .filter(|r| r.id == 0x01b6)
            .map(|r| {
                (
                    r.offset,
                    parse_cell8_txo(r.data, &stream.name, &mut test_budget(&limits))
                        .unwrap()
                        .paragraphs,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            titles,
            [
                (14785, vec!["하나기획 광고제작 현황".to_owned()]),
                (19277, vec!["하나기획 광고제작 현황".to_owned()]),
                (57218, vec!["제작비 높음".to_owned()]),
            ]
        );
    }
}
