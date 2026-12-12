//! Cell8 and BIFF8 comments linked by NOTE -> OBJ FtCmo identifier -> TXO.
//!
//! Cell8 NOTE, OBJ and TXO records use separate coordinate, object and
//! direct UTF-16 text layouts. Four original comments corroborate their
//! linkage. BIFF8 uses compressed/wide NOTE authors and separate TXO
//! text and formatting CONTINUE chains, as specified by MS-XLS 2.4.329.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    Budget, diagnostic,
    record::{Record, malformed, read_u16, read_u32},
};
use crate::{
    address::CellAddress,
    limits::Limits,
    model::{Comment, Diagnostic, RichText, Severity, UnattachedComment},
    package::PackageError,
};

#[derive(Default)]
pub(super) struct ExtractedComments {
    pub comments: Vec<UnattachedComment>,
    pub consumed_txo_offsets: BTreeSet<usize>,
    pub diagnostics: Vec<Diagnostic>,
    pub observed_notes: usize,
    pub unsupported_notes: usize,
}

struct Note {
    address: CellAddress,
    object_id: u16,
    author: String,
    offset: usize,
}

struct ObjectText {
    offset: usize,
    text: Option<usize>,
    text_count: usize,
}

/// Return comments independently of populated cells. The caller attaches them
/// to stored cells or keeps them in `Sheet.unattached_comments`, and excludes
/// `consumed_txo_offsets` from the ordinary drawing-text path.
pub(super) fn extract(
    records: &[Record<'_>],
    cell8: bool,
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<ExtractedComments, PackageError> {
    let mut result = ExtractedComments::default();
    let mut notes = Vec::new();
    let mut note_ids = BTreeMap::<u16, usize>::new();
    let mut object_ids = BTreeMap::<u16, usize>::new();
    let mut objects = BTreeMap::<u16, ObjectText>::new();
    let mut pending = None;
    let mut nested_depth = 0usize;
    let mut txo_continuations_until = 0usize;
    let mut unidentified_objects = false;
    for (record_index, &record) in records.iter().enumerate() {
        budget.time()?;
        if record_index < txo_continuations_until {
            continue;
        }
        if nested_depth > 0 {
            match record.id {
                0x0809 => nested_depth += 1,
                0x000a => nested_depth -= 1,
                _ => {}
            }
            continue;
        }
        if record.id == 0x0809 {
            nested_depth = 1;
            pending = None;
            continue;
        }
        match record.id {
            0x001c => {
                pending = None;
                result.observed_notes += 1;
                Limits::check(
                    "legacy comments",
                    result.observed_notes as u64,
                    budget.limits.max_cells,
                )?;
                let note = parse_note(record, cell8, budget)?;
                *note_ids.entry(note.object_id).or_default() += 1;
                notes.push(note);
            }
            0x005d => {
                pending = None;
                let b = record.data;
                // Some BIFF8 workbooks retain older opaque OBJ forms. They
                // have no verified FtCmo identity and cannot establish a
                // comment association, but must not prevent cell extraction.
                if !cell8 && !b.starts_with(&[0x15, 0, 18, 0]) {
                    unidentified_objects = true;
                    continue;
                }
                // FtCmo is the leading, fixed-size common object subrecord.
                if b.len() < 22 || read_u16(b, 0)? != 0x0015 || read_u16(b, 2)? != 18 {
                    return Err(malformed("invalid OBJ common object identity"));
                }
                let id = read_u16(b, 6)?;
                *object_ids.entry(id).or_default() += 1;
                if read_u16(b, 4)? == 0x0019 {
                    validate_comment_object(b, cell8, budget)?;
                    Limits::check(
                        "legacy comment objects",
                        objects.len() as u64 + u64::from(!objects.contains_key(&id)),
                        budget.limits.max_cells,
                    )?;
                    objects.entry(id).or_insert(ObjectText {
                        offset: record.offset,
                        text: None,
                        text_count: 0,
                    });
                    pending = Some(id);
                }
            }
            // An exact empty OfficeArtClientTextbox atom carries no new
            // object identity. Native BIFF8 files can store this drawing atom
            // in a CONTINUE as well as an MSODRAWING record. Other drawing
            // data interrupts the pending association.
            0x00ec | 0x003c
                if (record.id == 0x00ec || !cell8)
                    && record.data == [0, 0, 0x0d, 0xf0, 0, 0, 0, 0] => {}
            0x01b6 => {
                if let Some(id) = pending {
                    let object = objects.get_mut(&id).expect("pending comment object exists");
                    object.text_count += 1;
                    object.text = Some(record_index);
                    if !cell8 {
                        // Only the declared TXO text and formatting belong to
                        // it. A later CONTINUE may resume an OfficeArt drawing.
                        // Malformed text remains an error when a unique NOTE
                        // requests decoding; ambiguous/orphan objects stay inert.
                        txo_continuations_until = biff8_txo_end(records, record_index, budget)
                            .unwrap_or(record_index + 1);
                    }
                }
            }
            _ => pending = None,
        }
    }
    for note in notes {
        budget.time()?;
        let object = objects.get(&note.object_id);
        let unique = !unidentified_objects
            && note_ids.get(&note.object_id) == Some(&1)
            && object_ids.get(&note.object_id) == Some(&1);
        let text = object.and_then(|object| object.text);
        if !unique || object.is_none_or(|object| object.text_count != 1) || text.is_none() {
            result.diagnostics.push(diagnostic(
                "legacy_comment_unresolved",
                Severity::Warning,
                stream_name,
                format!(
                    "NOTE at Workbook byte {} for {} has no unique comment OBJ/TXO association (object identifier {})",
                    note.offset, note.address, note.object_id,
                ),
                budget,
            )?);
            continue;
        }
        let object = object.expect("unique comment object checked");
        let text_index = text.expect("comment text checked");
        let text = records[text_index];
        let (body, rich_text) = if cell8 {
            parse_cell8_text(text.data, stream_name, budget)?
        } else {
            parse_biff8_text(records, text_index, stream_name, budget)?
        };
        let unresolved_formatting = if cell8 {
            let count = read_u16(text.data, 6)? as usize + read_u16(text.data, 8)? as usize;
            let text_end = 13 + read_u16(text.data, 10)? as usize * 2;
            count != 0 || text.data.len() != text_end
        } else {
            !body.is_empty()
                && rich_text
                    .as_ref()
                    .is_none_or(|rich| !rich.runs.iter().any(|run| run.kind == "biff8_txo_run"))
        };
        if unresolved_formatting {
            result.diagnostics.push(diagnostic(
                "legacy_comment_formatting_unresolved",
                Severity::Warning,
                stream_name,
                format!(
                    "Comment at {} retains its text and raw TXO metadata at Workbook byte {}, but some formatting remains uninterpreted",
                    note.address, text.offset,
                ),
                budget,
            )?);
        }
        budget.text(stream_name)?;
        result.comments.push(UnattachedComment {
            address: note.address,
            comment: Comment {
                rich_text,
                author: Some(note.author),
                text: body,
                source_part: stream_name.to_owned(),
            },
        });
        result.consumed_txo_offsets.insert(text.offset);
        result.diagnostics.push(diagnostic(
            "legacy_comment_source",
            Severity::Info,
            stream_name,
            format!(
                "Comment at {} decoded from NOTE/OBJ/TXO at Workbook bytes {}/{}/{} (object identifier {}); geometry, palette resolution and font rendering are unsupported",
                note.address, note.offset, object.offset, text.offset, note.object_id,
            ),
            budget,
        )?);
    }
    result.unsupported_notes = result.observed_notes - result.comments.len();
    Ok(result)
}

/// BIFF2--5 NOTE stores its own byte text. Longer annotations continue in
/// adjacent NOTE records whose row is 0xffff; the first record's length is
/// the total, later lengths are local. OpenOffice §5.70 and xlrd handle_note
/// independently specify this layout. No author or formatting is stored.
pub(super) fn extract_older(
    records: &[Record<'_>],
    stream_name: &str,
    codepage: super::older::CodePage,
    budget: &mut Budget<'_>,
) -> Result<ExtractedComments, PackageError> {
    let mut result = ExtractedComments::default();
    let (mut index, mut depth) = (0usize, 0usize);
    while index < records.len() {
        budget.time()?;
        let record = records[index];
        index += 1;
        if matches!(record.id, 0x0009 | 0x0209 | 0x0409 | 0x0809) {
            depth += 1;
            continue;
        }
        if record.id == 0x000a && depth > 0 {
            depth -= 1;
            continue;
        }
        if depth != 0 || record.id != 0x001c {
            continue;
        }
        let row = read_u16(record.data, 0)?;
        let col = read_u16(record.data, 2)?;
        let total = read_u16(record.data, 4)? as usize;
        if row == 0xffff {
            return Err(malformed("orphan older NOTE continuation"));
        }
        if col > 255 {
            return Err(malformed("older NOTE column is out of range"));
        }
        let address = CellAddress::from_zero_based(u32::from(row), u32::from(col))
            .map_err(|_| malformed("older NOTE coordinate is out of range"))?;
        result.observed_notes += 1;
        Limits::check(
            "legacy comments",
            result.observed_notes as u64,
            budget.limits.max_cells,
        )?;
        budget.string_bound(total)?;
        let mut bytes = record.data[6..].to_vec();
        if bytes.len() > total {
            return Err(malformed("older NOTE text exceeds its declared length"));
        }
        let mut parts = vec![record];
        while bytes.len() < total {
            budget.time()?;
            let continuation = records
                .get(index)
                .filter(|record| record.id == 0x001c)
                .ok_or_else(|| malformed("missing older NOTE continuation"))?;
            if read_u16(continuation.data, 0)? != 0xffff {
                return Err(malformed("invalid older NOTE continuation identity"));
            }
            let count = read_u16(continuation.data, 4)? as usize;
            if count == 0 || continuation.data.len() != 6 + count || bytes.len() + count > total {
                return Err(malformed("invalid older NOTE continuation length"));
            }
            bytes.extend_from_slice(&continuation.data[6..]);
            parts.push(*continuation);
            index += 1;
        }
        let text = codepage.decode(&bytes, budget)?;
        budget.text(stream_name)?;
        result.comments.push(UnattachedComment {
            address,
            comment: Comment {
                author: None,
                text,
                source_part: stream_name.into(),
                rich_text: None,
            },
        });
        for part in parts {
            let raw = budget.hex(part.data)?;
            result.diagnostics.push(diagnostic("legacy_comment_source", Severity::Info, stream_name,
                format!("BIFF2-5 NOTE for {address} at Workbook byte {} (codepage {}, total text bytes {total}); raw_payload_hex={raw}; author and formatting are absent from this layout", part.offset, codepage.0), budget)?);
        }
    }
    Ok(result)
}

fn parse_note(
    record: Record<'_>,
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<Note, PackageError> {
    if !cell8 {
        return parse_biff8_note(record, budget);
    }
    let b = record.data;
    let address = CellAddress::from_zero_based(read_u32(b, 0)?, read_u16(b, 4)? as u32)
        .map_err(|_| malformed("comment coordinate is out of range"))?;
    let object_id = read_u16(b, 8)?;
    let units = read_u16(b, 10)? as usize;
    let end = 13usize
        .checked_add(units * 2)
        .ok_or_else(|| malformed("comment author length overflow"))?;
    // Byte 12 is consumed but Cell8's reader always takes UTF-16LE. BIFF's
    // optional final unused byte is accepted without assigning it a meaning.
    let bytes = b
        .get(13..end)
        .ok_or_else(|| malformed("truncated Cell8 comment author"))?;
    if b.len() - end > 1 {
        return Err(malformed("trailing bytes after Cell8 comment author"));
    }
    Ok(Note {
        address,
        object_id,
        author: bounded_utf16(bytes, budget)?,
        offset: record.offset,
    })
}

fn validate_comment_object(b: &[u8], cell8: bool, budget: &Budget<'_>) -> Result<(), PackageError> {
    // LibreOffice's original universal-content.xls stores a note as the
    // complete FtCmo followed directly by FtEnd, with no FtNts properties.
    // POI ObjRecord likewise parses this sequence without requiring FtNts.
    // The exact BIFF8 compatibility form still supplies the same unique
    // identity; missing/truncated terminators and malformed FtNts stay errors.
    if !cell8 && b.len() == 26 && b[22..] == [0, 0, 0, 0] {
        return Ok(());
    }
    let mut pos = 22usize;
    let mut note_properties = false;
    while pos < b.len() {
        budget.time()?;
        let kind = read_u16(b, pos)?;
        let length = read_u16(b, pos + 2)? as usize;
        pos = pos
            .checked_add(4 + length)
            .ok_or_else(|| malformed("comment OBJ subrecord overflow"))?;
        if pos > b.len() {
            return Err(malformed("truncated comment OBJ subrecord"));
        }
        match kind {
            0x000d if length == 22 && !note_properties => note_properties = true,
            0x0000 if length == 0 && pos == b.len() && note_properties => return Ok(()),
            0x0000 | 0x000d | 0x0015 => {
                return Err(malformed("invalid comment OBJ subrecord identity"));
            }
            _ => {}
        }
    }
    Err(malformed("comment OBJ is missing properties or terminator"))
}

fn parse_text(payload: &[u8], budget: &mut Budget<'_>) -> Result<String, PackageError> {
    let runs = read_u16(payload, 6)? as usize + read_u16(payload, 8)? as usize;
    let units = read_u16(payload, 10)? as usize;
    let text_end = 13usize
        .checked_add(units * 2)
        .ok_or_else(|| malformed("comment TXO text length overflow"))?;
    let bytes = payload
        .get(13..text_end)
        .ok_or_else(|| malformed("truncated Cell8 comment TXO text"))?;
    let formatting_end = text_end
        .checked_add(runs * 4)
        .ok_or_else(|| malformed("comment TXO formatting length overflow"))?;
    if formatting_end > payload.len() {
        return Err(malformed("truncated Cell8 comment TXO formatting"));
    }
    if payload.len() - formatting_end == 1 {
        return Err(malformed("truncated Cell8 comment TXO trailing field"));
    }
    bounded_utf16(bytes, budget)
}

/// In a Cell8 TXO, the first table holds UTF-16 character indices followed by
/// font references. The second table holds u32 references whose field meanings
/// remain unresolved.
fn parse_cell8_text(
    payload: &[u8],
    source: &str,
    budget: &mut Budget<'_>,
) -> Result<(String, Option<RichText>), PackageError> {
    let body = parse_text(payload, budget)?;
    let first = read_u16(payload, 6)? as usize;
    let second = read_u16(payload, 8)? as usize;
    let count = read_u16(payload, 10)? as usize;
    let text_end = 13 + count * 2;
    let first_end = text_end + first * 4;
    let second_end = first_end + second * 4;
    let trailing = payload.len() - second_end;
    let mut rich = super::strings::format_runs(
        &body,
        count,
        &payload[text_end..first_end],
        4,
        "cell8_txo_run",
        source,
        budget,
    )?;
    let value = super::strings::ensure_rich_text(&mut rich, &body, source, budget)?;
    let mut metadata = super::strings::binary_metadata(
        "cell8_txo",
        payload,
        [
            ("first_run_count", first.to_string()),
            ("second_run_count", second.to_string()),
            ("text_code_units", count.to_string()),
            ("trailing_bytes", trailing.to_string()),
        ],
        budget,
    )?;
    if first != 0 {
        metadata.children.push(super::strings::binary_metadata(
            "cell8_txo_format_runs",
            &payload[text_end..first_end],
            [
                ("offset", text_end.to_string()),
                ("entry_count", first.to_string()),
                ("entry_size", "4".into()),
                ("layout_source", "cell8_txo_char_font_runs".into()),
            ],
            budget,
        )?);
    }
    if second != 0 {
        let mut references = super::strings::binary_metadata(
            "cell8_txo_u32_references",
            &payload[first_end..second_end],
            [
                ("offset", first_end.to_string()),
                ("entry_count", second.to_string()),
                ("entry_size", "4".into()),
                ("layout_source", "cell8_txo_u32_references".into()),
                ("decode_status", "unresolved_reference_targets".into()),
            ],
            budget,
        )?;
        for (index, bytes) in payload[first_end..second_end]
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
        {
            budget.time()?;
            references.children.push(super::strings::binary_metadata(
                "cell8_txo_reference",
                bytes,
                [
                    ("index", index.to_string()),
                    ("offset", (first_end + index * 4).to_string()),
                    ("value", u32::from_le_bytes(*bytes).to_string()),
                    ("decode_status", "unresolved_reference_targets".into()),
                ],
                budget,
            )?);
        }
        metadata.children.push(references);
    }
    if trailing != 0 {
        metadata.children.push(super::strings::binary_metadata(
            "cell8_txo_trailing_data",
            &payload[second_end..],
            [
                ("offset", second_end.to_string()),
                ("size", trailing.to_string()),
                ("decode_status", "opaque".into()),
            ],
            budget,
        )?);
    }
    value.binary_metadata.push(metadata);
    Ok((body, rich))
}

/// BIFF8 NoteSh has a two-byte row and an XLUnicodeString author. The
/// undefined final byte is accepted when present, like existing Cell8 notes.
fn parse_biff8_note(record: Record<'_>, budget: &mut Budget<'_>) -> Result<Note, PackageError> {
    let b = record.data;
    let column = read_u16(b, 2)?;
    if column > 255 {
        return Err(malformed("BIFF8 comment column is out of range"));
    }
    let address = CellAddress::from_zero_based(read_u16(b, 0)? as u32, column as u32)
        .map_err(|_| malformed("comment coordinate is out of range"))?;
    let object_id = read_u16(b, 6)?;
    let count = read_u16(b, 8)? as usize;
    let wide = *b
        .get(10)
        .ok_or_else(|| malformed("truncated BIFF8 comment author header"))?
        & 1
        != 0;
    let end = 11 + count * if wide { 2 } else { 1 };
    let bytes = b
        .get(11..end)
        .ok_or_else(|| malformed("truncated BIFF8 comment author"))?;
    let padding = b.len() - end;
    // Public 47251_1.xls has a double-padded empty author. Apache POI's
    // NoteRecord independently accepts this exact empty-author layout.
    if padding > 1 && !(count == 0 && padding == 2) {
        return Err(malformed("trailing bytes after BIFF8 comment author"));
    }
    let author = if wide {
        bounded_utf16(bytes, budget)?
    } else {
        bounded_unicode(bytes.iter().map(|&byte| byte as u16), count, budget)?
    };
    Ok(Note {
        address,
        object_id,
        author,
        offset: record.offset,
    })
}

struct Biff8TextLayout {
    count: usize,
    text_end: usize,
    end: usize,
}

/// Locate only the CONTINUE records owned by the declared TXO fields. The
/// enclosing OfficeArt drawing can resume in another CONTINUE after these.
fn biff8_text_layout(
    records: &[Record<'_>],
    index: usize,
    budget: &Budget<'_>,
) -> Result<Biff8TextLayout, PackageError> {
    let payload = records[index].data;
    if payload.len() < 18 {
        return Err(malformed("truncated BIFF8 TXO header"));
    }
    let count = read_u16(payload, 10)? as usize;
    let runs = read_u16(payload, 12)? as usize;
    if (count == 0 && runs != 0) || (count != 0 && (runs < 16 || !runs.is_multiple_of(8))) {
        return Err(malformed("invalid BIFF8 TXO formatting length"));
    }
    let mut remaining = count;
    let mut next = index + 1;
    while remaining > 0 {
        budget.time()?;
        let record = records
            .get(next)
            .filter(|record| record.id == 0x003c)
            .ok_or_else(|| malformed("missing BIFF8 TXO text CONTINUE"))?;
        next += 1;
        let (&flags, bytes) = record
            .data
            .split_first()
            .ok_or_else(|| malformed("missing BIFF8 TXO text encoding flag"))?;
        let width = if flags & 1 != 0 { 2 } else { 1 };
        if bytes.len() % width != 0 {
            return Err(malformed(
                "BIFF8 TXO UTF-16 code unit splits a record boundary",
            ));
        }
        remaining = remaining
            .checked_sub(bytes.len() / width)
            .ok_or_else(|| malformed("trailing bytes after BIFF8 TXO text segment"))?;
    }
    let text_end = next;
    remaining = runs;
    while remaining > 0 {
        budget.time()?;
        let record = records
            .get(next)
            .filter(|record| record.id == 0x003c)
            .ok_or_else(|| malformed("missing BIFF8 TXO formatting CONTINUE"))?;
        next += 1;
        // TxORuns ends with an eight-byte TxOLastRun contained in the last
        // CONTINUE. Ordinary run bytes may span earlier records.
        if record.data.len() == remaining && remaining < 8 {
            return Err(malformed(
                "BIFF8 TXO final formatting run splits a record boundary",
            ));
        }
        remaining = remaining
            .checked_sub(record.data.len())
            .ok_or_else(|| malformed("trailing bytes after BIFF8 TXO formatting"))?;
    }
    Ok(Biff8TextLayout {
        count,
        text_end,
        end: next,
    })
}

pub(super) fn biff8_txo_end(
    records: &[Record<'_>],
    index: usize,
    budget: &Budget<'_>,
) -> Result<usize, PackageError> {
    Ok(biff8_text_layout(records, index, budget)?.end)
}

/// MS-XLS TxO stores text in XLUnicodeStringNoCch CONTINUE records, followed
/// by a separate set of raw TxORuns CONTINUE records. Formatting bytes never
/// carry a character encoding flag and must not be interpreted as text.
fn parse_biff8_text(
    records: &[Record<'_>],
    index: usize,
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<(String, Option<RichText>), PackageError> {
    let layout = biff8_text_layout(records, index, budget)?;
    let text = decode_biff8_txo_text(records, index, &layout, budget)?;
    let rich_text = biff8_text_runs(records, &layout, &text, stream_name, budget)?;
    Ok((text, rich_text))
}

pub(super) fn biff8_saved_shape_text(
    records: &[Record<'_>],
    index: usize,
    budget: &mut Budget<'_>,
) -> Result<String, PackageError> {
    let layout = biff8_text_layout(records, index, budget)?;
    decode_biff8_txo_text(records, index, &layout, budget)
}

fn decode_biff8_txo_text(
    records: &[Record<'_>],
    index: usize,
    layout: &Biff8TextLayout,
    budget: &mut Budget<'_>,
) -> Result<String, PackageError> {
    budget.string_bound(layout.count)?;
    let mut units = Vec::with_capacity(layout.count);
    for record in &records[index + 1..layout.text_end] {
        budget.time()?;
        let (&flags, bytes) = record
            .data
            .split_first()
            .ok_or_else(|| malformed("missing BIFF8 TXO text encoding flag"))?;
        if flags & 1 != 0 {
            units.extend(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| u16::from_le_bytes([b[0], b[1]])),
            );
        } else {
            units.extend(bytes.iter().map(|&byte| byte as u16));
        }
    }
    bounded_unicode(units.iter().copied(), layout.count, budget)
}

/// MS-XLS 2.5.272, 2.5.226, 2.5.132 and 2.5.271 define an ordered
/// array of eight-byte Run structures and a terminal count. Preserve the
/// stored run index without interpreting its decorative properties.
/// Invalid run contents do not invalidate
/// the independently decoded comment text or introduce guessed boundaries.
fn biff8_text_runs(
    records: &[Record<'_>],
    layout: &Biff8TextLayout,
    text: &str,
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<Option<RichText>, PackageError> {
    if layout.count == 0 {
        return Ok(None);
    }
    let mut formatting = Vec::new();
    for record in &records[layout.text_end..layout.end] {
        budget.time()?;
        formatting.extend_from_slice(record.data);
    }
    let terminal = formatting.len() - 8;
    let mut rich_text = if read_u16(&formatting, terminal)? as usize == layout.count {
        super::strings::format_runs(
            text,
            layout.count,
            &formatting[..terminal],
            8,
            "biff8_txo_run",
            stream_name,
            budget,
        )?
    } else {
        None
    };
    let rich = super::strings::ensure_rich_text(&mut rich_text, text, stream_name, budget)?;
    rich.binary_metadata.push(super::strings::binary_metadata(
        "biff8_txo_runs",
        &formatting,
        [
            ("cchText", layout.count.to_string()),
            ("cbRuns", formatting.len().to_string()),
        ],
        budget,
    )?);
    Ok(rich_text)
}

/// Validate UTF-16 and exact decoded byte budgets before allocating output.
/// Keep all original line endings; drawing paragraph normalization is separate.
fn bounded_utf16(bytes: &[u8], budget: &mut Budget<'_>) -> Result<String, PackageError> {
    bounded_unicode(
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes([b[0], b[1]])),
        bytes.len() / 2,
        budget,
    )
}

fn bounded_unicode(
    units: impl Iterator<Item = u16> + Clone,
    count: usize,
    budget: &mut Budget<'_>,
) -> Result<String, PackageError> {
    budget.string_bound(count)?;
    let mut length = 0usize;
    for (index, character) in char::decode_utf16(units.clone()).enumerate() {
        if index % 256 == 0 {
            budget.time()?;
        }
        length += character
            .map_err(|_| malformed("invalid legacy comment UTF-16"))?
            .len_utf8();
    }
    Limits::check(
        "individual string bytes",
        length as u64,
        budget.limits.max_string_bytes,
    )?;
    let total = budget
        .text_bytes
        .checked_add(length as u64)
        .ok_or_else(|| malformed("comment text budget overflow"))?;
    Limits::check(
        "decoded model text bytes",
        total,
        budget.limits.max_decoded_text_bytes,
    )?;
    let mut text = String::with_capacity(length);
    for character in char::decode_utf16(units) {
        text.push(character.map_err(|_| malformed("invalid legacy comment UTF-16"))?);
    }
    budget.text(&text)?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn obj(id: u16) -> Vec<u8> {
        let mut b = vec![0; 52];
        b[0..2].copy_from_slice(&0x0015u16.to_le_bytes());
        b[2..4].copy_from_slice(&18u16.to_le_bytes());
        b[4..6].copy_from_slice(&0x0019u16.to_le_bytes());
        b[6..8].copy_from_slice(&id.to_le_bytes());
        b[22..24].copy_from_slice(&0x000du16.to_le_bytes());
        b[24..26].copy_from_slice(&22u16.to_le_bytes());
        b
    }

    fn txo(text: &str) -> Vec<u8> {
        let units = text.encode_utf16().collect::<Vec<_>>();
        let mut b = vec![0; 10];
        b.extend_from_slice(&(units.len() as u16).to_le_bytes());
        b.push(0);
        for unit in units {
            b.extend_from_slice(&unit.to_le_bytes());
        }
        b
    }

    fn note(id: u16, row: u32, col: u16, author: &str) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&row.to_le_bytes());
        b.extend_from_slice(&col.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&id.to_le_bytes());
        b.extend_from_slice(&(author.encode_utf16().count() as u16).to_le_bytes());
        b.push(0);
        for unit in author.encode_utf16() {
            b.extend_from_slice(&unit.to_le_bytes());
        }
        b
    }

    fn run(
        input: &[(u16, Vec<u8>)],
        cell8: bool,
        limits: &Limits,
    ) -> Result<ExtractedComments, PackageError> {
        let records = input
            .iter()
            .enumerate()
            .map(|(offset, (id, data))| Record {
                id: *id,
                offset,
                header_size: 4,
                data,
            })
            .collect::<Vec<_>>();
        let mut budget = Budget {
            limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        extract(&records, cell8, "Workbook", &mut budget)
    }

    fn run_older(
        input: &[(u16, Vec<u8>)],
        codepage: u16,
        limits: &Limits,
    ) -> Result<ExtractedComments, PackageError> {
        let records = input
            .iter()
            .enumerate()
            .map(|(offset, (id, data))| Record {
                id: *id,
                offset,
                header_size: 4,
                data,
            })
            .collect::<Vec<_>>();
        let mut budget = Budget {
            limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        extract_older(
            &records,
            "Book",
            super::super::older::CodePage(codepage),
            &mut budget,
        )
    }

    fn older_note(row: u16, col: u16, count: u16, bytes: &[u8]) -> (u16, Vec<u8>) {
        let mut data = Vec::new();
        for value in [row, col, count] {
            data.extend(value.to_le_bytes());
        }
        data.extend(bytes);
        (0x1c, data)
    }

    #[test]
    fn older_note_text_continuations_decode_together_without_invented_authors_or_fonts() {
        // OpenOffice §5.70 / xlrd handle_note: total count only on the first
        // NOTE, local counts on following NOTE records with row=0xffff.
        let result = run_older(
            &[
                older_note(2, 3, 4, &[0x93]),
                older_note(0xffff, 0, 3, &[0xfa, 0x96, 0x7b]),
                older_note(4, 1, 0, &[]),
            ],
            932,
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(result.observed_notes, 2);
        assert_eq!(result.comments[0].address.to_string(), "D3");
        assert_eq!(result.comments[0].comment.text, "日本");
        assert!(result.comments[0].comment.author.is_none());
        assert!(result.comments[0].comment.rich_text.is_none());
        assert_eq!(result.comments[1].comment.text, "");
        assert_eq!(result.diagnostics.len(), 3);
        assert!(result.diagnostics[0].message.contains("raw_payload_hex="));
    }

    #[test]
    fn older_note_malformed_chains_nested_scopes_and_budgets_remain_bounded() {
        let limits = Limits::default();
        for input in [
            vec![older_note(0xffff, 0, 1, b"a")],
            vec![older_note(0, 256, 1, b"a")],
            vec![older_note(0, 0, 1, b"ab")],
            vec![older_note(0, 0, 2, b"a")],
            vec![older_note(0, 0, 2, b"a"), older_note(0, 0, 1, b"b")],
            vec![older_note(0, 0, 2, b"a"), older_note(0xffff, 0, 0, b"")],
            vec![older_note(0, 0, 2, b"a"), older_note(0xffff, 0, 2, b"bc")],
        ] {
            assert!(run_older(&input, 1252, &limits).is_err());
        }
        let result = run_older(
            &[
                (0x809, vec![]),
                older_note(0, 0, 1, b"a"),
                (0xa, vec![]),
                older_note(1, 0, 1, b"b"),
            ],
            1252,
            &limits,
        )
        .unwrap();
        assert_eq!(result.comments.len(), 1);
        assert_eq!(result.comments[0].comment.text, "b");
        assert!(
            run_older(
                &[older_note(0, 0, 1, b"a")],
                1252,
                &Limits {
                    max_cells: 0,
                    ..Limits::default()
                }
            )
            .is_err()
        );
        assert!(
            run_older(
                &[older_note(0, 0, 1, b"a")],
                1252,
                &Limits {
                    max_decoded_text_bytes: 1,
                    ..Limits::default()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn cell8_txo_keeps_both_run_tables_and_all_trailing_payload_bytes() {
        let mut payload = txo("A😀");
        payload[6..8].copy_from_slice(&1u16.to_le_bytes());
        payload[8..10].copy_from_slice(&1u16.to_le_bytes());
        payload.extend([0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x34, 0x12]);
        let result = run(
            &[
                (0x5d, obj(1)),
                (0x1b6, payload.clone()),
                (0x1c, note(1, 2, 3, "작성자")),
            ],
            true,
            &Limits::default(),
        )
        .unwrap();
        let comment = &result.comments[0].comment;
        assert_eq!(comment.text, "A😀");
        let rich = comment.rich_text.as_ref().unwrap();
        assert_eq!(rich.runs[0].kind, "binary_text");
        assert_eq!(rich.runs[0].end_character, 2);
        let metadata = &rich.binary_metadata[0];
        assert_eq!(metadata.name, "cell8_txo");
        assert_eq!(metadata.attributes["raw_data_hex"], hex::encode(payload));
        assert_eq!(metadata.attributes["first_run_count"], "1");
        assert_eq!(metadata.attributes["second_run_count"], "1");
        assert_eq!(metadata.attributes["text_code_units"], "3");
        assert_eq!(metadata.attributes["trailing_bytes"], "2");
        assert_eq!(metadata.children[0].name, "cell8_txo_format_runs");
        assert_eq!(metadata.children[0].attributes["raw_data_hex"], "11223344");
        assert_eq!(metadata.children[1].name, "cell8_txo_u32_references");
        assert_eq!(metadata.children[1].attributes["raw_data_hex"], "55667788");
        assert_eq!(
            metadata.children[1].children[0].attributes["value"],
            0x88776655u32.to_string()
        );
        assert_eq!(metadata.children[2].name, "cell8_txo_trailing_data");
        assert_eq!(metadata.children[2].attributes["offset"], "27");
        assert!(rich.phonetic_runs.is_empty());
        assert!(
            result
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "legacy_comment_formatting_unresolved")
        );
        assert_eq!(result.consumed_txo_offsets, BTreeSet::from([1]));
    }

    #[test]
    fn native_secondary_references_keep_order_and_full_unsigned_values() {
        let mut payload = txo("A");
        payload[8..10].copy_from_slice(&2u16.to_le_bytes());
        payload.extend(0u32.to_le_bytes());
        payload.extend(u32::MAX.to_le_bytes());
        let limits = Limits::default();
        let result = run(
            &[
                (0x5d, obj(1)),
                (0x1b6, payload.clone()),
                (0x1c, note(1, 0, 0, "")),
            ],
            true,
            &limits,
        )
        .unwrap();
        let rich = result.comments[0].comment.rich_text.as_ref().unwrap();
        let references = &rich.binary_metadata[0].children[0].children;
        assert_eq!(references.len(), 2);
        assert_eq!(references[0].attributes["value"], "0");
        assert_eq!(references[1].attributes["value"], u32::MAX.to_string());
        assert_eq!(references[1].attributes["index"], "1");
        for missing in 1..=4 {
            let mut truncated = payload.clone();
            truncated.truncate(truncated.len() - missing);
            assert!(
                run(
                    &[
                        (0x5d, obj(1)),
                        (0x1b6, truncated),
                        (0x1c, note(1, 0, 0, ""))
                    ],
                    true,
                    &limits
                )
                .is_err()
            );
        }
    }

    #[test]
    fn cell8_txo_valid_first_table_decodes_only_source_run_boundaries() {
        let mut payload = txo("A😀B");
        payload[6..8].copy_from_slice(&3u16.to_le_bytes());
        payload[8..10].copy_from_slice(&1u16.to_le_bytes());
        payload.extend_from_slice(&[0, 0, 7, 0, 1, 0, 8, 0, 3, 0, 9, 0]);
        payload.extend_from_slice(&[0x12, 0x34, 0x56, 0x78]);
        payload.extend_from_slice(&[0xfe, 0xdc]);
        let result = run(
            &[
                (0x5d, obj(1)),
                (0x1b6, payload.clone()),
                (0x1c, note(1, 0, 0, "a")),
            ],
            true,
            &Limits::default(),
        )
        .unwrap();
        let comment = &result.comments[0].comment;
        assert_eq!(comment.text, "A😀B");
        let rich = comment.rich_text.as_ref().unwrap();
        assert_eq!(
            rich.runs
                .iter()
                .map(|run| (run.text.as_str(), run.start_character, run.end_character))
                .collect::<Vec<_>>(),
            [("A", 0, 1), ("😀", 1, 2), ("B", 2, 3)]
        );
        assert!(rich.runs.iter().all(|run| run.kind == "cell8_txo_run"));
        assert_eq!(rich.runs[1].attributes["ich"], "1");
        assert!(!rich.runs[1].attributes.contains_key("ifnt"));
        let metadata = &rich.binary_metadata[0];
        assert_eq!(metadata.attributes["raw_data_hex"], hex::encode(payload));
        assert_eq!(metadata.children[0].attributes["offset"], "21");
        assert_eq!(metadata.children[1].attributes["offset"], "33");
        assert_eq!(metadata.children[1].attributes["raw_data_hex"], "12345678");
        assert_eq!(metadata.children[2].attributes["raw_data_hex"], "fedc");
        assert!(rich.phonetic_runs.is_empty());
    }

    #[test]
    fn cell8_txo_invalid_runs_keep_text_full_payload_and_separate_tables() {
        for runs in [
            &[0, 0, 7, 0, 2, 0, 8, 0][..], // surrogate interior
            &[1, 0, 7, 0, 0, 0, 8, 0][..], // descending
            &[0, 0, 7, 0, 5, 0, 8, 0][..], // beyond text
        ] {
            let mut payload = txo("A😀B");
            payload[6..8].copy_from_slice(&2u16.to_le_bytes());
            payload.extend_from_slice(runs);
            let result = run(
                &[
                    (0x5d, obj(1)),
                    (0x1b6, payload.clone()),
                    (0x1c, note(1, 0, 0, "a")),
                ],
                true,
                &Limits::default(),
            )
            .unwrap();
            let comment = &result.comments[0].comment;
            assert_eq!(comment.text, "A😀B");
            let rich = comment.rich_text.as_ref().unwrap();
            assert_eq!(rich.runs[0].kind, "binary_text");
            assert_eq!(
                rich.binary_metadata[0].attributes["raw_data_hex"],
                hex::encode(&payload)
            );
            assert_eq!(
                rich.binary_metadata[0].children[0].attributes["raw_data_hex"],
                hex::encode(runs)
            );
            let limited = Limits {
                max_metadata_items: 1,
                ..Limits::default()
            };
            assert!(
                run(
                    &[(0x5d, obj(1)), (0x1b6, payload), (0x1c, note(1, 0, 0, "a"))],
                    true,
                    &limited
                )
                .is_err()
            );
        }
    }

    #[test]
    fn associates_by_identifier_with_exact_text_and_no_cell_dependency() {
        let result = run(
            &[
                (0x005d, obj(2)),
                (0x00ec, vec![0, 0, 0x0d, 0xf0, 0, 0, 0, 0]),
                (0x01b6, txo("둘\r\n\r끝\n")),
                (0x005d, obj(1)),
                (0x01b6, txo("하나")),
                (0x001c, note(1, 70000, 3, "작성자")),
                (0x001c, note(2, 4, 2, "Admin")),
            ],
            true,
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(result.observed_notes, 2);
        assert_eq!(result.unsupported_notes, 0);
        assert_eq!(result.comments[0].address.to_string(), "D70001");
        assert_eq!(result.comments[0].comment.text, "하나");
        assert_eq!(result.comments[0].comment.author.as_deref(), Some("작성자"));
        assert_eq!(result.comments[1].comment.text, "둘\r\n\r끝\n");
        assert_eq!(result.consumed_txo_offsets, BTreeSet::from([2, 4]));
        assert!(
            result
                .diagnostics
                .iter()
                .all(|d| d.code == "legacy_comment_source")
        );
    }

    #[test]
    fn duplicate_objects_notes_texts_and_missing_ids_stay_unresolved() {
        for input in [
            vec![
                (0x005d, obj(1)),
                (0x01b6, txo("a")),
                (0x005d, obj(1)),
                (0x001c, note(1, 0, 0, "a")),
            ],
            vec![
                (0x005d, obj(1)),
                (0x01b6, txo("a")),
                (0x001c, note(1, 0, 0, "a")),
                (0x001c, note(1, 1, 0, "a")),
            ],
            vec![
                (0x005d, obj(1)),
                (0x01b6, txo("a")),
                (0x01b6, txo("b")),
                (0x001c, note(1, 0, 0, "a")),
            ],
            vec![
                (0x005d, obj(1)),
                (0x01b6, txo("a")),
                (0x001c, note(2, 0, 0, "a")),
            ],
            vec![
                (0x005d, obj(1)),
                (0x00ec, vec![1, 2, 3]),
                (0x01b6, txo("a")),
                (0x001c, note(1, 0, 0, "a")),
            ],
        ] {
            let result = run(&input, true, &Limits::default()).unwrap();
            assert!(result.comments.is_empty());
            assert!(result.consumed_txo_offsets.is_empty());
            assert_eq!(result.unsupported_notes, result.observed_notes);
        }
    }

    #[test]
    fn nested_substreams_do_not_supply_or_connect_comment_text() {
        let input = [
            (0x005d, obj(1)),
            (0x0809, vec![]),
            (0x005d, obj(1)),
            (0x01b6, txo("nested")),
            (0x001c, note(1, 0, 0, "nested")),
            (0x000a, vec![]),
            (0x01b6, txo("outer without object")),
            (0x001c, note(1, 0, 0, "outer")),
        ];
        let result = run(&input, true, &Limits::default()).unwrap();
        assert_eq!(result.observed_notes, 1);
        assert_eq!(result.unsupported_notes, 1);
        assert!(result.comments.is_empty());
    }

    #[test]
    fn malformed_author_object_text_coordinates_and_budgets_are_rejected() {
        let author = note(1, 0, 0, "가");
        for end in 0..author.len() {
            assert!(
                run(
                    &[(0x001c, author[..end].to_vec())],
                    true,
                    &Limits::default()
                )
                .is_err()
            );
        }
        let mut invalid = author.clone();
        invalid[13..15].copy_from_slice(&0xd800u16.to_le_bytes());
        assert!(run(&[(0x001c, invalid)], true, &Limits::default()).is_err());
        let mut invalid_object = obj(1);
        invalid_object[2] = 17;
        assert!(run(&[(0x005d, invalid_object)], true, &Limits::default()).is_err());
        let input = [
            (0x005d, obj(1)),
            (0x01b6, txo("가")),
            (0x001c, note(1, 0, 0, "a")),
        ];
        assert!(
            run(
                &input,
                true,
                &Limits {
                    max_string_bytes: 2,
                    ..Limits::default()
                }
            )
            .is_err()
        );
        assert!(
            run(
                &input,
                true,
                &Limits {
                    max_decoded_text_bytes: 3,
                    ..Limits::default()
                }
            )
            .is_err()
        );
        assert!(
            run(
                &input,
                true,
                &Limits {
                    max_cells: 0,
                    ..Limits::default()
                }
            )
            .is_err()
        );
        assert!(
            run(
                &[(0x001c, note(1, 1_048_576, 0, "a"))],
                true,
                &Limits::default()
            )
            .is_err()
        );
        for end in 0..input[1].1.len() {
            let input = [
                (0x005d, obj(1)),
                (0x01b6, input[1].1[..end].to_vec()),
                (0x001c, note(1, 0, 0, "a")),
            ];
            assert!(run(&input, true, &Limits::default()).is_err());
        }
    }

    fn biff8_note(id: u16, row: u16, col: u16, author: &str, wide: bool) -> Vec<u8> {
        let mut b = Vec::new();
        for value in [row, col, 0, id, author.encode_utf16().count() as u16] {
            b.extend_from_slice(&value.to_le_bytes());
        }
        b.push(u8::from(wide));
        for unit in author.encode_utf16() {
            if wide {
                b.extend_from_slice(&unit.to_le_bytes());
            } else {
                assert!(unit <= 255);
                b.push(unit as u8);
            }
        }
        b.push(0);
        b
    }

    fn biff8_txo(count: u16, runs: u16) -> Vec<u8> {
        let mut b = vec![0; 18];
        b[10..12].copy_from_slice(&count.to_le_bytes());
        b[12..14].copy_from_slice(&runs.to_le_bytes());
        b
    }

    fn wide_segment(text: &str) -> Vec<u8> {
        let mut b = vec![1];
        b.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        b
    }

    fn biff8_runs(runs: &[(u16, u16)], count: u16) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (start, font) in runs.iter().copied().chain(std::iter::once((count, 0))) {
            bytes.extend_from_slice(&start.to_le_bytes());
            bytes.extend_from_slice(&font.to_le_bytes());
            bytes.extend_from_slice(&[0; 4]);
        }
        bytes
    }

    #[test]
    fn original_libreoffice_comment_without_ftnts_preserves_the_unique_identity() {
        // Exact original Workbook records at 1994..2103, from LibreOffice
        // sc/qa/unit/data/xls/universal-content.xls (source commit
        // 022c34f162f94d59499ec48e48edbfd075f583b0). xlrd 2.0.2 independently
        // reports the H3 comment, empty author and complete body "Test".
        let input = [
            (
                0x005d,
                hex::decode("1500120019000100000000000000000000000000000000000000").unwrap(),
            ),
            (0x00ec, hex::decode("00000df000000000").unwrap()),
            (
                0x01b6,
                hex::decode("120000000000000000000400100000000000").unwrap(),
            ),
            (0x003c, hex::decode("0054657374").unwrap()),
            (
                0x003c,
                hex::decode("00000000000000000400000000000000").unwrap(),
            ),
            (0x001c, hex::decode("020007000000010000000000").unwrap()),
        ];
        let result = run(&input, false, &Limits::default()).unwrap();
        assert_eq!(result.unsupported_notes, 0);
        assert_eq!(result.comments[0].address.to_string(), "H3");
        assert_eq!(result.comments[0].comment.author.as_deref(), Some(""));
        assert_eq!(result.comments[0].comment.text, "Test");
        let rich = result.comments[0].comment.rich_text.as_ref().unwrap();
        assert!(!rich.runs[0].attributes.contains_key("ifnt"));
        assert_eq!(rich.runs[0].text, "Test");
        assert!(rich.runs[0].text_spans.is_empty());
        // This independently verified compatibility exception is BIFF8-only.
        assert!(run(&input, true, &Limits::default()).is_err());
        for size in 22..26 {
            let mut truncated = input[0].1.clone();
            truncated.truncate(size);
            assert!(run(&[(0x005d, truncated)], false, &Limits::default()).is_err());
        }
        let mut malformed_end = input[0].1.clone();
        malformed_end[24] = 1;
        assert!(run(&[(0x005d, malformed_end)], false, &Limits::default()).is_err());
    }

    #[test]
    fn biff8_run_boundaries_convert_utf16_positions_without_inventing_styles() {
        let input = [
            (0x005d, obj(1)),
            (0x01b6, biff8_txo(4, 40)),
            (0x003c, wide_segment("A😀B")),
            // A run at exactly cchText is undefined and its font is ignored.
            (0x003c, biff8_runs(&[(0, 7), (1, 8), (3, 9), (4, 999)], 4)),
            (0x001c, biff8_note(1, 0, 0, "a", false)),
        ];
        let result = run(&input, false, &Limits::default()).unwrap();
        let comment = &result.comments[0].comment;
        assert_eq!(comment.text, "A😀B");
        let rich = comment.rich_text.as_ref().unwrap();
        assert_eq!(rich.source_part, "Workbook");
        assert_eq!(rich.runs.len(), 3);
        for (i, (text, start, end, ich)) in [("A", 0, 1, "0"), ("😀", 1, 2, "1"), ("B", 2, 3, "3")]
            .into_iter()
            .enumerate()
        {
            let run = &rich.runs[i];
            assert_eq!(run.kind, "biff8_txo_run");
            assert_eq!(run.text, text);
            assert_eq!(run.source_text, text);
            assert_eq!((run.start_character, run.end_character), (start, end));
            assert_eq!(run.attributes["ich"], ich);
            assert!(!run.attributes.contains_key("ifnt"));
        }
    }

    #[test]
    fn biff8_unformatted_prefix_does_not_inherit_the_first_saved_font() {
        let input = [
            (0x005d, obj(1)),
            (0x01b6, biff8_txo(3, 16)),
            (0x003c, wide_segment("前😀")),
            (0x003c, biff8_runs(&[(1, 5)], 3)),
            (0x001c, biff8_note(1, 0, 0, "a", false)),
        ];
        let result = run(&input, false, &Limits::default()).unwrap();
        let rich = result.comments[0].comment.rich_text.as_ref().unwrap();
        assert_eq!(rich.runs[0].kind, "biff8_txo_text");
        assert_eq!(rich.runs[0].text, "前");
        assert!(!rich.runs[0].attributes.contains_key("ifnt"));
        assert_eq!(rich.runs[1].text, "😀");
        assert!(!rich.runs[1].attributes.contains_key("ifnt"));
    }

    #[test]
    fn unverified_biff8_run_contents_never_change_independently_decoded_text() {
        for (runs, terminal) in [
            (vec![(0, 1), (2, 2)], 4), // inside a surrogate pair
            (vec![(1, 1), (0, 2)], 4), // out of source order
            (vec![(0, 1), (0, 2)], 4), // repeated boundary
            (vec![(0, 1), (5, 2)], 4), // outside text
            (vec![(0, 1)], 3),         // incorrect final count
            (vec![(4, 99)], 4),        // only an undefined end run
        ] {
            let formatting = biff8_runs(&runs, terminal);
            let input = [
                (0x005d, obj(1)),
                (0x01b6, biff8_txo(4, formatting.len() as u16)),
                (0x003c, wide_segment("A😀B")),
                (0x003c, formatting),
                (0x001c, biff8_note(1, 0, 0, "a", false)),
            ];
            let result = run(&input, false, &Limits::default()).unwrap();
            assert_eq!(result.comments[0].comment.text, "A😀B");
            let rich = result.comments[0].comment.rich_text.as_ref().unwrap();
            assert_eq!(rich.runs[0].kind, "binary_text");
            assert_eq!(rich.binary_metadata[0].name, "biff8_txo_runs");
            assert!(
                result
                    .diagnostics
                    .iter()
                    .any(|d| d.code == "legacy_comment_formatting_unresolved")
            );
        }
    }

    #[test]
    fn biff8_rich_comment_copies_and_run_attributes_count_toward_budgets() {
        let input = [
            (0x005d, obj(1)),
            (0x01b6, biff8_txo(1, 16)),
            (0x003c, wide_segment("가")),
            (0x003c, biff8_runs(&[(0, 1)], 1)),
            (0x001c, biff8_note(1, 0, 0, "a", false)),
        ];
        let limits = Limits {
            max_metadata_items: 6,
            ..Limits::default()
        };
        assert!(
            run(&input, false, &limits)
                .err()
                .unwrap()
                .to_string()
                .contains("metadata items")
        );
        let limits = Limits {
            max_metadata_items: 7,
            ..Limits::default()
        };
        assert!(run(&input, false, &limits).is_ok());
        let records = input
            .iter()
            .enumerate()
            .map(|(offset, (id, data))| Record {
                id: *id,
                offset,
                header_size: 4,
                data,
            })
            .collect::<Vec<_>>();
        let limits = Limits {
            max_decoded_text_bytes: 16,
            ..Limits::default()
        };
        let mut budget = Budget {
            limits: &limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        // Body (3), source part (8), kind (13), source/body copies (6),
        // and the text-position attribute key/value must all be charged.
        assert!(
            parse_biff8_text(&records, 1, "Workbook", &mut budget)
                .unwrap_err()
                .to_string()
                .contains("decoded model text bytes")
        );
    }

    #[test]
    fn public_biff8_comment_excerpt_matches_xlrd_and_poi() {
        // Exact original records from Apache POI test-data/spreadsheet/comments.xls,
        // SHA256 85353e137ed884d4789fd81dee28ca60ad86238bb3a0c0587012e4c904ad8c51.
        // xlrd 2.0.2 independently reports the same A1 author and complete text.
        let input = [
            (0x005d, hex::decode("15001200190001001140cc261a017c403709000000000d001600d49b6f2de5712f49b41ec98bae10b92300001000000000000000").unwrap()),
            (0x00ec, hex::decode("00000df000000000").unwrap()),
            (0x01b6, hex::decode("120200000000000000001a00180000000000").unwrap()),
            (0x003c, hex::decode("00636f6d6d656e7420746f7020726f77312028696e64657830290a").unwrap()),
            (0x003c, hex::decode("000006009e000d00190005000b000d001a00000ec020d001").unwrap()),
            (0x001c, hex::decode("00000000000001000b00005376656e204e697373656cd0").unwrap()),
        ];
        let result = run(&input, false, &Limits::default()).unwrap();
        assert_eq!(result.observed_notes, 1);
        assert_eq!(result.unsupported_notes, 0);
        assert_eq!(result.comments[0].address.to_string(), "A1");
        assert_eq!(
            result.comments[0].comment.author.as_deref(),
            Some("Sven Nissel")
        );
        assert_eq!(
            result.comments[0].comment.text,
            "comment top row1 (index0)\n"
        );
        assert_eq!(result.consumed_txo_offsets, BTreeSet::from([2]));
    }

    #[test]
    fn biff8_drawing_continues_are_separate_from_declared_txo_data() {
        // Exact excerpts from public Apache POI 36947.xls, bytes
        // 111544..111964 and NOTE records at 133078/133095. Its drawing
        // resumes in a CONTINUE after the complete first TXO; the next
        // object's empty ClientTextbox also uses CONTINUE instead of Drawing.
        let records = [
            (
                0x005d,
                "1500120019004400114068e68802b84ca806000000000d001600fcde7fc41721d24991c9e7e5043fa5c000005801000000000000",
            ),
            (0x00ec, "00000df000000000"),
            (0x01b6, "120200000000000000001100200000000000"),
            (0x003c, "00203a0a4e4f4e20545552424f2054595045"),
            (
                0x003c,
                "0000080006000900020009000100090003000c0053000c001100000000000000",
            ),
            (
                0x003c,
                "0f0004f078000000a20c0af00800000045040000000a000093000bf0360000008000cce68802bf0008000800580100000000810150000008830150000008bf01100011000102000000003f0203000300bf0302000a00000010f01200000003001a00d0024901b1001c00f0024c01c200000011f000000000",
            ),
            (
                0x005d,
                "15001200190045001140cce68802e84da806000000000d0016007c635706159853418b9e9732015e467600005801000000000000",
            ),
            (0x003c, "00000df000000000"),
            (0x01b6, "120200000000000000001100200000000000"),
            (0x003c, "00203a0a4e4f4e20545552424f2054595045"),
            (
                0x003c,
                "0000080006000900020009000100090003000c0053000c001100000000000000",
            ),
            (0x001c, "40011800000044000100002061"),
            (0x001c, "40011900000045000100002061"),
        ];
        let input = records.map(|(id, bytes)| (id, hex::decode(bytes).unwrap()));
        let result = run(&input, false, &Limits::default()).unwrap();
        assert_eq!(result.unsupported_notes, 0);
        assert_eq!(result.comments.len(), 2);
        assert_eq!(result.comments[0].address.to_string(), "Y321");
        assert_eq!(result.comments[1].address.to_string(), "Z321");
        assert!(
            result
                .comments
                .iter()
                .all(|n| n.comment.author.as_deref() == Some(" ")
                    && n.comment.text == " :\nNON TURBO TYPE")
        );
        assert_eq!(result.consumed_txo_offsets, BTreeSet::from([2, 8]));
    }

    #[test]
    fn biff8_opaque_objects_do_not_claim_a_comment_identity_or_reject_cells() {
        // Original unrelated older OBJ forms from public 43493.xls and
        // OddStyleRecord.xls. Neither workbook contains NOTE comments.
        for object in [
            "010000000100010002040200000008000000180000040800000000000000000000001105000000010000",
            "0100000008000100160601000000000000000200e2010400550000000000000000000809010008ff00000000090000000000000000000100000000000000",
        ] {
            let object = hex::decode(object).unwrap();
            let result = run(&[(0x005d, object.clone())], false, &Limits::default()).unwrap();
            assert_eq!(result.observed_notes, 0);
            assert!(result.comments.is_empty());
            let result = run(
                &[
                    (0x005d, obj(1)),
                    (0x01b6, biff8_txo(0, 0)),
                    (0x005d, object),
                    (0x001c, biff8_note(1, 0, 0, "a", false)),
                ],
                false,
                &Limits::default(),
            )
            .unwrap();
            assert_eq!(result.unsupported_notes, 1);
            assert!(result.comments.is_empty());
            assert!(result.consumed_txo_offsets.is_empty());
        }
        // An explicit FtCmo header still requires its complete common body.
        assert!(run(&[(0x005d, vec![0x15, 0, 18, 0])], false, &Limits::default()).is_err());
        let mut broken = obj(1);
        broken[24] = 21;
        assert!(run(&[(0x005d, broken)], false, &Limits::default()).is_err());
    }

    #[test]
    fn biff8_empty_authors_accept_the_independently_verified_double_padding() {
        // Exact NOTE from public Apache POI 47251_1.xls at Workbook byte22021.
        // Apache POI NoteRecord explicitly handles its double-padded empty author.
        let note = hex::decode("07000b00000010270000000000").unwrap();
        let input = [
            (0x005d, obj(10000)),
            (0x01b6, biff8_txo(0, 0)),
            (0x001c, note.clone()),
        ];
        let result = run(&input, false, &Limits::default()).unwrap();
        assert_eq!(result.comments[0].address.to_string(), "L8");
        assert_eq!(result.comments[0].comment.author.as_deref(), Some(""));
        let mut extra = note;
        extra.push(0);
        assert!(run(&[(0x001c, extra)], false, &Limits::default()).is_err());
        let mut nonempty = biff8_note(1, 0, 0, "a", false);
        nonempty.push(0);
        assert!(run(&[(0x001c, nonempty)], false, &Limits::default()).is_err());
    }

    #[test]
    fn biff8_unowned_continue_interrupts_a_pending_object() {
        let result = run(
            &[
                (0x005d, obj(1)),
                (0x003c, vec![0xff; 8]),
                (0x01b6, biff8_txo(0, 0)),
                (0x001c, biff8_note(1, 0, 0, "a", false)),
            ],
            false,
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(result.unsupported_notes, 1);
        assert!(result.comments.is_empty());
        assert!(result.consumed_txo_offsets.is_empty());
    }

    #[test]
    fn biff8_preserves_unicode_authors_raw_line_endings_and_encoding_transitions() {
        for author in ["작성자😀", ""] {
            let input = [
                (0x005d, obj(2)),
                (0x01b6, biff8_txo(9, 16)),
                (0x003c, vec![0, b'A', 0xe9]),
                // A surrogate pair may split across physical records, but each
                // UTF-16 code unit must fit its own physical record.
                (0x003c, vec![1, 0, 0xd8]),
                (0x003c, vec![1, 0, 0xdc, 0x00, 0xac]),
                (0x003c, vec![0, b'\r', b'\n', b'\r', b'\n']),
                (0x003c, vec![0xff; 3]),
                (0x003c, vec![0xfe; 13]),
                (0x001c, biff8_note(2, 65535, 255, author, true)),
            ];
            let result = run(&input, false, &Limits::default()).unwrap();
            assert_eq!(result.comments[0].address.to_string(), "IV65536");
            assert_eq!(result.comments[0].comment.author.as_deref(), Some(author));
            assert_eq!(result.comments[0].comment.text, "Aé𐀀가\r\n\r\n");
        }
        let input = [
            (0x005d, obj(1)),
            (0x01b6, biff8_txo(1, 16)),
            (0x003c, wide_segment("가")),
            (0x003c, vec![0; 16]),
            (0x001c, biff8_note(1, 0, 0, "José", false)),
        ];
        let result = run(&input, false, &Limits::default()).unwrap();
        assert_eq!(result.comments[0].comment.author.as_deref(), Some("José"));
    }

    #[test]
    fn biff8_formatting_continuations_have_no_character_flags() {
        for split in 0..=24 {
            let input = [
                (0x005d, obj(1)),
                (0x01b6, biff8_txo(1, 24)),
                (0x003c, vec![0, b'x']),
                (0x003c, vec![0xff; split]),
                (0x003c, vec![0xfe; 24 - split]),
                (0x001c, biff8_note(1, 0, 0, "a", false)),
            ];
            // The final eight-byte TxOLastRun must fit the last owned
            // CONTINUE. Records after all declared bytes are separate data.
            let result = run(&input, false, &Limits::default());
            if (17..24).contains(&split) {
                assert!(result.is_err());
            } else {
                assert_eq!(result.unwrap().comments[0].comment.text, "x");
            }
        }
    }

    #[test]
    fn biff8_maximum_text_and_large_formatting_span_physical_records() {
        let body = "a".repeat(u16::MAX as usize);
        let mut input = vec![(0x005d, obj(1)), (0x01b6, biff8_txo(u16::MAX, 16448))];
        for bytes in body.as_bytes().chunks(8223) {
            let mut part = vec![0];
            part.extend_from_slice(bytes);
            input.push((0x003c, part));
        }
        input.push((0x003c, vec![0xff; 8224]));
        input.push((0x003c, vec![0xfe; 8224]));
        input.push((0x001c, biff8_note(1, 0, 0, "a", false)));
        let result = run(&input, false, &Limits::default()).unwrap();
        assert_eq!(result.comments[0].comment.text, body);
        assert_eq!(result.unsupported_notes, 0);
    }

    #[test]
    fn biff8_empty_text_requires_no_continuation_or_formatting() {
        let input = [
            (0x005d, obj(1)),
            (0x01b6, biff8_txo(0, 0)),
            (0x001c, biff8_note(1, 0, 0, "a", false)),
        ];
        assert_eq!(
            run(&input, false, &Limits::default()).unwrap().comments[0]
                .comment
                .text,
            ""
        );
    }

    #[test]
    fn biff8_rejects_truncated_headers_invalid_units_and_wrong_continuation_phases() {
        let valid = [
            (0x005d, obj(1)),
            (0x01b6, biff8_txo(1, 16)),
            (0x003c, wide_segment("가")),
            (0x003c, vec![0; 16]),
            (0x001c, biff8_note(1, 0, 0, "a", false)),
        ];
        for end in 0..18 {
            let mut input = valid.clone();
            input[1].1.truncate(end);
            assert!(run(&input, false, &Limits::default()).is_err());
        }
        for end in 0..valid[4].1.len() - 1 {
            let mut input = valid.clone();
            input[4].1.truncate(end);
            assert!(run(&input, false, &Limits::default()).is_err());
        }
        for (index, payload) in [
            (1, biff8_txo(1, 0)),
            (1, biff8_txo(1, 15)),
            (1, biff8_txo(1, 17)),
            (1, biff8_txo(0, 16)),
            (2, vec![]),
            (2, vec![1, 0]),
            (2, vec![1, 0, 0xd8]),
            (2, vec![0, b'a', b'b']),
            // Text and formatting sharing one record cannot be reclassified.
            (2, vec![0; 18]),
            (3, vec![0; 15]),
            (3, vec![0; 17]),
            (4, biff8_note(1, 0, 256, "a", false)),
        ] {
            let mut input = valid.clone();
            input[index].1 = payload;
            assert!(
                run(&input, false, &Limits::default()).is_err(),
                "case {index}: {:?}",
                input[index].1
            );
        }
        for remove in [2, 3] {
            let mut input = valid.to_vec();
            input.remove(remove);
            assert!(run(&input, false, &Limits::default()).is_err());
        }
    }

    #[test]
    fn biff8_duplicate_text_after_continuations_remains_unresolved() {
        let result = run(
            &[
                (0x005d, obj(1)),
                (0x01b6, biff8_txo(1, 16)),
                (0x003c, vec![0, b'a']),
                (0x003c, vec![0; 16]),
                (0x01b6, biff8_txo(0, 0)),
                (0x001c, biff8_note(1, 0, 0, "a", false)),
            ],
            false,
            &Limits::default(),
        )
        .unwrap();
        assert!(result.comments.is_empty());
        assert!(result.consumed_txo_offsets.is_empty());
        assert_eq!(result.unsupported_notes, 1);
    }

    #[test]
    fn biff8_nested_substreams_cannot_supply_text_or_continuations() {
        let input = [
            (0x005d, obj(1)),
            (0x0809, vec![]),
            (0x0809, vec![]),
            (0x005d, obj(1)),
            (0x01b6, biff8_txo(0, 0)),
            (0x001c, biff8_note(1, 0, 0, "nested", false)),
            (0x000a, vec![]),
            (0x000a, vec![]),
            (0x01b6, biff8_txo(0, 0)),
            (0x001c, biff8_note(1, 0, 0, "outer", false)),
        ];
        let result = run(&input, false, &Limits::default()).unwrap();
        assert_eq!(result.observed_notes, 1);
        assert_eq!(result.unsupported_notes, 1);
        assert!(result.comments.is_empty());
        let input = [
            (0x005d, obj(1)),
            (0x01b6, biff8_txo(1, 16)),
            (0x0809, vec![]),
            (0x003c, vec![0, b'a']),
            (0x003c, vec![0; 16]),
            (0x000a, vec![]),
            (0x001c, biff8_note(1, 0, 0, "outer", false)),
        ];
        assert!(run(&input, false, &Limits::default()).is_err());
    }

    #[test]
    fn biff8_author_and_text_obey_string_model_and_comment_budgets() {
        let input = [
            (0x005d, obj(1)),
            (0x01b6, biff8_txo(1, 16)),
            (0x003c, wide_segment("가")),
            (0x003c, vec![0; 16]),
            (0x001c, biff8_note(1, 0, 0, "a", false)),
        ];
        for limits in [
            Limits {
                max_string_bytes: 2,
                ..Limits::default()
            },
            Limits {
                max_decoded_text_bytes: 3,
                ..Limits::default()
            },
            Limits {
                max_cells: 0,
                ..Limits::default()
            },
            Limits {
                max_processing_millis: 0,
                ..Limits::default()
            },
        ] {
            assert!(run(&input, false, &limits).is_err());
        }
    }

    #[test]
    fn unresolved_diagnostics_count_toward_aggregate_text_budget() {
        let limits = Limits {
            max_decoded_text_bytes: 150,
            ..Limits::default()
        };
        assert!(run(&[(0x001c, note(1, 0, 0, "a"))], true, &limits).is_ok());
        assert!(
            run(
                &[(0x001c, note(1, 0, 0, "a")), (0x001c, note(2, 0, 1, "a"))],
                true,
                &limits
            )
            .is_err()
        );
    }
}
