//! Pictures in BIFF8 and Cell8 OfficeArt drawings (MS-ODRAW).
//!
//! The workbook globals keep the picture store in MSODRAWINGGROUP records.
//! Each worksheet keeps its shapes in MSODRAWING records. A shape refers to a
//! store entry with the `pib` property. This reader keeps the shape name, the
//! alternative text, the saved visibility and the anchor cells. It does not
//! read geometry, crop, rotation or other picture formatting.
//!
//! A damaged drawing does not stop the workbook extraction. The reader then
//! adds a warning diagnostic and keeps the pictures that it could read.

use super::{
    Budget, cfb, comments, diagnostic,
    drawing_text::{TextLocation, is_shape_textbox_marker, is_textbox_marker},
    globals, is_raw_biff,
    record::{Record, malformed, read_u16, read_u32},
};
use crate::{
    address::{CellAddress, CellRange},
    images::{StoredPicture, describe, inherit_hidden},
    limits::Limits,
    model::{ImageFormat, ImageSource, Severity, Sheet, SheetImage},
    package::PackageError,
};
use std::{collections::BTreeMap, io::Read, time::Instant};

const MSODRAWINGGROUP: u16 = 0x00eb;
const MSODRAWING: u16 = 0x00ec;
const CONTINUE: u16 = 0x003c;

const DGG_CONTAINER: u16 = 0xf000;
const BSTORE_CONTAINER: u16 = 0xf001;
const DG_CONTAINER: u16 = 0xf002;
const SPGR_CONTAINER: u16 = 0xf003;
/// Real drawings nest groups a few levels deep; the cap keeps a crafted
/// drawing from exhausting the stack.
const MAX_GROUP_DEPTH: usize = 64;
const SP_CONTAINER: u16 = 0xf004;
const BSE: u16 = 0xf007;
const BMP_FILE_HEADER: usize = 14;
const PICT_FILE_HEADER: usize = 512;
const PRIMARY_OPT: u16 = 0xf00b;
const CLIENT_TEXTBOX: u16 = 0xf00d;
const CLIENT_ANCHOR: u16 = 0xf010;
const SECONDARY_OPT: u16 = 0xf121;
const TERTIARY_OPT: u16 = 0xf122;
/// Record types of the picture (BLIP) records, which a store entry wraps.
const BLIP_KINDS: std::ops::RangeInclusive<u16> = 0xf018..=0xf117;

/// Join OfficeArt payloads outside nested substreams such as embedded charts.
/// BIFF8 interleaves TXO text and formatting with OfficeArt continuations.
fn joined(
    records: &[Record<'_>],
    id: u16,
    text_locations: &[TextLocation],
    biff8_budget: Option<&Budget<'_>>,
) -> Result<(Vec<u8>, BTreeMap<usize, usize>), PackageError> {
    let mut output = Vec::new();
    let mut textbox_indices = BTreeMap::new();
    let mut previous = 0u16;
    let mut depth = 0usize;
    let mut txo_end = 0;
    // The globals slice starts with its own BOF. It is not a nested substream.
    let records = match records.first() {
        Some(first) if first.id == 0x0809 => &records[1..],
        _ => records,
    };
    for (index, record) in records.iter().enumerate() {
        if index < txo_end {
            continue;
        }
        if record.id == 0x01b6
            && depth == 0
            && previous == id
            && let Some(budget) = biff8_budget
        {
            match comments::biff8_txo_end(records, index, budget) {
                Ok(end) => {
                    txo_end = end;
                    continue;
                }
                Err(PackageError::MalformedPackage(_)) => {}
                Err(error) => return Err(error),
            }
        }
        let textbox = if depth == 0
            && !text_locations.is_empty()
            && is_shape_textbox_marker(records, index)
        {
            let offset = records[index + 1].offset;
            text_locations
                .binary_search_by_key(&offset, |location| location.txo_offset)
                .ok()
        } else {
            None
        };
        if let Some(text_index) = textbox {
            textbox_indices.insert(output.len(), text_index);
        }
        let standalone_textbox = biff8_budget.is_some()
            && depth == 0
            && !output.is_empty()
            && is_textbox_marker(records, index);
        match record.id {
            0x0809 => depth += 1,
            0x000a if depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            kind if kind == id => output.extend_from_slice(record.data),
            CONTINUE if previous == id || textbox.is_some() || standalone_textbox => {
                output.extend_from_slice(record.data)
            }
            _ => {}
        }
        if standalone_textbox {
            previous = id;
        } else if record.id != CONTINUE {
            previous = record.id;
        }
    }
    Ok((output, textbox_indices))
}

/// One OfficeArt record header and the location of its body in a buffer.
#[derive(Debug, Clone, Copy)]
struct ArtRecord {
    version: u16,
    instance: u16,
    kind: u16,
    body: usize,
    end: usize,
}

/// Read the OfficeArt record headers in `buffer[start..end]`, without descending.
/// A record that extends past `end` stops the walk after earlier records.
fn art_records(
    buffer: &[u8],
    start: usize,
    end: usize,
) -> impl Iterator<Item = Result<ArtRecord, String>> {
    let mut at = start;
    std::iter::from_fn(move || {
        if at == end {
            return None;
        }
        let record = art_record(buffer, at, end);
        at = record.as_ref().map_or(end, |record| record.end);
        Some(record)
    })
}

fn art_record(buffer: &[u8], at: usize, end: usize) -> Result<ArtRecord, String> {
    let header = buffer[at..end]
        .first_chunk::<8>()
        .ok_or_else(|| format!("truncated OfficeArt record header at byte {at}"))?;
    let version_instance = u16::from_le_bytes([header[0], header[1]]);
    let kind = u16::from_le_bytes([header[2], header[3]]);
    let length = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    let body = at + header.len();
    let record_end = body
        .checked_add(length as usize)
        .filter(|record_end| *record_end <= end)
        .ok_or_else(|| {
            format!("OfficeArt record 0x{kind:04x} at byte {at} extends past its container")
        })?;
    Ok(ArtRecord {
        version: version_instance & 0x000f,
        instance: version_instance >> 4,
        kind,
        body,
        end: record_end,
    })
}

/// The picture records of the store in a drawing group buffer, in store order.
/// An entry is `None` when it stores no picture in the drawing group (for
/// example, an empty or delayed entry).
fn picture_store(group: &[u8]) -> Result<Vec<Option<ArtRecord>>, String> {
    let mut entries = Vec::new();
    for container in art_records(group, 0, group.len()) {
        let container = container?;
        if container.kind != DGG_CONTAINER || container.version != 0xf {
            continue;
        }
        for store in art_records(group, container.body, container.end) {
            let store = store?;
            if store.kind != BSTORE_CONTAINER || store.version != 0xf {
                continue;
            }
            for entry in art_records(group, store.body, store.end) {
                let entry = entry?;
                match entry.kind {
                    BSE => {
                        let name_length = usize::from(*group.get(entry.body + 33).unwrap_or(&0));
                        let blip_start = entry.body + 36 + name_length;
                        let blip = if blip_start + 8 <= entry.end {
                            art_records(group, blip_start, entry.end)
                                .next()
                                .transpose()?
                                .filter(|record| BLIP_KINDS.contains(&record.kind))
                        } else {
                            None
                        };
                        entries.push(blip);
                    }
                    // A store can also hold a picture record directly.
                    kind if BLIP_KINDS.contains(&kind) => entries.push(Some(entry)),
                    _ => {}
                }
            }
        }
    }
    Ok(entries)
}

/// Decode one picture record into ordinary file bytes.
fn decode_blip(
    group: &[u8],
    blip: ArtRecord,
    limits: &Limits,
) -> Result<(ImageFormat, Vec<u8>), String> {
    const PART_LIMIT: &str = "decoded OfficeArt picture exceeds the part byte limit";
    let body = &group[blip.body..blip.end];
    let identifiers = if blip.instance & 1 == 1 { 32 } else { 16 };
    let metafile = match blip.kind {
        0xf01a => Some(ImageFormat::Emf),
        0xf01b => Some(ImageFormat::Wmf),
        0xf01c => Some(ImageFormat::Pict),
        _ => None,
    };
    if let Some(format) = metafile {
        let header = body
            .get(identifiers..identifiers + 34)
            .ok_or("truncated OfficeArt metafile header")?;
        let compressed = header[32] == 0x00;
        let data = &body[identifiers + 34..];
        // A PICT file on disk starts with a 512-byte application header.
        let file_header = if format == ImageFormat::Pict {
            PICT_FILE_HEADER
        } else {
            0
        };
        let data_limit = limits
            .max_part_bytes
            .checked_sub(file_header as u64)
            .ok_or(PART_LIMIT)?;
        let mut output = vec![0; file_header];
        if compressed {
            flate2::read::ZlibDecoder::new(data)
                .take(data_limit.saturating_add(1))
                .read_to_end(&mut output)
                .map_err(|error| format!("invalid compressed OfficeArt metafile: {error}"))?;
            if output.len() as u64 > limits.max_part_bytes {
                return Err(PART_LIMIT.into());
            }
        } else {
            if data.len() as u64 > data_limit {
                return Err(PART_LIMIT.into());
            }
            output.extend_from_slice(data);
        }
        return Ok((format, output));
    }
    let data = body
        .get(identifiers + 1..)
        .ok_or("truncated OfficeArt bitmap picture")?;
    let format = match blip.kind {
        0xf01d | 0xf02a => ImageFormat::Jpeg,
        0xf01e => ImageFormat::Png,
        0xf01f => ImageFormat::Bmp,
        0xf029 => ImageFormat::Tiff,
        _ => ImageFormat::Unknown,
    };
    let file_header = if format == ImageFormat::Bmp {
        BMP_FILE_HEADER
    } else {
        0
    };
    if (data.len() as u64).saturating_add(file_header as u64) > limits.max_part_bytes {
        return Err(PART_LIMIT.into());
    }
    if format == ImageFormat::Bmp {
        return Ok((format, dib_to_bmp(data)?));
    }
    Ok((format, data.to_vec()))
}

/// Add the 14-byte BITMAPFILEHEADER to a device-independent bitmap.
fn dib_to_bmp(dib: &[u8]) -> Result<Vec<u8>, String> {
    const TRUNCATED: &str = "truncated DIB header";
    let u16_at = |at| read_u16(dib, at).map_err(|_| TRUNCATED);
    let u32_at = |at| read_u32(dib, at).map_err(|_| TRUNCATED);
    let header = u32_at(0)? as usize;
    let mut palette = 0usize;
    if header >= 40 {
        let bit_count = u16_at(14)?;
        let compression = u32_at(16)?;
        let used = u32_at(32)? as usize;
        palette = if used != 0 {
            used.min(256)
        } else if bit_count <= 8 {
            1usize << bit_count
        } else {
            0
        } * 4;
        if header == 40 && matches!(compression, 3 | 6) {
            palette += if compression == 3 { 12 } else { 16 };
        }
    } else if header == 12 {
        let bit_count = u16_at(10)?;
        if bit_count <= 8 {
            palette = (1usize << bit_count) * 3;
        }
    }
    let offset = header
        .checked_add(palette)
        .filter(|&offset| header >= 12 && offset <= dib.len())
        .ok_or(TRUNCATED)?;
    let total = dib.len() as u64 + BMP_FILE_HEADER as u64;
    let total = u32::try_from(total).map_err(|_| "DIB is too large for a BMP file")?;
    let offset = offset as u32 + BMP_FILE_HEADER as u32;
    let mut file = Vec::with_capacity(total as usize);
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&total.to_le_bytes());
    file.extend_from_slice(&[0, 0, 0, 0]);
    file.extend_from_slice(&offset.to_le_bytes());
    file.extend_from_slice(dib);
    Ok(file)
}

/// The decoded picture store of one workbook.
pub(crate) struct PictureStore {
    group: Vec<u8>,
    entries: Result<Vec<Option<ArtRecord>>, String>,
    decoded: BTreeMap<u32, Result<StoredPicture, String>>,
    /// Bytes decoded so far; bounded by the expanded-byte limit.
    expanded: u64,
}

impl PictureStore {
    pub(super) fn new(global_records: &[Record<'_>]) -> Result<Self, PackageError> {
        let (group, _) = joined(global_records, MSODRAWINGGROUP, &[], None)?;
        let entries = picture_store(&group);
        Ok(Self {
            group,
            entries,
            decoded: BTreeMap::new(),
            expanded: 0,
        })
    }

    /// Read the picture store from BIFF8 or Cell8 workbook bytes (a compound
    /// file or a raw Workbook stream).
    pub(crate) fn open(bytes: &[u8], limits: &Limits) -> Result<Self, PackageError> {
        let started = Instant::now();
        let container;
        let stream: &[u8] = if is_raw_biff(bytes) {
            bytes
        } else {
            container = cfb::extract_workbook_stream(bytes, limits)?;
            &container.bytes
        };
        let (_, records, global_end) = globals(stream, limits, started)?;
        Self::new(&records[..global_end])
    }

    /// The bytes of store entry `index` (one-based).
    pub(crate) fn read(&self, index: u32, limits: &Limits) -> Result<Vec<u8>, PackageError> {
        self.entry_bytes(index, limits)
            .map(|(_, bytes)| bytes)
            .map_err(malformed)
    }

    fn entry_bytes(&self, index: u32, limits: &Limits) -> Result<(ImageFormat, Vec<u8>), String> {
        let entries = self.entries.as_ref().map_err(Clone::clone)?;
        let blip = index
            .checked_sub(1)
            .and_then(|i| entries.get(i as usize))
            .ok_or_else(|| format!("picture store has no entry {index}"))?
            .ok_or_else(|| format!("picture store entry {index} has no stored picture"))?;
        decode_blip(&self.group, blip, limits)
    }

    fn decode(&mut self, index: u32, limits: &Limits) -> Result<StoredPicture, String> {
        if let Some(result) = self.decoded.get(&index) {
            return result.clone();
        }
        let result = self.entry_bytes(index, limits).and_then(|(format, bytes)| {
            self.expanded = self.expanded.saturating_add(bytes.len() as u64);
            if self.expanded > limits.max_expanded_bytes {
                return Err("decoded pictures exceed the expanded byte limit".into());
            }
            Ok(describe(&bytes, format))
        });
        self.decoded.insert(index, result.clone());
        result
    }
}

/// Saved shape properties. `picture` is the one-based store entry.
#[derive(Default)]
struct Shape {
    picture: u32,
    textbox: Option<usize>,
    name: Option<String>,
    description: Option<String>,
    hidden: Option<bool>,
    anchor: Option<CellRange>,
}

pub(super) fn extract_sheet(
    sheet_records: &[Record<'_>],
    cell8: bool,
    stream_name: &str,
    store: &mut PictureStore,
    text_locations: &[TextLocation],
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    let (drawing, textbox_indices) = joined(
        sheet_records,
        MSODRAWING,
        text_locations,
        (!cell8).then_some(&*budget),
    )?;
    if drawing.is_empty() {
        return Ok(());
    }
    let mut walk = Walk {
        buffer: &drawing,
        cell8,
        budget,
        textbox_indices: &textbox_indices,
        shapes: Vec::new(),
    };
    let walked = walk.containers(0, drawing.len(), None, None, 0);
    let shapes = walk.shapes;
    match walked {
        Ok(()) => {}
        Err(PackageError::MalformedPackage(message)) => {
            sheet.diagnostics.push(diagnostic(
                "legacy_image_drawing_unreadable",
                Severity::Warning,
                stream_name,
                format!(
                    "Worksheet drawing records are damaged; pictures after the damage are not read: {message}"
                ),
                budget,
            )?);
        }
        Err(error) => return Err(error),
    }
    for shape in shapes {
        if let Some(index) = shape.textbox
            && (shape.anchor.is_some() || shape.name.is_some() || shape.hidden.is_some())
        {
            let text = &mut sheet.drawing_text[index];
            if let Some(name) = &shape.name {
                budget.text(name)?;
            }
            text.name.clone_from(&shape.name);
            text.anchor = shape.anchor;
            text.hidden = shape.hidden;
            let location = text_locations[index];
            let message = format!(
                "Drawing text at Workbook byte {} is associated with its saved OfficeArt shape",
                location.txo_offset
            );
            budget.text(&message)?;
            sheet.diagnostics[location.diagnostic_index].message = message;
        }
        if shape.picture == 0 {
            continue;
        }
        let texts = [shape.name.as_deref(), shape.description.as_deref()];
        for text in texts.into_iter().flatten().chain([stream_name]) {
            budget.text(text)?;
        }
        let mut image = SheetImage {
            name: shape.name,
            description: shape.description,
            hidden: shape.hidden,
            anchor: shape.anchor,
            drawing_part: stream_name.to_owned(),
            ..SheetImage::default()
        };
        match store.decode(shape.picture, budget.limits) {
            Ok(stored) => {
                stored.record(&mut image);
                image.source = ImageSource::Store {
                    index: shape.picture,
                };
            }
            Err(message) => sheet.diagnostics.push(diagnostic(
                "legacy_image_unavailable",
                Severity::Warning,
                stream_name,
                format!(
                    "A picture refers to store entry {}, but its bytes are not available: {message}",
                    shape.picture
                ),
                budget,
            )?),
        }
        sheet.images.push(image);
    }
    Ok(())
}

struct Walk<'a, 'b> {
    buffer: &'a [u8],
    cell8: bool,
    budget: &'a mut Budget<'b>,
    textbox_indices: &'a BTreeMap<usize, usize>,
    shapes: Vec<Shape>,
}

impl Walk<'_, '_> {
    /// Walk containers. A group's own anchor applies to its child shapes,
    /// which store only group-relative child anchors, and a hidden group hides
    /// them. Damage gives [`PackageError::MalformedPackage`]; any other error
    /// is a limit.
    fn containers(
        &mut self,
        start: usize,
        end: usize,
        group_anchor: Option<CellRange>,
        group_hidden: Option<bool>,
        depth: usize,
    ) -> Result<(), PackageError> {
        if depth > MAX_GROUP_DEPTH {
            return Err(PackageError::MalformedPackage(format!(
                "OfficeArt groups nest deeper than {MAX_GROUP_DEPTH} levels"
            )));
        }
        let (mut group_anchor, mut group_hidden) = (group_anchor, group_hidden);
        let mut first_in_group = true;
        for record in art_records(self.buffer, start, end) {
            let record = record.map_err(PackageError::MalformedPackage)?;
            self.budget.time()?;
            match (record.kind, record.version) {
                (DG_CONTAINER, 0xf) => {
                    self.containers(record.body, record.end, None, None, depth + 1)?
                }
                (SPGR_CONTAINER, 0xf) => self.containers(
                    record.body,
                    record.end,
                    group_anchor,
                    group_hidden,
                    depth + 1,
                )?,
                (SP_CONTAINER, 0xf) => {
                    let mut shape = self.shape(record)?;
                    shape.hidden = inherit_hidden(group_hidden, shape.hidden);
                    if first_in_group {
                        // The first shape of a group is the group shape itself.
                        if shape.anchor.is_some() {
                            group_anchor = shape.anchor;
                        }
                        group_hidden = shape.hidden;
                    }
                    first_in_group = false;
                    if shape.anchor.is_none() {
                        shape.anchor = group_anchor;
                    }
                    if shape.picture != 0 || shape.textbox.is_some() {
                        self.budget.metadata_item()?;
                        self.shapes.push(shape);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn shape(&self, container: ArtRecord) -> Result<Shape, PackageError> {
        let mut shape = Shape::default();
        let mut textbox_count = 0;
        for record in art_records(self.buffer, container.body, container.end) {
            let record = record.map_err(PackageError::MalformedPackage)?;
            let body = &self.buffer[record.body..record.end];
            match record.kind {
                PRIMARY_OPT | SECONDARY_OPT | TERTIARY_OPT => {
                    properties(body, record.instance, &mut shape)
                }
                CLIENT_ANCHOR => shape.anchor = anchor(body, self.cell8),
                CLIENT_TEXTBOX => {
                    textbox_count += 1;
                    shape.textbox = self.textbox_indices.get(&(record.body - 8)).copied();
                }
                _ => {}
            }
        }
        if textbox_count != 1 {
            shape.textbox = None;
        }
        Ok(shape)
    }
}

fn properties(body: &[u8], count: u16, shape: &mut Shape) {
    let count = usize::from(count);
    let Some(table_end) = count.checked_mul(6).filter(|end| *end <= body.len()) else {
        return;
    };
    let mut complex_at = table_end;
    for index in 0..count {
        let at = index * 6;
        let (Ok(id), Ok(value)) = (read_u16(body, at), read_u32(body, at + 2)) else {
            return;
        };
        let property = id & 0x3fff;
        let complex = id & 0x8000 != 0;
        let blip_reference = id & 0x4000 != 0;
        let data = if complex {
            let start = complex_at;
            complex_at = complex_at.saturating_add(value as usize);
            body.get(start..complex_at.min(body.len()))
        } else {
            None
        };
        match property {
            0x0104 if blip_reference && !complex && value != 0 => shape.picture = value,
            0x0380 => shape.name = data.and_then(utf16z),
            0x0381 => shape.description = data.and_then(utf16z),
            0x03bf
                // Group shape Boolean properties: fUsefHidden is bit 17, fHidden is bit 1.
                if value & (1 << 17) != 0 => {
                    shape.hidden = Some(value & (1 << 1) != 0);
                }
            _ => {}
        }
    }
}

fn utf16z(bytes: &[u8]) -> Option<String> {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    let text = String::from_utf16(&units).ok()?;
    (!text.trim().is_empty()).then_some(text)
}

/// OfficeArtClientAnchorSheet: BIFF8 uses 16-bit rows (18 bytes); Cell8 uses
/// 32-bit rows (22 bytes). Offsets inside the cells are not kept.
pub(super) fn anchor(body: &[u8], cell8: bool) -> Option<CellRange> {
    let u16_at = |at| read_u16(body, at).ok().map(u32::from);
    let u32_at = |at| read_u32(body, at).ok();
    let (left, top, right, bottom) = if cell8 && body.len() >= 22 {
        (u16_at(2)?, u32_at(6)?, u16_at(12)?, u32_at(16)?)
    } else if body.len() >= 18 {
        (u16_at(2)?, u16_at(6)?, u16_at(10)?, u16_at(14)?)
    } else {
        return None;
    };
    let start = CellAddress::from_zero_based(top, left).ok()?;
    let end = CellAddress::from_zero_based(bottom, right).ok()?;
    CellRange::new(start, end).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn biff8_drawing_fixture() -> Vec<u8> {
        let fixture = include_bytes!("../../../../fixtures/hancell/drawings-biff8.xls");
        super::super::cfb::extract_workbook_stream(fixture, &Limits::default())
            .unwrap()
            .bytes
    }

    #[test]
    fn biff8_drawing_framing_survives_txo_continuations() {
        let limits = Limits::default();
        let input = biff8_drawing_fixture();
        for empty_text in [false, true] {
            let mut workbook = input.clone();
            if empty_text {
                assert_eq!(&workbook[4318..4320], &MSODRAWING.to_le_bytes());
                assert_eq!(&workbook[4330..4332], &0x01b6u16.to_le_bytes());
                workbook[4318..4320].copy_from_slice(&CONTINUE.to_le_bytes());
                workbook[4344..4348].fill(0);
                workbook.drain(4352..4413);
            } else {
                assert_eq!(&workbook[4413..4415], &MSODRAWING.to_le_bytes());
                workbook[4413..4415].copy_from_slice(&CONTINUE.to_le_bytes());
            }
            let result = crate::extract::extract_bytes(workbook, &limits).unwrap();
            let sheet = &result.sheets[0];
            assert_eq!(sheet.images.len(), 1);
            assert_eq!(sheet.images[0].anchor, Some("C20:C21".parse().unwrap()));
            assert_eq!(sheet.drawing_text.len(), if empty_text { 2 } else { 3 });
            let last = sheet.drawing_text.last().unwrap();
            assert_eq!(last.name.as_deref(), Some("Hidden Box"));
            assert_eq!(last.anchor, Some("D14:E16".parse().unwrap()));
            assert_eq!(last.hidden, Some(true));
        }
    }

    #[test]
    fn biff8_mixed_drawing_text_preserves_readable_boxes_and_reports_unresolved_ones() {
        use crate::model::CoverageStatus;

        let mut input = biff8_drawing_fixture();
        assert_eq!(&input[4330..4332], &0x01b6u16.to_le_bytes());
        input[4346..4348].copy_from_slice(&3u16.to_le_bytes());
        let workbook = crate::extract::extract_bytes(input, &Limits::default()).unwrap();
        assert_eq!(workbook.sheets[0].drawing_text.len(), 2);
        assert_eq!(workbook.sheets[0].images.len(), 1);
        let coverage = workbook
            .coverage
            .iter()
            .find(|entry| entry.feature == "drawing_text")
            .unwrap();
        assert_eq!(coverage.status, CoverageStatus::PresentButUnsupported);
    }

    #[test]
    fn cell8_anchors_use_32_bit_rows_and_short_anchors_are_ignored() {
        let mut cell8 = vec![0u8; 22];
        cell8[2..4].copy_from_slice(&7u16.to_le_bytes());
        cell8[6..10].copy_from_slice(&70_000u32.to_le_bytes());
        cell8[12..14].copy_from_slice(&9u16.to_le_bytes());
        cell8[16..20].copy_from_slice(&70_002u32.to_le_bytes());
        assert_eq!(anchor(&cell8, true), Some("H70001:J70003".parse().unwrap()));
        assert_eq!(anchor(&cell8[..17], true), None);
    }

    #[test]
    fn oversized_property_tables_are_ignored() {
        let mut table = Vec::new();
        table.extend_from_slice(&0x8380u16.to_le_bytes());
        table.extend_from_slice(&u32::MAX.to_le_bytes());
        let mut shape = Shape::default();
        properties(&table, 5, &mut shape);
        properties(&table, 1, &mut shape);
        assert_eq!(shape.name, None);
    }
}
