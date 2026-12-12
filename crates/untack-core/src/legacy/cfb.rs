//! Bounded read-only CFB extraction. Sector chains and directory links are
//! checked before any user stream is copied. No compound object is executed.
//!
//! Layout: Microsoft [MS-CFB], sections 2.2–2.6. All offsets below are physical
//! CFB offsets; the returned workbook bytes preserve stream-relative offsets.
//! <https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-cfb/>

use crate::{
    limits::Limits,
    package::{PackageError, PackageFormat},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

pub(crate) const MAGIC: &[u8; 8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
const FREE: u32 = 0xffff_ffff;
const END: u32 = 0xffff_fffe;
const FAT: u32 = 0xffff_fffd;
const DIFAT: u32 = 0xffff_fffc;
const MINI_SIZE: usize = 64;
// HanCell 2020 uses this root stream for its password-protected Cell8 saves.
const HANCELL_CRYPTO_STREAM: &str = "HCellCrypto";
const HANCELL_CRYPTO_HEADER: &[u8; 16] =
    b"\x01\x50\x00\x00\x0b\x00\x00\x00\x01\x00\x01\x00\x40\x00\x00\x00";
const HANCELL_CRYPTO_SIZE: u64 = 80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StreamInfo {
    /// Storage path without the synthetic root storage name.
    pub path: String,
    pub size_bytes: u64,
}

pub(crate) struct WorkbookStream {
    pub name: String,
    pub bytes: Vec<u8>,
    pub streams: Vec<StreamInfo>,
    /// BIFF8 pivot cache streams, retained under the existing CFB byte budgets.
    pub pivot_streams: BTreeMap<String, Vec<u8>>,
    /// A unique root SummaryInformation stream, under the same byte budgets.
    pub summary: Option<(String, Vec<u8>)>,
    /// Writer defects whose recovery preserves all declared stream bytes.
    pub diagnostics: Vec<String>,
    hancell_encrypted: bool,
}

impl WorkbookStream {
    pub(crate) fn reject_native_encryption(&self) -> Result<(), PackageError> {
        if self.hancell_encrypted {
            return Err(unsupported(
                PackageFormat::Encrypted,
                "native HanCell workbook encryption (HCellCrypto) is unsupported",
            ));
        }
        Ok(())
    }
}

fn malformed(message: impl Into<String>) -> PackageError {
    PackageError::MalformedPackage(format!("CFB: {}", message.into()))
}

fn unsupported(format: PackageFormat, reason: &str) -> PackageError {
    PackageError::UnsupportedFormat {
        format,
        reason: reason.into(),
    }
}

fn u16_at(bytes: &[u8], offset: usize) -> Result<u16, PackageError> {
    let word = bytes
        .get(offset..offset.saturating_add(2))
        .ok_or_else(|| malformed("truncated 16-bit field"))?;
    Ok(u16::from_le_bytes(word.try_into().unwrap()))
}

fn u32_at(bytes: &[u8], offset: usize) -> Result<u32, PackageError> {
    let word = bytes
        .get(offset..offset.saturating_add(4))
        .ok_or_else(|| malformed("truncated 32-bit field"))?;
    Ok(u32::from_le_bytes(word.try_into().unwrap()))
}

fn u64_at(bytes: &[u8], offset: usize) -> Result<u64, PackageError> {
    let word = bytes
        .get(offset..offset.saturating_add(8))
        .ok_or_else(|| malformed("truncated 64-bit field"))?;
    Ok(u64::from_le_bytes(word.try_into().unwrap()))
}

struct Reader<'a> {
    bytes: &'a [u8],
    limits: &'a Limits,
    started: Instant,
    sector_size: usize,
    sector_count: usize,
    fat: Vec<u32>,
    /// Every live physical sector has at most one owner, including metadata.
    claimed: Vec<bool>,
    /// Independently identified metadata may terminate a surplus stream link.
    metadata: Vec<bool>,
    diagnostics: Vec<String>,
}

impl Reader<'_> {
    fn sector(&self, id: u32) -> Result<&[u8], PackageError> {
        self.sector_prefix(id, self.sector_size)
    }

    /// A final data sector may omit padding, but never a declared data byte.
    /// Allocation tables and directory sectors still require full sectors.
    fn sector_prefix(&self, id: u32, count: usize) -> Result<&[u8], PackageError> {
        if id as usize >= self.sector_count {
            return Err(malformed(format!("sector {id} is outside the input")));
        }
        let start = (id as usize + 1)
            .checked_mul(self.sector_size)
            .ok_or_else(|| malformed("sector offset overflow"))?;
        self.bytes
            .get(start..start + count)
            .ok_or_else(|| malformed("truncated sector"))
    }

    fn claim(&mut self, id: u32) -> Result<(), PackageError> {
        let claimed = self
            .claimed
            .get_mut(id as usize)
            .ok_or_else(|| malformed(format!("sector {id} is outside the input")))?;
        if *claimed {
            return Err(malformed("sector chain cycle or overlapping allocations"));
        }
        *claimed = true;
        Ok(())
    }

    /// With a declared size, require every necessary sector and byte.
    /// Directory chains in version 3 instead end at END and have a byte budget.
    fn chain(
        &mut self,
        start: u32,
        size: Option<u64>,
        context: &str,
        allow_metadata_tail: bool,
    ) -> Result<Vec<u32>, PackageError> {
        let expected = size.map(|size| size.div_ceil(self.sector_size as u64));
        if expected == Some(0) {
            if start != END && start != FREE {
                // The starting location cannot identify any allocation when
                // the synthetic root's mini stream contains no bytes. Older
                // writers commonly leave zero here, also used by Workbook.
                if context == "root mini stream" {
                    self.diagnostics.push(format!(
                        "Empty root mini stream has unused starting sector {start}; no mini stream bytes were inferred"
                    ));
                    return Ok(Vec::new());
                }
                return Err(malformed(format!(
                    "nonempty allocation for empty {context}"
                )));
            }
            return Ok(Vec::new());
        }
        let mut result = Vec::new();
        let mut current = start;
        while current != END {
            self.limits.check_processing_time(self.started)?;
            if expected.is_some_and(|count| result.len() as u64 >= count) {
                // Some writers link the last data sector to the directory.
                // The stream size fixes its exact last byte; the next sector
                // already has an independent metadata owner and is not part
                // of this stream. Never follow or copy that surplus link.
                if allow_metadata_tail && self.metadata.get(current as usize) == Some(&true) {
                    self.diagnostics.push(format!(
                        "{context} has a surplus FAT link to metadata sector {current}; extracted exactly its declared {} bytes",
                        size.unwrap()
                    ));
                    break;
                }
                return Err(malformed(format!(
                    "{context} chain exceeds its declared size"
                )));
            }
            if size.is_none() {
                Limits::check(
                    "CFB directory bytes",
                    (result.len() as u64 + 1) * self.sector_size as u64,
                    self.limits.max_part_bytes,
                )?;
            }
            self.claim(current)?;
            let required = size.map_or(self.sector_size, |size| {
                size.saturating_sub(result.len() as u64 * self.sector_size as u64)
                    .min(self.sector_size as u64) as usize
            });
            self.sector_prefix(current, required)?;
            result.push(current);
            current = *self
                .fat
                .get(current as usize)
                .ok_or_else(|| malformed("sector has no FAT entry"))?;
        }
        if expected.is_some_and(|count| result.len() as u64 != count) {
            return Err(malformed(format!(
                "{context} chain is shorter than its declared size"
            )));
        }
        if size.is_none() && result.is_empty() {
            return Err(malformed("missing directory sector chain"));
        }
        Ok(result)
    }

    fn copy_chain(&self, chain: &[u32], size: u64) -> Result<Vec<u8>, PackageError> {
        let size = usize::try_from(size).map_err(|_| malformed("stream size overflow"))?;
        let mut result = Vec::with_capacity(size);
        for &id in chain {
            self.limits.check_processing_time(self.started)?;
            let count = (size - result.len()).min(self.sector_size);
            result.extend_from_slice(self.sector_prefix(id, count)?);
        }
        if result.len() != size {
            return Err(malformed("truncated stream chain"));
        }
        Ok(result)
    }
}

#[derive(Debug)]
struct Entry {
    name: String,
    kind: u8,
    left: u32,
    right: u32,
    child: u32,
    start: u32,
    size: u64,
}

fn directory(
    bytes: &[u8],
    major: u16,
    limits: &Limits,
    started: Instant,
    diagnostics: &mut Vec<String>,
) -> Result<BTreeMap<u32, Entry>, PackageError> {
    // Unused directory slots retain their physical indices without allocating
    // an Entry. Only live objects consume the configured entry budget.
    let mut entries = BTreeMap::new();
    let mut live = 0u64;
    for (index, raw) in bytes.as_chunks::<128>().0.iter().enumerate() {
        limits.check_processing_time(started)?;
        let kind = raw[66];
        if kind == 0 {
            continue;
        }
        if !matches!(kind, 1 | 2 | 5) {
            return Err(malformed("invalid directory object type"));
        }
        live += 1;
        Limits::check("CFB directory entries", live, limits.max_zip_entries)?;
        let length = u16_at(raw, 64)? as usize;
        let decode_name = || {
            if !(2..=64).contains(&length)
                || !length.is_multiple_of(2)
                || raw[length - 2..length] != [0, 0]
            {
                return Err(malformed("invalid directory name length or terminator"));
            }
            let units: Vec<u16> = raw[..length - 2]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|word| u16::from_le_bytes(*word))
                .collect();
            let name = String::from_utf16(&units)
                .map_err(|_| malformed("invalid UTF-16 directory name"))?;
            if name.is_empty() || name.contains(['\0', '/', '\\']) {
                return Err(malformed("invalid directory name"));
            }
            Ok(name)
        };
        let name = match decode_name() {
            Ok(name) => name,
            // The synthetic root is selected by index and object type, and
            // its name is excluded from every stream path (MS-CFB 2.6.2).
            // Repairing this unused label cannot change stream selection.
            Err(_) if index == 0 && kind == 5 => {
                diagnostics.push(
                    "Synthetic root has an invalid directory name; stream paths use the validated root index and child links".into(),
                );
                "Root Entry".into()
            }
            Err(error) => return Err(error),
        };
        Limits::check(
            "individual string bytes",
            name.len() as u64,
            limits.max_string_bytes,
        )?;
        // MS-CFB 2.6.3 requires readers to accept an uninitialized high DWORD
        // left by older version 3 writers. Only the low DWORD is meaningful;
        // version 4 retains the complete 64-bit size and all size budgets.
        let size = if major == 3 {
            u32_at(raw, 120)? as u64
        } else {
            u64_at(raw, 120)?
        };
        entries.insert(
            u32::try_from(index).map_err(|_| malformed("directory index overflow"))?,
            Entry {
                name,
                kind,
                left: u32_at(raw, 68)?,
                right: u32_at(raw, 72)?,
                child: u32_at(raw, 76)?,
                start: u32_at(raw, 116)?,
                size,
            },
        );
    }
    if entries.get(&0).is_none_or(|entry| entry.kind != 5) {
        return Err(malformed("missing root directory entry"));
    }
    if entries[&0].left != FREE || entries[&0].right != FREE {
        return Err(malformed("root directory has sibling links"));
    }
    Ok(entries)
}

fn stream_paths(
    entries: &BTreeMap<u32, Entry>,
    limits: &Limits,
    started: Instant,
) -> Result<Vec<(String, u32)>, PackageError> {
    let mut pending = vec![(entries[&0].child, String::new())];
    let mut visited = BTreeSet::new();
    let mut paths = BTreeSet::new();
    let mut streams = Vec::new();
    let mut text_bytes = 0u64;
    while let Some((id, parent)) = pending.pop() {
        if id == FREE {
            continue;
        }
        limits.check_processing_time(started)?;
        if id == 0 || !visited.insert(id) {
            return Err(malformed("directory tree cycle or repeated object"));
        }
        let entry = entries
            .get(&id)
            .ok_or_else(|| malformed("directory link is outside the directory"))?;
        if !matches!(entry.kind, 1 | 2) {
            return Err(malformed("directory tree references an invalid object"));
        }
        let path = if parent.is_empty() {
            entry.name.clone()
        } else {
            format!("{parent}/{}", entry.name)
        };
        Limits::check(
            "individual string bytes",
            path.len() as u64,
            limits.max_string_bytes,
        )?;
        text_bytes = text_bytes
            .checked_add(path.len() as u64)
            .ok_or_else(|| malformed("directory path size overflow"))?;
        Limits::check(
            "CFB directory path bytes",
            text_bytes,
            limits.max_decoded_text_bytes,
        )?;
        if !paths.insert(path.to_uppercase()) {
            return Err(malformed("duplicate compound directory path"));
        }
        pending.push((entry.right, parent.clone()));
        pending.push((entry.left, parent));
        if entry.kind == 1 {
            pending.push((entry.child, path));
        } else {
            if entry.child != FREE {
                return Err(malformed("stream object has a directory child"));
            }
            streams.push((path, id));
        }
    }
    if entries.len() - 1 != visited.len() {
        return Err(malformed("unreachable live directory entry"));
    }
    streams.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(streams)
}

/// Excel's documented "97 & 5.0/95" format contains both named streams. The
/// BIFF8 Workbook declares the BIFF5 Book with DSF=1 (Microsoft's Excel97-2007
/// Binary File Format Specification, "Double Stream File" and "DSF").
/// Recognize that explicit pairing without choosing between ambiguous streams.
fn is_double_stream(
    book: &[u8],
    workbook: &[u8],
    limits: &Limits,
    started: Instant,
) -> Result<bool, PackageError> {
    let globals_bof = |bytes: &[u8], version: u16, size: u16| {
        bytes.len() >= size as usize + 4
            && bytes[..8]
                == [
                    0x09,
                    0x08,
                    size as u8,
                    (size >> 8) as u8,
                    version as u8,
                    (version >> 8) as u8,
                    0x05,
                    0x00,
                ]
    };
    if !globals_bof(book, 0x0500, 8) || !globals_bof(workbook, 0x0600, 16) {
        return Ok(false);
    }
    let mut offset = 20usize;
    let mut records = 1u64;
    let mut dsf = false;
    loop {
        limits.check_processing_time(started)?;
        records += 1;
        Limits::check("legacy records", records, limits.max_binary_records)?;
        let Some(header) = workbook.get(offset..offset.saturating_add(4)) else {
            return Ok(false);
        };
        let id = u16::from_le_bytes([header[0], header[1]]);
        let size = u16::from_le_bytes([header[2], header[3]]) as usize;
        Limits::check("legacy record bytes", size as u64, limits.max_part_bytes)?;
        let Some(end) = offset.checked_add(4).and_then(|at| at.checked_add(size)) else {
            return Ok(false);
        };
        let Some(body) = workbook.get(offset + 4..end) else {
            return Ok(false);
        };
        match id {
            0x0161 if !dsf && body == [1, 0] => dsf = true,
            // Duplicate/false DSF and nested BOF cannot identify this pairing.
            0x0161 | 0x0809 => return Ok(false),
            0x000a => return Ok(dsf && body.is_empty()),
            _ => {}
        }
        offset = end;
    }
}

/// Extract Workbook/Book at the CFB root, preserving the original stream name.
/// Every live stream is bounded and its allocation validated, even when its
/// contents are outside our supported workbook scope.
pub(crate) fn extract_workbook_stream(
    bytes: &[u8],
    limits: &Limits,
) -> Result<WorkbookStream, PackageError> {
    let started = Instant::now();
    Limits::check("input bytes", bytes.len() as u64, limits.max_input_bytes)?;
    limits.check_processing_time(started)?;
    if !bytes.starts_with(MAGIC) {
        return Err(malformed("incorrect compound signature"));
    }
    if bytes.len() < 512 {
        return Err(malformed("truncated compound header"));
    }
    let major = u16_at(bytes, 26)?;
    let shift = u16_at(bytes, 30)?;
    if !matches!((major, shift), (3, 9) | (4, 12))
        || u16_at(bytes, 28)? != 0xfffe
        || u16_at(bytes, 32)? != 6
    {
        return Err(malformed(
            "unsupported compound version, byte order, or sector size",
        ));
    }
    let sector_size = 1usize << shift;
    if bytes.len() < sector_size {
        return Err(malformed("truncated compound header sector"));
    }
    if major == 4 && bytes[512..sector_size].iter().any(|&byte| byte != 0) {
        return Err(malformed("nonzero version 4 header padding"));
    }
    if u32_at(bytes, 56)? != 4096 {
        return Err(malformed("invalid mini stream cutoff"));
    }
    // A partial final sector can contain complete stream data without its
    // unused padding, or can be a trailer after complete allocations. Include
    // it in the addressable range, then require every referenced byte below.
    let sector_count = bytes.len().div_ceil(sector_size) - 1;
    let fat_count = u32_at(bytes, 44)? as usize;
    let difat_count = u32_at(bytes, 72)? as usize;
    let mini_count = u32_at(bytes, 64)? as usize;
    if fat_count == 0
        || fat_count > sector_count
        || difat_count > sector_count
        || mini_count > sector_count
    {
        return Err(malformed("allocation table sector count exceeds the input"));
    }
    let directory_count = u32_at(bytes, 40)? as u64;
    let mut reader = Reader {
        bytes,
        limits,
        started,
        sector_size,
        sector_count,
        fat: Vec::new(),
        claimed: vec![false; sector_count],
        metadata: vec![false; sector_count],
        diagnostics: Vec::new(),
    };
    if major == 3 && directory_count != 0 {
        // Version 3 does not use this field. Its actual directory chain is
        // still followed through the FAT with the normal time/byte budgets.
        reader.diagnostics.push(format!(
            "Ignored unused version 3 directory sector count {directory_count}; validated the actual directory FAT chain"
        ));
    }
    let mut fat_ids = Vec::new();
    let mut unused_difat_entries = 0usize;
    for offset in (76..512).step_by(4) {
        let id = u32_at(bytes, offset)?;
        if id != FREE {
            if fat_ids.len() < fat_count {
                reader.claim(id)?;
                fat_ids.push(id);
            } else {
                unused_difat_entries += 1;
            }
        }
    }
    let mut difat_ids = Vec::new();
    let mut next = u32_at(bytes, 68)?;
    for _ in 0..difat_count {
        limits.check_processing_time(started)?;
        reader.claim(next)?;
        difat_ids.push(next);
        let words: Vec<u32> = reader
            .sector(next)?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word))
            .collect();
        for &id in &words[..words.len() - 1] {
            if id != FREE {
                if fat_ids.len() < fat_count {
                    reader.claim(id)?;
                    fat_ids.push(id);
                } else {
                    unused_difat_entries += 1;
                }
            }
        }
        next = words[words.len() - 1];
    }
    if (difat_count == 0 && next != END && next != FREE) || (difat_count != 0 && next != END) {
        return Err(malformed("DIFAT chain count or terminator mismatch"));
    }
    if fat_ids.len() != fat_count {
        return Err(malformed("DIFAT does not match the declared FAT count"));
    }
    if unused_difat_entries != 0 {
        // Once the declared FAT is complete, the remaining DIFAT slots are
        // filler, not allocations. Do not interpret stale filler as sector
        // links; every actually referenced FAT sector was still claimed.
        reader.diagnostics.push(format!(
            "Ignored {unused_difat_entries} non-FREE unused DIFAT slot(s) after the declared {fat_count} FAT sector(s)"
        ));
    }
    // FAT entries are allocated only after their physical sector count is known.
    for &id in &fat_ids {
        limits.check_processing_time(started)?;
        let words: Vec<u32> = reader
            .sector(id)?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word))
            .collect();
        reader.fat.extend(words);
    }
    if reader.fat.len() < bytes.len() / sector_size - 1 {
        return Err(malformed("FAT does not cover the input sectors"));
    }
    let incorrect_markers = fat_ids
        .iter()
        .filter(|&&id| reader.fat[id as usize] != FAT)
        .count()
        + difat_ids
            .iter()
            .filter(|&&id| reader.fat[id as usize] != DIFAT)
            .count();
    if incorrect_markers != 0 {
        // DIFAT identifies these exact physical sectors independently of
        // their redundant FAT self-markers. They were claimed before any
        // stream traversal, so an actual stream cannot reuse their bytes.
        reader.diagnostics.push(format!(
            "{incorrect_markers} allocation table sector(s) have incorrect FAT self-markers; their DIFAT locations and allocation ownership were validated"
        ));
    }
    for &id in fat_ids.iter().chain(&difat_ids) {
        reader.metadata[id as usize] = true;
    }
    let dir_size = if major == 4 {
        let size = directory_count
            .checked_mul(sector_size as u64)
            .ok_or_else(|| malformed("directory size overflow"))?;
        Limits::check("CFB directory bytes", size, limits.max_part_bytes)?;
        if size == 0 {
            return Err(malformed("empty version 4 directory"));
        }
        Some(size)
    } else {
        None
    };
    let dir_chain = reader.chain(u32_at(bytes, 48)?, dir_size, "directory", false)?;
    for &id in &dir_chain {
        reader.metadata[id as usize] = true;
    }
    let raw_directory =
        reader.copy_chain(&dir_chain, dir_chain.len() as u64 * sector_size as u64)?;
    let entries = directory(
        &raw_directory,
        major,
        limits,
        started,
        &mut reader.diagnostics,
    )?;
    drop(raw_directory);
    let paths = stream_paths(&entries, limits, started)?;
    let mut expanded = 0u64;
    for (_, id) in &paths {
        Limits::check("part bytes", entries[id].size, limits.max_part_bytes)?;
        expanded = expanded
            .checked_add(entries[id].size)
            .ok_or_else(|| malformed("stream size sum overflow"))?;
        Limits::check("expanded bytes", expanded, limits.max_expanded_bytes)?;
    }
    let mini_size = (mini_count as u64)
        .checked_mul(sector_size as u64)
        .ok_or_else(|| malformed("mini FAT size overflow"))?;
    Limits::check("CFB mini FAT bytes", mini_size, limits.max_part_bytes)?;
    let mini_start = u32_at(bytes, 60)?;
    let unused_missing_mini_fat = mini_count != 0
        && matches!(mini_start, END | FREE)
        && entries[&0].size == 0
        && paths
            .iter()
            .all(|(_, id)| entries[id].size == 0 || entries[id].size >= 4096);
    let mini_chain = if unused_missing_mini_fat {
        reader.diagnostics.push(format!(
            "Header declares {mini_count} mini FAT sector(s) but no chain; all live streams use the regular FAT and the root mini stream is empty"
        ));
        Vec::new()
    } else {
        reader.chain(mini_start, Some(mini_size), "mini FAT", false)?
    };
    for &id in &mini_chain {
        reader.metadata[id as usize] = true;
    }
    let raw_mini = reader.copy_chain(
        &mini_chain,
        if unused_missing_mini_fat {
            0
        } else {
            mini_size
        },
    )?;
    let mini_fat: Vec<u32> = raw_mini
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect();
    drop(raw_mini);
    Limits::check(
        "CFB mini stream bytes",
        entries[&0].size,
        limits.max_part_bytes,
    )?;
    let root_chain = reader.chain(
        entries[&0].start,
        Some(entries[&0].size),
        "root mini stream",
        false,
    )?;
    let mini_sectors = entries[&0].size.div_ceil(MINI_SIZE as u64);
    let mut mini_claimed = vec![
        false;
        usize::try_from(mini_sectors)
            .map_err(|_| malformed("mini stream size overflow"))?
    ];
    let mut workbook = None;
    let mut book = None;
    let mut pivot_streams = BTreeMap::new();
    let mut summary = None;
    let mut summary_count = 0;
    let mut hancell_crypto = false;
    let mut inventory = Vec::with_capacity(paths.len());
    for (path, id) in paths {
        limits.check_processing_time(started)?;
        let entry = &entries[&id];
        let is_workbook = path.eq_ignore_ascii_case("Workbook");
        let is_book = path.eq_ignore_ascii_case("Book");
        let is_hancell_crypto =
            path.eq_ignore_ascii_case(HANCELL_CRYPTO_STREAM) && entry.size == HANCELL_CRYPTO_SIZE;
        let is_summary = path.eq_ignore_ascii_case("\u{5}SummaryInformation");
        let is_pivot = path.split_once('/').is_some_and(|(storage, _)| {
            storage.eq_ignore_ascii_case("_SX_DB_CUR") || storage.eq_ignore_ascii_case("_SX_DB")
        });
        let mut output = if is_workbook || is_book || is_pivot || is_summary || is_hancell_crypto {
            Some(Vec::new())
        } else {
            None
        };
        if entry.size >= 4096 {
            let chain = reader.chain(entry.start, Some(entry.size), &path, true)?;
            if let Some(bytes) = &mut output {
                *bytes = reader.copy_chain(&chain, entry.size)?;
            }
        } else if entry.size == 0 {
            if entry.start != END && entry.start != FREE {
                return Err(malformed("nonempty allocation for empty stream"));
            }
        } else {
            let count = entry.size.div_ceil(MINI_SIZE as u64);
            let mut current = entry.start;
            let mut remaining = entry.size as usize;
            for _ in 0..count {
                limits.check_processing_time(started)?;
                let claimed = mini_claimed
                    .get_mut(current as usize)
                    .ok_or_else(|| malformed("mini sector is outside the root mini stream"))?;
                if *claimed {
                    return Err(malformed("mini FAT cycle or overlapping mini streams"));
                }
                *claimed = true;
                let offset = current as u64 * MINI_SIZE as u64;
                let chunk = remaining.min(MINI_SIZE);
                if offset + chunk as u64 > entries[&0].size {
                    return Err(malformed("mini stream exceeds root stream size"));
                }
                let root_id = *root_chain
                    .get(offset as usize / sector_size)
                    .ok_or_else(|| malformed("missing root mini stream sector"))?;
                let start = offset as usize % sector_size;
                let data = &reader.sector_prefix(root_id, start + chunk)?[start..];
                if let Some(bytes) = &mut output {
                    bytes.extend_from_slice(data);
                }
                remaining -= chunk;
                current = *mini_fat
                    .get(current as usize)
                    .ok_or_else(|| malformed("mini sector has no mini FAT entry"))?;
            }
            if current != END {
                return Err(malformed("mini FAT chain exceeds its declared stream size"));
            }
        }
        if let Some(bytes) = output {
            if is_workbook {
                workbook = Some((path.clone(), bytes));
            } else if is_book {
                book = Some((path.clone(), bytes));
            } else if is_summary {
                summary_count += 1;
                summary = if summary_count == 1 {
                    Some((path.clone(), bytes))
                } else {
                    None
                };
            } else if is_hancell_crypto {
                hancell_crypto = bytes.starts_with(HANCELL_CRYPTO_HEADER);
            } else {
                pivot_streams.insert(path.clone(), bytes);
            }
        }
        inventory.push(StreamInfo {
            path,
            size_bytes: entry.size,
        });
    }
    let has = |name: &str| {
        inventory
            .iter()
            .any(|stream| stream.path.eq_ignore_ascii_case(name))
    };
    if has("EncryptionInfo") && has("EncryptedPackage") {
        return Err(unsupported(
            PackageFormat::Encrypted,
            "encrypted Office compound wrapper",
        ));
    }
    let (name, bytes) = match (workbook, book) {
        (Some(workbook), Some(book)) => {
            if !is_double_stream(&book.1, &workbook.1, limits, started)? {
                return Err(malformed("multiple root workbook streams"));
            }
            workbook
        }
        (Some(stream), None) | (None, Some(stream)) => stream,
        (None, None) => {
            return Err(unsupported(
                PackageFormat::OleCompound,
                "compound document has no root Workbook or Book stream",
            ));
        }
    };
    let clear_workbook_bof = bytes.starts_with(&[0x09, 0x08])
        && super::bof_version(&bytes).is_ok_and(|version| matches!(version, 0x0600 | 0x1001));
    let hancell_encrypted =
        hancell_crypto && name.eq_ignore_ascii_case("Workbook") && !clear_workbook_bof;
    let partial_bytes = reader.bytes.len() % sector_size;
    if partial_bytes != 0 {
        reader
            .diagnostics
            .push(if reader.claimed[sector_count - 1] {
                "Final compound sector omits padding; every declared stream byte is present".into()
            } else {
                format!(
                    "Ignored {partial_bytes} trailing byte(s) after complete compound allocations"
                )
            });
    }
    limits.check_processing_time(started)?;
    Ok(WorkbookStream {
        name,
        bytes,
        streams: inventory,
        pivot_streams,
        summary,
        diagnostics: reader.diagnostics,
        hancell_encrypted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put16(bytes: &mut [u8], at: usize, value: u16) {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn put32(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn put64(bytes: &mut [u8], at: usize, value: u64) {
        bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn entry(bytes: &mut [u8], at: usize, name: &str, kind: u8, start: u32, size: u64) {
        let units: Vec<u16> = name.encode_utf16().chain([0]).collect();
        for (index, unit) in units.iter().enumerate() {
            put16(bytes, at + index * 2, *unit);
        }
        put16(bytes, at + 64, (units.len() * 2) as u16);
        bytes[at + 66] = kind;
        bytes[at + 67] = 1;
        for offset in [68, 72, 76] {
            put32(bytes, at + offset, FREE);
        }
        put32(bytes, at + 116, start);
        put64(bytes, at + 120, size);
    }

    fn header(bytes: &mut [u8], major: u16, sector_size: usize) {
        bytes[..8].copy_from_slice(MAGIC);
        put16(bytes, 24, 0x003e);
        put16(bytes, 26, major);
        put16(bytes, 28, 0xfffe);
        put16(bytes, 30, sector_size.trailing_zeros() as u16);
        put16(bytes, 32, 6);
        put32(bytes, 40, if major == 4 { 1 } else { 0 });
        put32(bytes, 44, 1);
        put32(bytes, 48, 1);
        put32(bytes, 56, 4096);
        put32(bytes, 60, END);
        put32(bytes, 68, END);
        for at in (76..512).step_by(4) {
            put32(bytes, at, FREE);
        }
        put32(bytes, 76, 0);
        for at in (sector_size..sector_size * 2).step_by(4) {
            put32(bytes, at, FREE);
        }
        put32(bytes, sector_size, FAT);
        put32(bytes, sector_size + 4, END);
    }

    fn mini_fixture(major: u16) -> (Vec<u8>, Vec<u8>) {
        let sector_size = if major == 4 { 4096 } else { 512 };
        let mut bytes = vec![0; sector_size * 5];
        header(&mut bytes, major, sector_size);
        put32(&mut bytes, 60, 3);
        put32(&mut bytes, 64, 1);
        put32(&mut bytes, sector_size + 8, END);
        put32(&mut bytes, sector_size + 12, END);
        entry(&mut bytes, sector_size * 2, "Root Entry", 5, 2, 64);
        put32(&mut bytes, sector_size * 2 + 76, 1);
        let payload = b"\x09\x08\x04\x00\x01\x10\x05\x00\x0a\x00\x00\x00".to_vec();
        entry(
            &mut bytes,
            sector_size * 2 + 128,
            "Workbook",
            2,
            0,
            payload.len() as u64,
        );
        bytes[sector_size * 3..sector_size * 3 + payload.len()].copy_from_slice(&payload);
        for at in (sector_size * 4..sector_size * 5).step_by(4) {
            put32(&mut bytes, at, FREE);
        }
        put32(&mut bytes, sector_size * 4, END);
        (bytes, payload)
    }

    fn normal_fixture() -> (Vec<u8>, Vec<u8>) {
        let mut bytes = vec![0; 512 * 11];
        header(&mut bytes, 3, 512);
        entry(&mut bytes, 1024, "Root Entry", 5, END, 0);
        put32(&mut bytes, 1024 + 76, 1);
        entry(&mut bytes, 1152, "Book", 2, 2, 4096);
        let payload: Vec<u8> = (0..4096).map(|n| (n % 251) as u8).collect();
        bytes[1536..].copy_from_slice(&payload);
        for id in 2..10 {
            put32(
                &mut bytes,
                512 + id * 4,
                if id == 9 { END } else { id as u32 + 1 },
            );
        }
        (bytes, payload)
    }

    fn double_fixture() -> (Vec<u8>, Vec<u8>) {
        let (mut bytes, _) = mini_fixture(3);
        let mut workbook = vec![0; 20];
        put16(&mut workbook, 0, 0x0809);
        put16(&mut workbook, 2, 16);
        put16(&mut workbook, 4, 0x0600);
        put16(&mut workbook, 6, 5);
        // DSF need not immediately follow BOF. This ordinary record contains
        // no string or cell semantics; only its physical boundary is relevant.
        workbook.extend_from_slice(&[0x42, 0, 2, 0, 0xb0, 4]);
        workbook.extend_from_slice(&[0x61, 1, 2, 0, 1, 0, 0x0a, 0, 0, 0]);
        let book = [0x09, 0x08, 8, 0, 0, 5, 5, 0, 0, 0, 0, 0, 0x0a, 0, 0, 0];
        put64(&mut bytes, 1024 + 120, 128);
        put32(&mut bytes, 1024 + 76, 2);
        entry(&mut bytes, 1152, "WorkBook", 2, 0, workbook.len() as u64);
        entry(&mut bytes, 1280, "Book", 2, 1, book.len() as u64);
        put32(&mut bytes, 1280 + 72, 1);
        bytes[1536..1536 + workbook.len()].copy_from_slice(&workbook);
        bytes[1600..1600 + book.len()].copy_from_slice(&book);
        put32(&mut bytes, 2052, END);
        (bytes, workbook)
    }

    fn empty_streams(names: &[&str]) -> Vec<u8> {
        let mut bytes = vec![0; 1536];
        header(&mut bytes, 3, 512);
        entry(&mut bytes, 1024, "Root Entry", 5, END, 0);
        put32(&mut bytes, 1024 + 76, 1);
        for (index, name) in names.iter().enumerate() {
            let at = 1152 + index * 128;
            entry(&mut bytes, at, name, 2, END, 0);
            if index + 1 < names.len() {
                put32(&mut bytes, at + 72, index as u32 + 2);
            }
        }
        bytes
    }

    fn message(bytes: &[u8]) -> String {
        extract_workbook_stream(bytes, &Limits::default())
            .err()
            .expect("fixture must fail")
            .to_string()
    }

    #[test]
    fn extracts_mini_workbook_for_both_sector_sizes() {
        for major in [3, 4] {
            let (bytes, payload) = mini_fixture(major);
            let result = extract_workbook_stream(&bytes, &Limits::default()).unwrap();
            assert_eq!(result.name, "Workbook");
            assert_eq!(result.bytes, payload);
            assert_eq!(
                result.streams,
                [StreamInfo {
                    path: "Workbook".into(),
                    size_bytes: payload.len() as u64
                }]
            );
        }
    }

    #[test]
    fn extracts_normal_book_and_follows_difat_sectors() {
        let (mut bytes, payload) = normal_fixture();
        assert_eq!(
            extract_workbook_stream(&bytes, &Limits::default())
                .unwrap()
                .bytes,
            payload
        );
        // A second FAT sector is listed in a DIFAT sector, not the header.
        bytes.resize(512 * 13, 0xff);
        put32(&mut bytes, 44, 2);
        put32(&mut bytes, 68, 11);
        put32(&mut bytes, 72, 1);
        put32(&mut bytes, 512 + 10 * 4, FAT);
        put32(&mut bytes, 512 + 11 * 4, DIFAT);
        put32(&mut bytes, 512 * 12, 10);
        put32(&mut bytes, 512 * 13 - 4, END);
        assert_eq!(
            extract_workbook_stream(&bytes, &Limits::default())
                .unwrap()
                .bytes,
            payload
        );
        put32(&mut bytes, 512 * 13 - 4, 11);
        assert!(message(&bytes).contains("DIFAT chain count or terminator"));
    }

    #[test]
    fn selects_biff8_only_for_the_documented_double_stream_pairing() {
        let (base, payload) = double_fixture();
        let result = extract_workbook_stream(&base, &Limits::default()).unwrap();
        assert_eq!(result.name, "WorkBook");
        assert_eq!(result.bytes, payload);
        assert_eq!(result.streams.len(), 2);
        assert_eq!(result.streams[0].path, "Book");
        assert_eq!(result.streams[1].path, "WorkBook");

        // A second root name alone, a false DSF, two BIFF8 streams, and a DSF
        // byte pattern inside another record cannot choose a workbook.
        let mut bytes = base.clone();
        put16(&mut bytes, 1536 + 30, 0);
        assert!(message(&bytes).contains("multiple root workbook streams"));
        let mut bytes = base.clone();
        put16(&mut bytes, 1536 + 26, 0x0042);
        assert!(message(&bytes).contains("multiple root workbook streams"));
        let mut bytes = base.clone();
        put16(&mut bytes, 1600 + 4, 0x0600);
        assert!(message(&bytes).contains("multiple root workbook streams"));
        let mut bytes = base.clone();
        put16(&mut bytes, 1536 + 22, 8);
        assert!(message(&bytes).contains("multiple root workbook streams"));
        let mut bytes = base.clone();
        put16(&mut bytes, 1536 + 6, 0x0010);
        assert!(message(&bytes).contains("multiple root workbook streams"));
        let mut bytes = base;
        put64(&mut bytes, 1152 + 120, 35);
        assert!(message(&bytes).contains("multiple root workbook streams"));
    }

    #[test]
    fn double_stream_declaration_requires_unique_framed_dsf_before_globals_eof() {
        let (base, payload) = double_fixture();
        let duplicate = [&payload[..32], &payload[26..32], &payload[32..]].concat();
        assert!(
            !is_double_stream(
                &base[1600..1616],
                &duplicate,
                &Limits::default(),
                Instant::now()
            )
            .unwrap()
        );
        let after_eof = [&payload[..26], &payload[32..], &payload[26..32]].concat();
        assert!(
            !is_double_stream(
                &base[1600..1616],
                &after_eof,
                &Limits::default(),
                Instant::now()
            )
            .unwrap()
        );
        let mut bytes = payload.clone();
        put16(&mut bytes, 26, 0x0809);
        assert!(
            !is_double_stream(
                &base[1600..1616],
                &bytes,
                &Limits::default(),
                Instant::now()
            )
            .unwrap()
        );
        let mut bytes = payload;
        put16(&mut bytes, 28, 3);
        assert!(
            !is_double_stream(
                &base[1600..1616],
                &bytes,
                &Limits::default(),
                Instant::now()
            )
            .unwrap()
        );
    }

    #[test]
    fn double_streams_preserve_allocation_and_resource_checks_for_both_streams() {
        let (base, _) = double_fixture();
        let mut bytes = base.clone();
        put32(&mut bytes, 1280 + 116, 0);
        assert!(message(&bytes).contains("overlapping mini streams"));
        let mut bytes = base.clone();
        put32(&mut bytes, 2052, FREE);
        assert!(message(&bytes).contains("mini FAT chain exceeds"));
        let mut bytes = base.clone();
        put32(&mut bytes, 1152 + 72, 2);
        assert!(message(&bytes).contains("directory tree cycle"));
        for limits in [
            Limits {
                max_binary_records: 3,
                ..Limits::default()
            },
            Limits {
                max_expanded_bytes: 51,
                ..Limits::default()
            },
        ] {
            assert!(matches!(
                extract_workbook_stream(&base, &limits),
                Err(PackageError::Limit(_))
            ));
        }
    }

    #[test]
    fn accepts_uninitialized_v3_size_high_words_without_relaxing_sizes_or_chains() {
        let (mut bytes, payload) = mini_fixture(3);
        put32(&mut bytes, 1024 + 124, 0xdead_beef);
        put32(&mut bytes, 1152 + 124, 0xffff_ffff);
        let result = extract_workbook_stream(&bytes, &Limits::default()).unwrap();
        assert_eq!(result.bytes, payload);
        assert_eq!(result.streams[0].size_bytes, payload.len() as u64);
        put32(&mut bytes, 1152 + 120, 65);
        assert!(message(&bytes).contains("outside the root mini stream"));

        let (mut bytes, _) = normal_fixture();
        put32(&mut bytes, 1152 + 124, 0xffff_ffff);
        let limits = Limits {
            max_part_bytes: 4095,
            ..Limits::default()
        };
        assert!(matches!(
            extract_workbook_stream(&bytes, &limits),
            Err(PackageError::Limit(_))
        ));
        put32(&mut bytes, 512 + 2 * 4, 2);
        assert!(message(&bytes).contains("cycle or overlapping"));

        let (mut bytes, _) = mini_fixture(4);
        put32(&mut bytes, 8192 + 128 + 124, 1);
        assert!(matches!(
            extract_workbook_stream(&bytes, &Limits::default()),
            Err(PackageError::Limit(_))
        ));
    }

    #[test]
    fn rejects_unreachable_or_nested_workbook_objects() {
        let (mut bytes, _) = mini_fixture(3);
        entry(&mut bytes, 1280, "Book", 2, END, 0);
        assert!(message(&bytes).contains("unreachable live directory entry"));

        // A Workbook inside a child storage does not become a root candidate.
        let (mut bytes, _) = mini_fixture(3);
        entry(&mut bytes, 1280, "Container", 1, END, 0);
        put32(&mut bytes, 1024 + 76, 2);
        put32(&mut bytes, 1280 + 76, 1);
        assert!(message(&bytes).contains("no root Workbook or Book stream"));
    }

    #[test]
    fn rejects_allocation_cycles_overlaps_and_out_of_range_sectors() {
        let (base, _) = normal_fixture();
        let mut bytes = base.clone();
        put32(&mut bytes, 512 + 2 * 4, 2);
        assert!(message(&bytes).contains("cycle or overlapping"));
        let mut bytes = base.clone();
        put32(&mut bytes, 512 + 2 * 4, 1000);
        assert!(message(&bytes).contains("outside the input"));
        let mut bytes = base.clone();
        put32(&mut bytes, 512 + 2 * 4, END);
        assert!(message(&bytes).contains("shorter than"));
        let mut bytes = base;
        put32(&mut bytes, 512 + 9 * 4, 2);
        assert!(message(&bytes).contains("exceeds its declared size"));
        let (mut bytes, _) = mini_fixture(3);
        put32(&mut bytes, 2048, 0);
        assert!(message(&bytes).contains("mini FAT chain exceeds"));
        let (mut bytes, _) = mini_fixture(3);
        put32(&mut bytes, 1152 + 116, 100);
        assert!(message(&bytes).contains("outside the root mini stream"));
    }

    #[test]
    fn rejects_bad_directory_links_and_truncated_streams() {
        let (base, _) = mini_fixture(3);
        let mut bytes = base.clone();
        put32(&mut bytes, 1152 + 68, 1);
        assert!(message(&bytes).contains("directory tree cycle"));
        let mut bytes = base.clone();
        put32(&mut bytes, 1152 + 72, 99);
        assert!(message(&bytes).contains("outside the directory"));
        let mut bytes = base.clone();
        put64(&mut bytes, 1152 + 120, 65);
        assert!(message(&bytes).contains("outside the root mini stream"));
        let mut bytes = base;
        bytes.pop();
        assert!(message(&bytes).contains("truncated sector"));
    }

    #[test]
    fn recovers_redundant_metadata_defects_without_reassigning_stream_bytes() {
        let (mut bytes, payload) = normal_fixture();
        // The DIFAT still independently identifies FAT sector zero. Its
        // incorrect self-marker cannot turn those bytes into user data.
        put32(&mut bytes, 512, END);
        let result = extract_workbook_stream(&bytes, &Limits::default()).unwrap();
        assert_eq!(result.bytes, payload);
        assert!(result.diagnostics[0].contains("FAT self-markers"));
        put32(&mut bytes, 1152 + 116, 0);
        assert!(message(&bytes).contains("overlapping allocations"));

        let (mut bytes, payload) = normal_fixture();
        // Header/DIFAT counts select exactly one FAT sector; stale filler
        // slots must not become fabricated allocations or aliases.
        put32(&mut bytes, 80, 0xffff_ffea);
        put32(&mut bytes, 84, 0);
        let result = extract_workbook_stream(&bytes, &Limits::default()).unwrap();
        assert_eq!(result.bytes, payload);
        assert!(result.diagnostics[0].contains("unused DIFAT"));
        // Making the same invalid slot part of the declared table still fails.
        put32(&mut bytes, 44, 2);
        assert!(message(&bytes).contains("outside the input"));

        let (mut bytes, payload) = normal_fixture();
        put32(&mut bytes, 40, 0xffff_ffff);
        let result = extract_workbook_stream(&bytes, &Limits::default()).unwrap();
        assert_eq!(result.bytes, payload);
        assert!(result.diagnostics[0].contains("unused version 3"));
        put32(&mut bytes, 512 + 4, 1);
        assert!(message(&bytes).contains("cycle or overlapping"));

        let (mut bytes, payload) = mini_fixture(3);
        put16(&mut bytes, 1024 + 64, 2);
        let result = extract_workbook_stream(&bytes, &Limits::default()).unwrap();
        assert_eq!(result.bytes, payload);
        assert!(result.diagnostics[0].contains("Synthetic root"));
        // Only the synthetic root label is dispensable. Workbook selection
        // must never guess a child stream's malformed name.
        put16(&mut bytes, 1152 + 64, 2);
        assert!(message(&bytes).contains("invalid directory name"));

        let (mut bytes, payload) = normal_fixture();
        put32(&mut bytes, 1024 + 116, 0);
        put32(&mut bytes, 64, 1);
        let result = extract_workbook_stream(&bytes, &Limits::default()).unwrap();
        assert_eq!(result.bytes, payload);
        assert_eq!(result.diagnostics.len(), 2);
        assert!(result.diagnostics[0].contains("no chain"));
        assert!(result.diagnostics[1].contains("Empty root mini stream"));
        // An absent mini FAT is never synthesized for a live small stream.
        put64(&mut bytes, 1152 + 120, 4095);
        assert!(message(&bytes).contains("mini FAT chain is shorter"));
    }

    #[test]
    fn accepts_missing_final_padding_and_trailers_but_requires_every_live_byte() {
        let (mut bytes, payload) = normal_fixture();
        // Use a regular stream above cutoff with an additional final sector
        // containing only one data byte.
        put64(&mut bytes, 1152 + 120, 4097);
        put32(&mut bytes, 512 + 9 * 4, 10);
        put32(&mut bytes, 512 + 10 * 4, END);
        bytes.push(0x5a);
        let result = extract_workbook_stream(&bytes, &Limits::default()).unwrap();
        assert_eq!(&result.bytes[..4096], &payload);
        assert_eq!(result.bytes[4096], 0x5a);
        assert!(result.diagnostics[0].contains("omits padding"));
        // Missing actual bytes still fail, including streams whose contents
        // are not selected for extraction.
        bytes.pop();
        assert!(message(&bytes).contains("outside the input"));
        bytes.push(0x5a);
        put64(&mut bytes, 1152 + 120, 4098);
        assert!(message(&bytes).contains("truncated sector"));
        entry(&mut bytes, 1152, "Other", 2, 2, 4098);
        entry(&mut bytes, 1280, "Book", 2, END, 0);
        put32(&mut bytes, 1152 + 72, 2);
        assert!(message(&bytes).contains("truncated sector"));

        let (mut bytes, payload) = normal_fixture();
        bytes.extend_from_slice(&[0xaa, 0xbb]);
        let result = extract_workbook_stream(&bytes, &Limits::default()).unwrap();
        assert_eq!(result.bytes, payload);
        assert!(result.diagnostics[0].contains("Ignored 2 trailing"));

        // Metadata sectors remain complete even when user data would fit.
        let mut bytes = empty_streams(&["Workbook"]);
        bytes.pop();
        assert!(message(&bytes).contains("truncated sector"));
    }

    #[test]
    fn ignores_only_surplus_metadata_links_after_the_declared_stream_end() {
        let (mut bytes, payload) = normal_fixture();
        // This is the defect in POI's 45290.xls: the directory immediately
        // follows the stream's last byte but is linked from its final FAT
        // entry. The directory keeps its original, independently proven owner.
        put32(&mut bytes, 512 + 9 * 4, 1);
        let result = extract_workbook_stream(&bytes, &Limits::default()).unwrap();
        assert_eq!(result.bytes, payload);
        assert!(result.diagnostics[0].contains("surplus FAT link to metadata"));
        // Extending the declared stream by one byte would consume directory
        // data and therefore still fails ownership validation.
        put64(&mut bytes, 1152 + 120, 4097);
        assert!(message(&bytes).contains("overlapping allocations"));
        put64(&mut bytes, 1152 + 120, 4096);
        put32(&mut bytes, 512 + 9 * 4, 2);
        assert!(message(&bytes).contains("exceeds its declared size"));
        put32(&mut bytes, 512 + 9 * 4, 1000);
        assert!(message(&bytes).contains("exceeds its declared size"));
    }

    #[test]
    fn classifies_encrypted_wrappers_and_nonworkbook_ole_explicitly() {
        let bytes = empty_streams(&["EncryptionInfo", "EncryptedPackage"]);
        assert!(matches!(
            extract_workbook_stream(&bytes, &Limits::default()),
            Err(PackageError::UnsupportedFormat {
                format: PackageFormat::Encrypted,
                ..
            })
        ));
        let bytes = empty_streams(&["WordDocument"]);
        assert!(matches!(
            extract_workbook_stream(&bytes, &Limits::default()),
            Err(PackageError::UnsupportedFormat {
                format: PackageFormat::OleCompound,
                ..
            })
        ));
    }

    #[test]
    fn honors_declared_and_actual_resource_limits_before_stream_copying() {
        let (bytes, _) = normal_fixture();
        let cases = [
            Limits {
                max_input_bytes: bytes.len() as u64 - 1,
                ..Limits::default()
            },
            Limits {
                max_part_bytes: 4095,
                ..Limits::default()
            },
            Limits {
                max_expanded_bytes: 4095,
                ..Limits::default()
            },
            Limits {
                max_zip_entries: 1,
                ..Limits::default()
            },
            Limits {
                max_processing_millis: 0,
                ..Limits::default()
            },
        ];
        for limits in cases {
            assert!(matches!(
                extract_workbook_stream(&bytes, &limits),
                Err(PackageError::Limit(_))
            ));
        }
    }
}
