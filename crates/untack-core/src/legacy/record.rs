//! Bounded physical HanCell records; offsets always refer to original stream bytes.
use crate::{limits::Limits, package::PackageError};
use std::{collections::BTreeSet, ops::Range, time::Instant};

#[derive(Debug, Clone, Copy)]
pub(super) struct Record<'a> {
    pub id: u16,
    pub offset: usize,
    pub(super) header_size: u8,
    pub data: &'a [u8],
}

impl Record<'_> {
    pub(super) fn header_size(&self) -> usize {
        usize::from(self.header_size)
    }

    pub(super) fn byte_range(&self) -> Range<usize> {
        self.offset..self.offset + self.header_size() + self.data.len()
    }
}

pub(super) fn malformed(message: impl Into<String>) -> PackageError {
    PackageError::MalformedPackage(format!("legacy workbook: {}", message.into()))
}

fn bytes_at<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..)?.first_chunk().copied()
}

pub(super) fn read_u16(bytes: &[u8], at: usize) -> Result<u16, PackageError> {
    bytes_at(bytes, at)
        .map(u16::from_le_bytes)
        .ok_or_else(|| malformed("truncated u16"))
}

pub(super) fn read_u32(bytes: &[u8], at: usize) -> Result<u32, PackageError> {
    bytes_at(bytes, at)
        .map(u32::from_le_bytes)
        .ok_or_else(|| malformed("truncated u32"))
}

pub(super) fn read_f64(bytes: &[u8], at: usize) -> Result<f64, PackageError> {
    bytes_at(bytes, at)
        .map(f64::from_le_bytes)
        .ok_or_else(|| malformed("truncated f64"))
}

pub(super) fn frame<'a>(
    bytes: &'a [u8],
    cell8: bool,
    limits: &Limits,
    started: Instant,
) -> Result<Vec<Record<'a>>, PackageError> {
    let mut result: Vec<Record<'a>> = Vec::new();
    let mut offset = 0usize;
    let mut bounds = BiffWorkbookBounds::default();
    while offset < bytes.len() {
        // BIFF8 Simple Save may pad a Workbook stream to 4096 bytes. Accept
        // only an entirely zero suffix at a physical boundary after EOF.
        // Never trim bytes from a record, and leave missing/unfinished sheet
        // substreams to the caller's BOF/EOF and BOUNDSHEET validation.
        if !cell8
            && result.last().is_some_and(|record| record.id == 0x000a)
            && bytes[offset..].iter().all(|byte| *byte == 0)
        {
            break;
        }
        Limits::check(
            "legacy records",
            result.len() as u64 + 1,
            limits.max_binary_records,
        )?;
        if result.len().is_multiple_of(1024) {
            limits.check_processing_time(started)?;
        }
        let id = read_u16(bytes, offset)?;
        let low = read_u16(
            bytes,
            offset
                .checked_add(2)
                .ok_or_else(|| malformed("record offset overflow"))?,
        )?;
        let (size, header_size): (usize, u8) = if cell8 && low & 0x8000 != 0 {
            let high = read_u16(
                bytes,
                offset
                    .checked_add(4)
                    .ok_or_else(|| malformed("record offset overflow"))?,
            )?;
            ((low as usize & 0x7fff) | ((high as usize) << 15), 6)
        } else {
            (low as usize, 4)
        };
        Limits::check("legacy record bytes", size as u64, limits.max_part_bytes)?;
        let start = offset
            .checked_add(usize::from(header_size))
            .ok_or_else(|| malformed("record offset overflow"))?;
        let end = start
            .checked_add(size)
            .ok_or_else(|| malformed("record size overflow"))?;
        let data = bytes.get(start..end).ok_or_else(|| {
            malformed(format!(
                "record 0x{id:04x} at {offset} extends beyond Workbook stream"
            ))
        })?;
        if !cell8 && id == 0x000a {
            exact(data, 0, "BIFF8 EOF record")?;
        }
        let record = Record {
            id,
            offset,
            header_size,
            data,
        };
        result.push(record);
        // Every record costs at least four input bytes, so framing cannot grow
        // independently of the already bounded source stream.
        offset = end;
        // The CFB stream's allocated extent can contain unrelated/stale bytes
        // after the last logical BIFF8 substream. Only finish once globals and
        // every BOUNDSHEET target have their complete outer BOF/EOF pair. The
        // caller discloses any bytes beyond framed_end(); no missing sheet can
        // be hidden by this rule. Cell8 has no verified equivalent convention.
        if !cell8 && bounds.observe(record)? {
            break;
        }
    }
    Ok(result)
}

/// Exact original-byte boundary after the final complete physical record.
/// A caller must retain/disclose bytes after this boundary as unparsed tail.
pub(super) fn framed_end(records: &[Record<'_>]) -> usize {
    records.last().map_or(0, |record| record.byte_range().end)
}

#[derive(Default)]
struct BiffWorkbookBounds {
    enabled: bool,
    depth: usize,
    substream_start: usize,
    globals_done: bool,
    has_declared_sheet: bool,
    pending: BTreeSet<usize>,
}

impl BiffWorkbookBounds {
    fn observe(&mut self, record: Record<'_>) -> Result<bool, PackageError> {
        if record.offset == 0 {
            self.enabled = record.id == 0x0809 && record.data.get(..4) == Some(&[0, 6, 5, 0]);
        }
        if !self.enabled {
            return Ok(false);
        }
        match record.id {
            0x0809 => {
                if self.depth == 0 {
                    self.substream_start = record.offset;
                } else if self.globals_done && self.pending.contains(&record.offset) {
                    return Err(malformed(format!(
                        "sheet offset {} points to a nested BOF",
                        record.offset
                    )));
                }
                self.depth += 1;
            }
            0x0085 if !self.globals_done && self.depth == 1 => {
                if let Ok(offset) = read_u32(record.data, 0) {
                    self.has_declared_sheet = true;
                    self.pending.insert(offset as usize);
                }
            }
            0x000a if self.depth > 0 => {
                self.depth -= 1;
                if self.depth == 0 {
                    if self.substream_start == 0 {
                        self.globals_done = true;
                    } else {
                        self.pending.remove(&self.substream_start);
                    }
                    return Ok(self.globals_done
                        && self.has_declared_sheet
                        && self.pending.is_empty());
                }
            }
            _ => {}
        }
        Ok(false)
    }
}

pub(super) fn exact(bytes: &[u8], size: usize, context: &str) -> Result<(), PackageError> {
    if bytes.len() != size {
        return Err(malformed(format!(
            "{context} has {} bytes, expected {size}",
            bytes.len()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn framed_record_descriptors_use_exactly_32_bytes() {
        assert_eq!(std::mem::size_of::<Record<'_>>(), 32);
    }

    #[test]
    fn native_extended_header_preserves_offsets_after_a_short_record() {
        let bytes = [1, 0, 1, 0, 17, 2, 0, 1, 128, 0, 0, 42];
        let records = frame(&bytes, true, &Limits::default(), Instant::now()).unwrap();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].byte_range(), 0..5);
        assert_eq!(records[0].header_size(), 4);
        assert_eq!(records[1].byte_range(), 5..12);
        assert_eq!(records[1].offset, 5);
        assert_eq!(records[1].header_size(), 6);
        assert_eq!(records[1].data, [42]);
        let error = frame(&bytes[..11], true, &Limits::default(), Instant::now()).unwrap_err();
        assert!(error.to_string().contains("record 0x0002 at 5"));
    }

    #[test]
    fn extended_lengths_and_truncated_records_are_bounded() {
        let limits = Limits::default();
        let record = frame(&[1, 0, 1, 128, 0, 0, 42], true, &limits, Instant::now()).unwrap();
        assert_eq!(record[0].data, [42]);
        assert_eq!(record[0].header_size(), 6);
        assert_eq!(record[0].byte_range(), 0..7);
        assert!(frame(&[1, 0, 1, 128, 0], true, &limits, Instant::now()).is_err());
        assert!(frame(&[1, 0, 4, 0, 42], true, &limits, Instant::now()).is_err());
        assert!(frame(&[1, 0, 1], true, &limits, Instant::now()).is_err());
    }

    #[test]
    fn simple_save_padding_is_only_zero_tail_after_a_complete_biff8_eof() {
        let limits = Limits {
            max_binary_records: 1,
            ..Limits::default()
        };
        for padding in [1, 2, 3, 4092] {
            let mut stream = vec![0x0a, 0, 0, 0];
            stream.resize(4 + padding, 0);
            let framed = frame(&stream, false, &limits, Instant::now()).unwrap();
            assert_eq!(framed.len(), 1);
            assert_eq!(framed[0].offset, 0);
            assert!(frame(&stream, true, &limits, Instant::now()).is_err());
        }
        for bytes in [
            &[1, 0, 4, 0, 0][..],
            &[0x0a, 0, 0][..],
            &[0x0a, 0, 0, 0, 0, 1][..],
            &[0x0a, 0, 1, 0, 0, 0][..],
        ] {
            assert!(frame(bytes, false, &Limits::default(), Instant::now()).is_err());
        }
    }

    fn physical(id: u16, data: &[u8]) -> Vec<u8> {
        let mut out = id.to_le_bytes().to_vec();
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn bounded_biff_workbook(second_sheet: bool) -> Vec<u8> {
        let mut bytes = physical(0x0809, &[0, 6, 5, 0]);
        let sheet_at = if second_sheet { 28u32 } else { 20u32 };
        bytes.extend(physical(0x0085, &sheet_at.to_le_bytes()));
        if second_sheet {
            bytes.extend(physical(0x0085, &40u32.to_le_bytes()));
        }
        bytes.extend(physical(0x000a, &[]));
        bytes.extend(physical(0x0809, &[0, 6, 0x10, 0]));
        bytes.extend(physical(0x000a, &[]));
        bytes
    }

    #[test]
    fn biff_logical_end_requires_every_declared_sheet_to_close() {
        let limits = Limits::default();
        let no_declarations = [
            physical(0x0809, &[0, 6, 5, 0]),
            physical(0x000a, &[]),
            vec![0xff],
        ]
        .concat();
        assert!(frame(&no_declarations, false, &limits, Instant::now()).is_err());

        let mut complete = bounded_biff_workbook(false);
        let end = complete.len();
        complete.extend_from_slice(&[0xff, 0xff, 0xff]);
        let records = frame(&complete, false, &limits, Instant::now()).unwrap();
        assert_eq!(framed_end(&records), end);
        assert_eq!(&complete[framed_end(&records)..], [0xff, 0xff, 0xff]);

        let mut missing = bounded_biff_workbook(true);
        missing.extend_from_slice(&[0xff, 0xff, 0xff]);
        assert!(frame(&missing, false, &limits, Instant::now()).is_err());
        let mut complete = bounded_biff_workbook(true);
        complete.extend(physical(0x0809, &[0, 6, 0x10, 0]));
        complete.extend(physical(0x000a, &[]));
        let end = complete.len();
        complete.extend_from_slice(&[1]);
        let records = frame(&complete, false, &limits, Instant::now()).unwrap();
        assert_eq!(framed_end(&records), end);
    }

    #[test]
    fn biff_logical_end_never_uses_an_inner_chart_eof_or_missing_outer_eof() {
        let limits = Limits::default();
        let mut bytes = bounded_biff_workbook(false);
        bytes.truncate(bytes.len() - 4);
        bytes.extend(physical(0x0809, &[0, 6, 0x20, 0]));
        bytes.extend(physical(0x000a, &[]));
        bytes.extend_from_slice(&[0xff]);
        assert!(frame(&bytes, false, &limits, Instant::now()).is_err());
        bytes.pop();
        bytes.extend(physical(0x000a, &[]));
        let end = bytes.len();
        bytes.extend_from_slice(&[0xff]);
        let records = frame(&bytes, false, &limits, Instant::now()).unwrap();
        assert_eq!(framed_end(&records), end);
        assert!(frame(&bytes, true, &limits, Instant::now()).is_err());
    }
}
