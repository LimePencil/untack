//! Sparse BIFF8 HLINK and HLINKTOOLTIP extraction. Targets are inert text.
//!
//! Record and string layouts: MS-XLS 2.4.140--141 and MS-OSHARED 2.3.7.
//! A source diagnostic retains physical payload hashes and stream offsets.
//! Cell8 HLINK records use a row32/row32/col16/col16 range prefix; the
//! standard moniker fields that follow use the shared serialization.
//! Cell8 tooltips remain unsupported. No genuine Cell8 hyperlink witness was
//! found in the available corpus; its authored tests are layout checks only.

use sha2::{Digest, Sha256};

use super::{
    Budget,
    record::{Record, malformed, read_u16, read_u32},
};
use crate::{
    address::{CellAddress, CellRange},
    limits::Limits,
    model::{Diagnostic, Hyperlink, Severity},
    package::PackageError,
};

const HLINK_CLSID: [u8; 16] = [
    0xd0, 0xc9, 0xea, 0x79, 0xf9, 0xba, 0xce, 0x11, 0x8c, 0x82, 0, 0xaa, 0, 0x4b, 0xa9, 0x0b,
];
const URL_CLSID: [u8; 16] = [
    0xe0, 0xc9, 0xea, 0x79, 0xf9, 0xba, 0xce, 0x11, 0x8c, 0x82, 0, 0xaa, 0, 0x4b, 0xa9, 0x0b,
];
const FILE_CLSID: [u8; 16] = [3, 3, 0, 0, 0, 0, 0, 0, 0xc0, 0, 0, 0, 0, 0, 0, 0x46];
const URL_SERIAL_CLSID: [u8; 16] = [
    0x79, 0x58, 0x81, 0xf4, 0x3b, 0x1d, 0x7f, 0x48, 0xaf, 0x2c, 0x82, 0x5d, 0xc4, 0x85, 0x27, 0x63,
];

#[derive(Default)]
pub(super) struct ExtractedHyperlinks {
    pub hyperlinks: Vec<Hyperlink>,
    pub diagnostics: Vec<Diagnostic>,
    pub observed_links: usize,
    pub unsupported_links: usize,
    pub observed_tooltips: usize,
    pub unsupported_tooltips: usize,
}

/// Preserve link ranges without creating cells or expanding their rectangles.
/// Tooltips must immediately follow their HLINK and repeat the same range.
pub(super) fn extract(
    records: &[Record<'_>],
    cell8: bool,
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<ExtractedHyperlinks, PackageError> {
    let mut result = ExtractedHyperlinks::default();
    let mut nested_depth = 0usize;
    let mut pending = None;
    for (index, record) in records.iter().copied().enumerate() {
        budget.time()?;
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
            0x01b8 => {
                result.observed_links += 1;
                Limits::check(
                    "legacy hyperlinks",
                    result.observed_links as u64,
                    budget.limits.max_cells,
                )?;
                let continued = records.get(index + 1).is_some_and(|r| r.id == 0x003c);
                let (link, unsupported) = if continued {
                    (
                        empty_link(hlink_range(record.data, cell8)?),
                        Some("continued HLINK payloads are unsupported"),
                    )
                } else {
                    parse_hlink(record.data, cell8, budget)?
                };
                let detail = format!(
                    "{} hyperlink range {}",
                    if cell8 { "Cell8" } else { "BIFF8" },
                    link.range,
                );
                result.diagnostics.push(source_diagnostic(
                    "legacy_hyperlink_source",
                    Severity::Info,
                    stream_name,
                    record,
                    &detail,
                    budget,
                )?);
                if let Some(reason) = unsupported {
                    result.unsupported_links += 1;
                    result.diagnostics.push(source_diagnostic(
                        "legacy_hyperlink_unsupported",
                        Severity::Warning,
                        stream_name,
                        record,
                        reason,
                        budget,
                    )?);
                }
                pending = Some(result.hyperlinks.len());
                result.hyperlinks.push(link);
            }
            0x0800 => {
                result.observed_tooltips += 1;
                Limits::check(
                    "legacy hyperlink tooltips",
                    result.observed_tooltips as u64,
                    budget.limits.max_cells,
                )?;
                let previous = pending.take();
                let reason = if cell8 {
                    Some("Cell8 HLINKTOOLTIP semantics are unsupported")
                } else {
                    let (range, tooltip) = parse_tooltip(record.data, budget)?;
                    match previous.and_then(|i| result.hyperlinks.get_mut(i)) {
                        Some(link) if link.range == range => {
                            link.tooltip = Some(tooltip);
                            result.diagnostics.push(source_diagnostic(
                                "legacy_hyperlink_tooltip_source",
                                Severity::Info,
                                stream_name,
                                record,
                                &format!("Hyperlink tooltip for range {range}"),
                                budget,
                            )?);
                            None
                        }
                        _ => Some(
                            "HLINKTOOLTIP has no immediately preceding HLINK with the same range",
                        ),
                    }
                };
                if let Some(reason) = reason {
                    result.unsupported_tooltips += 1;
                    result.diagnostics.push(source_diagnostic(
                        "legacy_hyperlink_tooltip_unresolved",
                        Severity::Warning,
                        stream_name,
                        record,
                        reason,
                        budget,
                    )?);
                }
            }
            _ => pending = None,
        }
    }
    Ok(result)
}

fn empty_link(range: CellRange) -> Hyperlink {
    Hyperlink {
        range,
        target: None,
        location: None,
        display: None,
        tooltip: None,
        relationship_id: None,
    }
}

fn biff_range(bytes: &[u8], at: usize) -> Result<CellRange, PackageError> {
    let first_row = read_u16(bytes, at)?;
    let last_row = read_u16(bytes, at + 2)?;
    let first_col = read_u16(bytes, at + 4)?;
    let last_col = read_u16(bytes, at + 6)?;
    if first_col > 255 || last_col > 255 {
        return Err(malformed("BIFF8 hyperlink column is out of range"));
    }
    let first = CellAddress::from_zero_based(first_row.into(), first_col.into())
        .map_err(|_| malformed("invalid hyperlink start address"))?;
    let last = CellAddress::from_zero_based(last_row.into(), last_col.into())
        .map_err(|_| malformed("invalid hyperlink end address"))?;
    CellRange::new(first, last).map_err(|_| malformed("reversed hyperlink range"))
}

fn hlink_range(bytes: &[u8], cell8: bool) -> Result<CellRange, PackageError> {
    if !cell8 {
        return biff_range(bytes, 0);
    }
    let first = CellAddress::from_zero_based(read_u32(bytes, 0)?, read_u16(bytes, 8)?.into())
        .map_err(|_| malformed("Cell8 hyperlink start is out of range"))?;
    let last = CellAddress::from_zero_based(read_u32(bytes, 4)?, read_u16(bytes, 10)?.into())
        .map_err(|_| malformed("Cell8 hyperlink end is out of range"))?;
    CellRange::new(first, last).map_err(|_| malformed("reversed Cell8 hyperlink range"))
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, size: usize) -> Result<&'a [u8], PackageError> {
        let end = self
            .at
            .checked_add(size)
            .ok_or_else(|| malformed("hyperlink field size overflow"))?;
        let bytes = self
            .bytes
            .get(self.at..end)
            .ok_or_else(|| malformed("truncated hyperlink field"))?;
        self.at = end;
        Ok(bytes)
    }

    fn u16(&mut self) -> Result<u16, PackageError> {
        read_u16(self.take(2)?, 0)
    }

    fn u32(&mut self) -> Result<u32, PackageError> {
        read_u32(self.take(4)?, 0)
    }

    fn string(&mut self, budget: &mut Budget<'_>) -> Result<String, PackageError> {
        let units = self.u32()? as usize;
        budget.string_bound(units)?;
        let size = units
            .checked_mul(2)
            .ok_or_else(|| malformed("hyperlink string size overflow"))?;
        terminated_unicode(self.take(size)?, budget)
    }
}

fn unicode(bytes: &[u8], budget: &mut Budget<'_>) -> Result<String, PackageError> {
    if !bytes.len().is_multiple_of(2) {
        return Err(malformed("odd hyperlink Unicode byte length"));
    }
    budget.string_bound(bytes.len() / 2)?;
    let mut text = String::new();
    for character in char::decode_utf16(
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes([b[0], b[1]])),
    ) {
        let character = character.map_err(|_| malformed("invalid hyperlink UTF-16"))?;
        if character == '\0' {
            return Err(malformed("embedded NUL in hyperlink string"));
        }
        let next = text.len() as u64 + character.len_utf8() as u64;
        Limits::check(
            "individual string bytes",
            next,
            budget.limits.max_string_bytes,
        )?;
        Limits::check(
            "decoded model text bytes",
            budget.text_bytes.saturating_add(next),
            budget.limits.max_decoded_text_bytes,
        )?;
        text.push(character);
    }
    budget.text(&text)?;
    Ok(text)
}

fn terminated_unicode(bytes: &[u8], budget: &mut Budget<'_>) -> Result<String, PackageError> {
    if bytes.len() < 2 || !bytes.ends_with(&[0, 0]) {
        return Err(malformed("unterminated hyperlink string"));
    }
    unicode(&bytes[..bytes.len() - 2], budget)
}

/// Unknown monikers remain an explicit partial hyperlink. Their opaque bytes
/// cannot establish the position of later fields, so those fields stay unset.
fn parse_hlink(
    bytes: &[u8],
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<(Hyperlink, Option<&'static str>), PackageError> {
    let mut link = empty_link(hlink_range(bytes, cell8)?);
    let mut reader = Reader {
        bytes,
        at: if cell8 { 12 } else { 8 },
    };
    if reader.take(16)? != HLINK_CLSID {
        return Ok((link, Some("unrecognized HLINK implementation CLSID")));
    }
    if reader.u32()? != 2 {
        return Ok((link, Some("unsupported HLINK serialization version")));
    }
    let flags = reader.u32()?;
    if cell8 && flags & 0x14 == 4 {
        // In Cell8, either display-name flag marks a length-bearing field,
        // unlike the shared specification's HasDisplayName bit. Its
        // site-only variant needs a native witness before selecting a layout.
        return Ok((
            link,
            Some("Cell8 site-only display-name serialization is unverified"),
        ));
    }
    // Reserved bits are explicitly ignored by MS-OSHARED. The saved-as-string
    // flag without a moniker, however, is an invalid known serialization.
    if flags & 0x100 != 0 && flags & 1 == 0 {
        return Err(malformed("HLINK string-moniker flag has no moniker"));
    }
    if flags & 0x10 != 0 {
        link.display = Some(reader.string(budget)?);
    }
    if flags & 0x80 != 0 {
        // The model has no target-frame property. Decode for validation and
        // budgeting; the original frame remains recoverable from source bytes.
        reader.string(budget)?;
    }
    let mut unsupported = None;
    if flags & 1 != 0 {
        if flags & 0x100 != 0 {
            link.target = Some(reader.string(budget)?);
        } else {
            match reader.take(16)? {
                moniker if moniker == URL_CLSID => {
                    let size = reader.u32()? as usize;
                    budget.string_bound(size / 2)?;
                    let data = reader.take(size)?;
                    if !size.is_multiple_of(2) {
                        return Err(malformed("odd URL moniker byte length"));
                    }
                    let end = data
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .position(|b| *b == [0, 0])
                        .ok_or_else(|| malformed("unterminated URL moniker"))?;
                    let end = (end + 1) * 2;
                    let tail = &data[end..];
                    if !tail.is_empty() {
                        if tail.len() != 24 {
                            return Err(malformed("invalid URL moniker tail length"));
                        }
                        if tail[..16] != URL_SERIAL_CLSID || read_u32(tail, 16)? != 0 {
                            unsupported = Some("unsupported URL moniker serialization extension");
                        }
                    }
                    link.target = Some(terminated_unicode(&data[..end], budget)?);
                }
                moniker if moniker == FILE_CLSID => {
                    match file_moniker(&mut reader, flags & 2 != 0, budget)? {
                        FileTarget::Decoded(target) => link.target = Some(target),
                        FileTarget::UndecodableAnsi => {
                            unsupported = Some("file moniker ANSI target encoding is unspecified");
                        }
                        FileTarget::Unsupported(reason) => return Ok((link, Some(reason))),
                    }
                }
                _ => return Ok((link, Some("unsupported HLINK moniker CLSID"))),
            }
        }
    }
    if flags & 8 != 0 {
        link.location = Some(reader.string(budget)?);
    }
    if flags & 0x20 != 0 {
        reader.take(16)?;
    }
    if flags & 0x40 != 0 {
        reader.take(8)?;
    }
    if reader.at != bytes.len() {
        unsupported = Some("HLINK has trailing bytes outside the verified serialization");
    }
    Ok((link, unsupported))
}

enum FileTarget {
    Decoded(String),
    UndecodableAnsi,
    Unsupported(&'static str),
}

fn file_moniker(
    reader: &mut Reader<'_>,
    absolute: bool,
    budget: &mut Budget<'_>,
) -> Result<FileTarget, PackageError> {
    let parents = reader.u16()? as usize;
    if absolute && parents != 0 {
        return Ok(FileTarget::Unsupported(
            "absolute file moniker has ambiguous parent-directory indicators",
        ));
    }
    let size = reader.u32()? as usize;
    if size == 0 || size > 32767 {
        return Err(malformed("invalid file moniker ANSI path length"));
    }
    budget.string_bound(size)?;
    let ansi = reader.take(size)?;
    if ansi.last() != Some(&0) || ansi[..size - 1].contains(&0) {
        return Err(malformed("invalid file moniker ANSI path terminator"));
    }
    reader.u16()?; // endServer: the original path, including UNC spelling, wins.
    let version = reader.u16()?;
    if version != 0xdead {
        return Ok(FileTarget::Unsupported(
            "unsupported file moniker serialization version",
        ));
    }
    reader.take(20)?; // Reserved fields MUST be ignored.
    let unicode_size = reader.u32()? as usize;
    let path = if unicode_size != 0 {
        let mut path_reader = Reader {
            bytes: reader.take(unicode_size)?,
            at: 0,
        };
        let unicode_bytes = path_reader.u32()? as usize;
        if path_reader.u16()? != 3 {
            return Ok(FileTarget::Unsupported(
                "unsupported file moniker Unicode key",
            ));
        }
        let path = unicode(path_reader.take(unicode_bytes)?, budget)?;
        if path_reader.at != unicode_size {
            return Err(malformed("inconsistent file moniker Unicode path size"));
        }
        path
    } else {
        let ansi = &ansi[..size - 1];
        if !ansi.is_ascii() {
            // MS-OSHARED does not declare the creator's ANSI encoding. Applying
            // the workbook code page could silently change an external target.
            return Ok(FileTarget::UndecodableAnsi);
        }
        String::from_utf8(ansi.to_vec()).expect("ASCII file path checked")
    };
    // cAnti instances of '..\\' are prepended only for a relative
    // hyperlink. These serialized indicators never access the filesystem.
    let prefix = parents
        .checked_mul(3)
        .ok_or_else(|| malformed("file moniker parent prefix overflow"))?;
    let total = prefix
        .checked_add(path.len())
        .ok_or_else(|| malformed("file moniker target size overflow"))?;
    Limits::check(
        "individual string bytes",
        total as u64,
        budget.limits.max_string_bytes,
    )?;
    // Charge the completed target before allocating a potentially long prefix.
    Limits::check(
        "decoded model text bytes",
        budget.text_bytes.saturating_add(total as u64),
        budget.limits.max_decoded_text_bytes,
    )?;
    let mut target = String::with_capacity(total);
    for _ in 0..parents {
        target.push_str("..\\");
    }
    target.push_str(&path);
    budget.text(&target)?;
    Ok(FileTarget::Decoded(target))
}

fn parse_tooltip(
    bytes: &[u8],
    budget: &mut Budget<'_>,
) -> Result<(CellRange, String), PackageError> {
    if read_u16(bytes, 0)? != 0x0800 {
        return Err(malformed("invalid HLINKTOOLTIP record-type field"));
    }
    let range = biff_range(bytes, 2)?;
    let text = bytes
        .get(10..)
        .ok_or_else(|| malformed("truncated hyperlink tooltip"))?;
    if text.len() % 2 != 0 || !(4..=512).contains(&text.len()) {
        return Err(malformed("invalid hyperlink tooltip length"));
    }
    Ok((range, terminated_unicode(text, budget)?))
}

fn source_diagnostic(
    code: &str,
    severity: Severity,
    stream_name: &str,
    record: Record<'_>,
    detail: &str,
    budget: &mut Budget<'_>,
) -> Result<Diagnostic, PackageError> {
    let text = format!(
        "{detail}; record 0x{:04x} at Workbook byte {}, payload {} bytes, payload SHA-256 {}",
        record.id,
        record.offset,
        record.data.len(),
        hex::encode(Sha256::digest(record.data)),
    );
    budget.text(&text)?;
    budget.text(stream_name)?;
    let mut diagnostic = Diagnostic::new(code, severity, text);
    diagnostic.part = Some(stream_name.to_owned());
    Ok(diagnostic)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn budget(limits: &Limits) -> Budget<'_> {
        Budget {
            limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        }
    }

    fn string(value: &str) -> Vec<u8> {
        let mut bytes = ((value.encode_utf16().count() + 1) as u32)
            .to_le_bytes()
            .to_vec();
        bytes.extend(value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        bytes
    }

    fn header(flags: u32, cell8: bool) -> Vec<u8> {
        let mut bytes = if cell8 {
            [100_000u32.to_le_bytes(), 100_001u32.to_le_bytes()].concat()
        } else {
            [2u16.to_le_bytes(), 4u16.to_le_bytes()].concat()
        };
        bytes.extend_from_slice(&[1, 0, 3, 0]);
        bytes.extend_from_slice(&HLINK_CLSID);
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&flags.to_le_bytes());
        bytes
    }

    fn url(flags: u32, cell8: bool, tail: bool) -> Vec<u8> {
        let mut bytes = header(flags | 1, cell8);
        if flags & 0x10 != 0 {
            bytes.extend(string("Example"));
        }
        if flags & 0x80 != 0 {
            bytes.extend(string("_blank"));
        }
        bytes.extend_from_slice(&URL_CLSID);
        let mut body = string("https://example.test/report")[4..].to_vec();
        if tail {
            body.extend_from_slice(&URL_SERIAL_CLSID);
            body.extend_from_slice(&0u32.to_le_bytes());
            body.extend_from_slice(&0xa5abu32.to_le_bytes());
        }
        bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
        bytes.extend(body);
        if flags & 8 != 0 {
            bytes.extend(string("'Sheet 2'!D8"));
        }
        bytes
    }

    fn record(id: u16, offset: usize, data: &[u8]) -> Record<'_> {
        Record {
            id,
            offset,
            header_size: 4,
            data,
        }
    }

    fn tooltip(link: &[u8], text: &str) -> Vec<u8> {
        let mut data = 0x0800u16.to_le_bytes().to_vec();
        data.extend_from_slice(&link[..8]);
        data.extend_from_slice(&string(text)[4..]);
        data
    }

    #[test]
    fn genuine_poi_workbook_link_preserves_original_fields() {
        // Unaltered HLINK payload at Workbook byte 2402 in Apache POI's
        // HyperlinksOnManySheets.xls. Its independent POI test expects A5,
        // label POI, and http://poi.apache.org/.
        let bytes = hex::decode(concat!(
            "0400040000000000d0c9ea79f9bace118c8200aa004ba90b0200000017000000",
            "0400000050004f0049000000e0c9ea79f9bace118c8200aa004ba90b46000000",
            "68007400740070003a002f002f0070006f0069002e00610070006100630068006500",
            "2e006f00720067002f000000795881f43b1d7f48af2c825dc485276300000000a5ab0000",
        ))
        .unwrap();
        let limits = Limits::default();
        let mut budget = budget(&limits);
        let (link, unsupported) = parse_hlink(&bytes, false, &mut budget).unwrap();
        assert_eq!(unsupported, None);
        assert_eq!(link.range.to_string(), "A5");
        assert_eq!(link.target.as_deref(), Some("http://poi.apache.org/"));
        assert_eq!(link.display.as_deref(), Some("POI"));
        assert_eq!(link.location, None);
    }

    #[test]
    fn url_tail_and_following_location_are_separate_fields() {
        let limits = Limits::default();
        for tail in [true, false] {
            let (link, unsupported) =
                parse_hlink(&url(0x98, false, tail), false, &mut budget(&limits)).unwrap();
            assert_eq!(unsupported, None);
            assert_eq!(link.range.to_string(), "B3:D5");
            assert_eq!(link.target.as_deref(), Some("https://example.test/report"));
            assert_eq!(link.location.as_deref(), Some("'Sheet 2'!D8"));
            assert_eq!(link.display.as_deref(), Some("Example"));
        }
    }

    #[test]
    fn internal_and_string_monikers_keep_target_and_location_distinct() {
        let limits = Limits::default();
        let mut bytes = header(8, false);
        bytes.extend(string("Sheet1!A1"));
        let (link, reason) = parse_hlink(&bytes, false, &mut budget(&limits)).unwrap();
        assert_eq!(reason, None);
        assert_eq!(link.target, None);
        assert_eq!(link.location.as_deref(), Some("Sheet1!A1"));
        let mut bytes = header(0x109, false);
        bytes.extend(string(r"\\server\share\book.xls"));
        bytes.extend(string("Sheet1!A1"));
        let (link, reason) = parse_hlink(&bytes, false, &mut budget(&limits)).unwrap();
        assert_eq!(reason, None);
        assert_eq!(link.target.as_deref(), Some(r"\\server\share\book.xls"));
        assert_eq!(link.location.as_deref(), Some("Sheet1!A1"));
    }

    fn file(ansi: &[u8], path: Option<&str>, parents: u16) -> Vec<u8> {
        let mut data = header(1, false);
        data.extend_from_slice(&FILE_CLSID);
        data.extend_from_slice(&parents.to_le_bytes());
        data.extend_from_slice(&((ansi.len() + 1) as u32).to_le_bytes());
        data.extend_from_slice(ansi);
        data.push(0);
        data.extend_from_slice(&[0xff, 0xff, 0xad, 0xde]);
        data.extend_from_slice(&[0; 20]);
        if let Some(path) = path {
            let path: Vec<u8> = path.encode_utf16().flat_map(u16::to_le_bytes).collect();
            data.extend_from_slice(&((path.len() + 6) as u32).to_le_bytes());
            data.extend_from_slice(&(path.len() as u32).to_le_bytes());
            data.extend_from_slice(&3u16.to_le_bytes());
            data.extend(path);
        } else {
            data.extend_from_slice(&0u32.to_le_bytes());
        }
        data
    }

    #[test]
    fn file_paths_preserve_unicode_and_serialized_parent_indicators() {
        let limits = Limits::default();
        let (link, reason) =
            parse_hlink(&file(b"report.xls", None, 2), false, &mut budget(&limits)).unwrap();
        assert_eq!(reason, None);
        assert_eq!(link.target.as_deref(), Some(r"..\..\report.xls"));
        let (link, reason) = parse_hlink(
            &file(b"REPORT~1.XLS", Some("보고서.xls"), 1),
            false,
            &mut budget(&limits),
        )
        .unwrap();
        assert_eq!(reason, None);
        assert_eq!(link.target.as_deref(), Some(r"..\보고서.xls"));
        let (link, reason) =
            parse_hlink(&file(b"\x82.xls", None, 0), false, &mut budget(&limits)).unwrap();
        assert!(reason.is_some());
        assert_eq!(link.target, None);
        assert_eq!(link.range.to_string(), "B3:D5");
    }

    #[test]
    fn unknown_moniker_retains_verified_display_and_range() {
        let limits = Limits::default();
        let mut bytes = header(0x19, false);
        bytes.extend(string("Keep me"));
        bytes.extend_from_slice(&[0x42; 16]);
        bytes.extend_from_slice(&[0xff; 12]);
        let (link, reason) = parse_hlink(&bytes, false, &mut budget(&limits)).unwrap();
        assert!(reason.is_some());
        assert_eq!(link.display.as_deref(), Some("Keep me"));
        assert_eq!(link.range.to_string(), "B3:D5");
        assert_eq!(link.target, None);
        assert_eq!(link.location, None);
    }

    #[test]
    fn tooltip_matches_only_immediately_preceding_exact_range() {
        let limits = Limits::default();
        let link = url(0, false, true);
        let tip = tooltip(&link, "설명");
        let records = [record(0x01b8, 42, &link), record(0x0800, 200, &tip)];
        let mut budget = budget(&limits);
        let result = extract(&records, false, "Workbook", &mut budget).unwrap();
        assert_eq!(result.hyperlinks[0].tooltip.as_deref(), Some("설명"));
        assert_eq!(result.observed_tooltips, 1);
        assert_eq!(result.unsupported_tooltips, 0);
        assert_eq!(budget.cells, 0);
        assert!(result.diagnostics[0].message.contains("Workbook byte 42"));
        assert!(
            result.diagnostics[0]
                .message
                .contains(&hex::encode(Sha256::digest(&link)))
        );
        assert!(result.diagnostics[1].message.contains("Workbook byte 200"));
        for records in [
            vec![record(0x0800, 1, &tip), record(0x01b8, 2, &link)],
            vec![
                record(0x01b8, 1, &link),
                record(0x003c, 2, &[]),
                record(0x0800, 3, &tip),
            ],
        ] {
            let result = extract(
                &records,
                false,
                "Workbook",
                &mut super::tests::budget(&limits),
            )
            .unwrap();
            assert_eq!(result.unsupported_tooltips, 1);
            assert_eq!(result.hyperlinks[0].tooltip, None);
        }
        let mut wrong = tip.clone();
        wrong[2] = 1;
        let result = extract(
            &[record(0x01b8, 1, &link), record(0x0800, 2, &wrong)],
            false,
            "Workbook",
            &mut super::tests::budget(&limits),
        )
        .unwrap();
        assert_eq!(result.unsupported_tooltips, 1);
        assert_eq!(result.hyperlinks[0].tooltip, None);
    }

    #[test]
    fn full_sheet_range_stays_sparse_and_nested_chart_links_are_ignored() {
        let limits = Limits::default();
        let mut link = url(0, false, false);
        link[..8].copy_from_slice(&[0, 0, 0xff, 0xff, 0, 0, 0xff, 0]);
        let records = [
            record(0x01b8, 1, &link),
            record(0x0809, 2, &[]),
            record(0x01b8, 3, &link),
            record(0x000a, 4, &[]),
        ];
        let mut budget = budget(&limits);
        let result = extract(&records, false, "Workbook", &mut budget).unwrap();
        assert_eq!(result.hyperlinks.len(), 1);
        assert_eq!(result.hyperlinks[0].range.to_string(), "A1:IV65536");
        assert_eq!(budget.cells, 0);
    }

    #[test]
    fn cell8_wide_coordinates_and_standard_monikers() {
        let limits = Limits::default();
        let (link, reason) =
            parse_hlink(&url(0x18, true, true), true, &mut budget(&limits)).unwrap();
        assert_eq!(reason, None);
        assert_eq!(link.range.to_string(), "B100001:D100002");
        assert_eq!(link.target.as_deref(), Some("https://example.test/report"));
        assert_eq!(link.location.as_deref(), Some("'Sheet 2'!D8"));
        let mut internal = header(8, true);
        internal.extend(string("Sheet1!A1"));
        let (link, reason) = parse_hlink(&internal, true, &mut budget(&limits)).unwrap();
        assert_eq!(reason, None);
        assert_eq!(link.location.as_deref(), Some("Sheet1!A1"));
        let mut site_only = header(4, true);
        site_only.extend(string("Unverified"));
        assert!(
            parse_hlink(&site_only, true, &mut budget(&limits))
                .unwrap()
                .1
                .is_some()
        );
    }

    #[test]
    fn malformed_known_records_and_forged_lengths_fail_closed() {
        let limits = Limits::default();
        let link = url(0, false, false);
        for end in 0..link.len() {
            assert!(
                parse_hlink(&link[..end], false, &mut budget(&limits)).is_err(),
                "truncation at {end}"
            );
        }
        let mut oversized = header(0x10, false);
        oversized.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_hlink(&oversized, false, &mut budget(&limits)).is_err());
        let mut wrong_range = link.clone();
        wrong_range[4..6].copy_from_slice(&256u16.to_le_bytes());
        assert!(parse_hlink(&wrong_range, false, &mut budget(&limits)).is_err());
        let mut reversed = link.clone();
        reversed[..2].copy_from_slice(&5u16.to_le_bytes());
        assert!(parse_hlink(&reversed, false, &mut budget(&limits)).is_err());
        for mut tip in [tooltip(&link, "ok"), tooltip(&link, &"x".repeat(256))] {
            tip.pop();
            assert!(parse_tooltip(&tip, &mut budget(&limits)).is_err());
        }
        let mut invalid = header(0x10, false);
        invalid.extend_from_slice(&[2, 0, 0, 0, 0, 0xd8, 0, 0]);
        assert!(parse_hlink(&invalid, false, &mut budget(&limits)).is_err());
    }

    #[test]
    fn text_count_and_parent_prefix_limits_are_enforced_before_expansion() {
        let mut limits = Limits {
            max_string_bytes: 16,
            ..Limits::default()
        };
        assert!(parse_hlink(&file(b"x", None, u16::MAX), false, &mut budget(&limits)).is_err());
        let mut text = header(0x10, false);
        text.extend(string("😀😀😀😀😀"));
        assert!(parse_hlink(&text, false, &mut budget(&limits)).is_err());
        limits.max_string_bytes = 4096;
        limits.max_cells = 1;
        let link = url(0, false, false);
        assert!(
            extract(
                &[record(0x01b8, 1, &link), record(0x01b8, 2, &link)],
                false,
                "Workbook",
                &mut budget(&limits)
            )
            .is_err()
        );
        limits.max_cells = 10;
        limits.max_decoded_text_bytes = 1;
        assert!(parse_hlink(&link, false, &mut budget(&limits)).is_err());
    }
}
