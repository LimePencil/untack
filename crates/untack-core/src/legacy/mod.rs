//! Sparse, read-only decoding of OLE HanCell Cell8 and BIFF8/NXL workbooks.
//! Original records and stored formula results are evidence, never evaluated.
mod auto_filters;
pub(crate) mod cfb;
mod chart_content;
mod comments;
mod coverage;
mod data_tables;
mod drawing_text;
mod external;
mod formula;
mod formula_groups;
mod group_coverage;
mod hyperlinks;
mod images;
mod native_table_formulas;
mod native_tables;
mod older;
mod pivots;
mod recalculation;
mod record;
mod row_repeats;
mod sheet_rules;
mod strings;
mod summary;
mod worksheet;

use crate::{
    address::{CellAddress, CellRange},
    limits::Limits,
    model::*,
    package::{PackageError, PackageFormat},
};
pub(crate) use images::PictureStore;
use record::{Record, exact, malformed, read_f64, read_u16, read_u32};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    ops::{Bound::Excluded, Bound::Unbounded, Range},
    time::Instant,
};

const INACTIVE_ROW_REPEAT: &str = "legacy_row_repeat_inactive_source";

fn encrypted_filepass() -> PackageError {
    PackageError::UnsupportedFormat {
        format: PackageFormat::Encrypted,
        reason: "encrypted BIFF FILEPASS records require an explicit password; use --password-file or the password extraction API".into(),
    }
}

pub(crate) fn row_repeat_cursor_revision(workbook: &Workbook) -> Option<&'static [u8]> {
    workbook
        .sheets
        .iter()
        .any(|sheet| {
            sheet
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == INACTIVE_ROW_REPEAT)
        })
        .then_some(b"cell8_repeat_context_v1\0")
}

pub(crate) fn drawing_cursor_revision(format: DetectedFormat) -> Option<&'static [u8]> {
    match format {
        DetectedFormat::HanCell2010Binary => Some(b"cell8_drawing_evidence_v1\0"),
        DetectedFormat::Biff8Spreadsheet => Some(b"biff8_drawing_evidence_v1\0"),
        _ => None,
    }
}

struct Budget<'a> {
    limits: &'a Limits,
    started: Instant,
    text_bytes: u64,
    cells: u64,
    metadata_items: u64,
}
impl<'a> Budget<'a> {
    fn time(&self) -> Result<(), PackageError> {
        self.limits.check_processing_time(self.started)?;
        Ok(())
    }
    fn text(&mut self, text: &str) -> Result<(), PackageError> {
        Limits::check(
            "individual string bytes",
            text.len() as u64,
            self.limits.max_string_bytes,
        )?;
        self.text_bytes = self
            .text_bytes
            .checked_add(text.len() as u64)
            .ok_or_else(|| malformed("text counter overflow"))?;
        Limits::check(
            "decoded model text bytes",
            self.text_bytes,
            self.limits.max_decoded_text_bytes,
        )?;
        self.time()
    }
    fn string_bound(&self, units: usize) -> Result<(), PackageError> {
        Limits::check(
            "individual string code units",
            units as u64,
            self.limits.max_string_bytes,
        )?;
        self.time()
    }
    fn metadata_item(&mut self) -> Result<(), PackageError> {
        self.metadata_items = self
            .metadata_items
            .checked_add(1)
            .ok_or_else(|| malformed("metadata counter overflow"))?;
        Limits::check(
            "metadata items",
            self.metadata_items,
            self.limits.max_metadata_items,
        )?;
        self.time()
    }
    fn cell(&mut self) -> Result<(), PackageError> {
        self.cells += 1;
        Limits::check("cells", self.cells, self.limits.max_cells)?;
        self.time()
    }
    fn charge_hex(&mut self, bytes: &[u8]) -> Result<(), PackageError> {
        let size = (bytes.len() as u64)
            .checked_mul(2)
            .ok_or_else(|| malformed("hex evidence size overflow"))?;
        Limits::check(
            "individual record evidence bytes",
            size,
            self.limits.max_string_bytes,
        )?;
        let next = self
            .text_bytes
            .checked_add(size)
            .ok_or_else(|| malformed("hex evidence counter overflow"))?;
        Limits::check(
            "decoded model text bytes",
            next,
            self.limits.max_decoded_text_bytes,
        )?;
        self.text_bytes = next;
        self.time()
    }

    fn hex(&mut self, bytes: &[u8]) -> Result<String, PackageError> {
        self.charge_hex(bytes)?;
        Ok(hex::encode(bytes))
    }
}

/// A diagnostic for `stream_name`, charged to the text budget.
fn diagnostic(
    code: &str,
    severity: Severity,
    stream_name: &str,
    text: String,
    budget: &mut Budget<'_>,
) -> Result<Diagnostic, PackageError> {
    budget.text(&text)?;
    budget.text(stream_name)?;
    let mut diagnostic = Diagnostic::new(code, severity, text);
    diagnostic.part = Some(stream_name.to_owned());
    Ok(diagnostic)
}

fn unsupported(reason: impl Into<String>) -> PackageError {
    PackageError::UnsupportedFormat {
        format: PackageFormat::OleCompound,
        reason: reason.into(),
    }
}

pub(crate) fn is_raw_biff(bytes: &[u8]) -> bool {
    match bytes.get(..2) {
        Some([0x09, 0x00] | [0x09, 0x02] | [0x09, 0x04]) => true,
        Some([0x09, 0x08]) => {
            bytes.get(3).is_some_and(|byte| byte & 0x80 == 0)
                && bytes.get(4..6).is_some_and(|version| {
                    matches!(
                        version,
                        [0, 0] | [0, 2] | [0, 3] | [0, 4] | [0, 5] | [0x80, 5] | [0, 6]
                    )
                })
        }
        _ => false,
    }
}

/// The version word of a workbook stream's leading BOF record. The high bit
/// of the record length selects the wider Cell8 record header.
fn bof_version(stream: &[u8]) -> Result<u16, PackageError> {
    let header_size = if stream.get(3).is_some_and(|byte| byte & 0x80 != 0) {
        6
    } else {
        4
    };
    read_u16(stream, header_size)
}

/// Frame a BIFF8 or Cell8 Workbook stream. Returns its BOF version, the
/// records, and the index of the EOF record that ends the globals substream.
fn globals<'a>(
    stream: &'a [u8],
    limits: &Limits,
    started: Instant,
) -> Result<(u16, Vec<Record<'a>>, usize), PackageError> {
    if read_u16(stream, 0)? != 0x0809 {
        return Err(unsupported(
            "OLE Workbook stream does not start with a supported BOF record",
        ));
    }
    let version = bof_version(stream)?;
    if !matches!(version, 0x1001 | 0x0600) {
        return Err(unsupported(format!(
            "Workbook BIFF version 0x{version:04x} is unsupported"
        )));
    }
    let records = record::frame(stream, version == 0x1001, limits, started)?;
    let first = records
        .first()
        .ok_or_else(|| malformed("empty Workbook stream"))?;
    if read_u16(first.data, 2)? != 5 {
        return Err(malformed("first BOF is not workbook globals"));
    }
    let global_end = records
        .iter()
        .position(|r| r.id == 0x000a)
        .ok_or_else(|| malformed("missing globals EOF"))?;
    Ok((version, records, global_end))
}

/// Decode original compound or raw BIFF bytes. Hash before interpretation.
pub fn extract_bytes(
    bytes: &[u8],
    file_name: Option<String>,
    limits: &Limits,
) -> Result<Workbook, PackageError> {
    extract_bytes_with_options(bytes.into(), file_name, limits, ExtractOptions::default())
}

#[derive(Clone, Copy)]
pub(crate) enum CellRetention {
    Inventory,
    Range(CellRange),
}

#[derive(Default)]
pub(crate) struct ExtractOptions<'a> {
    pub include_charts: bool,
    pub recover_value_columns: bool,
    pub sheet_indices: Option<&'a [u32]>,
    pub sheet_limit: Option<NonZeroU32>,
    pub cell_retention: Option<CellRetention>,
    pub omitted_cells: Option<&'a mut BTreeMap<u32, u64>>,
}

pub(crate) fn extract_bytes_with_options(
    bytes: Cow<'_, [u8]>,
    file_name: Option<String>,
    limits: &Limits,
    options: ExtractOptions<'_>,
) -> Result<Workbook, PackageError> {
    let started = Instant::now();
    limits.validate()?;
    Limits::check("input bytes", bytes.len() as u64, limits.max_input_bytes)?;
    if is_raw_biff(&bytes) {
        let source = SourceFile {
            sha256: FileHash::parse(&hex::encode(Sha256::digest(&bytes)))
                .map_err(|_| malformed("invalid source hash"))?,
            size_bytes: bytes.len() as u64,
            file_name,
        };
        let mut workbook =
            parse_stream_with_pivots(&bytes, "raw-biff", source, limits, started, None, options)?;
        workbook.package_parts = vec![PackagePart {
            path: "raw-biff".into(),
            content_type: None,
            size_bytes: bytes.len() as u64,
            coverage: CoverageStatus::Extracted,
        }];
        return Ok(workbook);
    }
    let container = cfb::extract_workbook_stream(&bytes, limits)?;
    container.reject_native_encryption()?;
    let source = SourceFile {
        sha256: FileHash::parse(&hex::encode(Sha256::digest(&bytes)))
            .map_err(|_| malformed("invalid source hash"))?,
        size_bytes: bytes.len() as u64,
        file_name,
    };
    drop(bytes);
    // Reserve the same text budget used by parsing before appending CFB
    // compatibility diagnostics. Recoveries must not bypass decoded-text limits.
    let mut cfb_budget = Budget {
        limits,
        started,
        text_bytes: 0,
        cells: 0,
        metadata_items: 0,
    };
    for message in &container.diagnostics {
        cfb_budget.text(message)?;
        cfb_budget.text(&container.name)?;
    }
    let native = container.bytes.starts_with(&[0x09, 0x08])
        && bof_version(&container.bytes).is_ok_and(|version| version == 0x1001);
    let producer = container
        .summary
        .as_ref()
        .map(|(path, bytes)| summary::metadata(bytes, path, native, &mut cfb_budget))
        .transpose()?
        .unwrap_or_default();
    let mut parse_limits = limits.clone();
    parse_limits.max_decoded_text_bytes -= cfb_budget.text_bytes;
    parse_limits.max_metadata_items -= cfb_budget.metadata_items;
    let mut workbook = parse_stream_with_pivots(
        &container.bytes,
        &container.name,
        source,
        &parse_limits,
        started,
        Some(&container.pivot_streams),
        options,
    )?;
    workbook.producer = producer;
    for message in container.diagnostics {
        let mut diagnostic =
            Diagnostic::new("legacy_cfb_compatibility", Severity::Warning, message);
        diagnostic.part = Some(container.name.clone());
        workbook.diagnostics.push(diagnostic);
    }
    workbook.package_parts = container
        .streams
        .iter()
        .map(|s| PackagePart {
            path: s.path.clone(),
            content_type: None,
            size_bytes: s.size_bytes,
            coverage: if s.path == container.name {
                CoverageStatus::Extracted
            } else {
                CoverageStatus::PresentButUnsupported
            },
        })
        .collect();
    if container.streams.iter().any(|s| {
        s.path.to_ascii_lowercase().contains("vba")
            || s.path.to_ascii_lowercase().contains("_vba_project")
    }) {
        workbook.coverage.push(FeatureCoverage::new(
            "macros",
            CoverageStatus::PresentButUnsupported,
        ));
    }
    Ok(workbook)
}

#[derive(Clone)]
struct SheetInfo {
    name: String,
    offset: usize,
    visibility: u8,
    kind: u8,
}

#[cfg(test)]
fn parse_stream(
    stream: &[u8],
    stream_name: &str,
    source: SourceFile,
    limits: &Limits,
    started: Instant,
) -> Result<Workbook, PackageError> {
    parse_stream_with_pivots(
        stream,
        stream_name,
        source,
        limits,
        started,
        None,
        ExtractOptions::default(),
    )
}

fn parse_stream_with_pivots(
    stream: &[u8],
    stream_name: &str,
    source: SourceFile,
    limits: &Limits,
    started: Instant,
    pivot_streams: Option<&BTreeMap<String, Vec<u8>>>,
    mut options: ExtractOptions<'_>,
) -> Result<Workbook, PackageError> {
    let mut budget = Budget {
        limits,
        started,
        text_bytes: 0,
        cells: 0,
        metadata_items: 0,
    };
    budget.time()?;
    Limits::check(
        "legacy Workbook bytes",
        stream.len() as u64,
        limits.max_part_bytes,
    )?;
    let first_id = read_u16(stream, 0)?;
    if matches!(first_id, 0x0009 | 0x0209 | 0x0409)
        || (first_id == 0x0809
            && matches!(
                bof_version(stream)?,
                0x0000 | 0x0200 | 0x0300 | 0x0400 | 0x0500 | 0x0580
            ))
    {
        return older::parse_stream_with_pivots(
            stream,
            stream_name,
            source,
            limits,
            started,
            pivot_streams,
        );
    }
    let (version, records, global_end) = globals(stream, limits, started)?;
    if (options.sheet_indices.is_some() || options.sheet_limit.is_some())
        && records.iter().any(|record| record.id == 0x002f)
    {
        return Err(encrypted_filepass());
    }
    let cell8 = version == 0x1001;
    let mut workbook = Workbook::new(
        source,
        if cell8 {
            DetectedFormat::HanCell2010Binary
        } else {
            DetectedFormat::Biff8Spreadsheet
        },
        ExtractorInfo {
            name: env!("CARGO_PKG_NAME").into(),
            version: crate::EXTRACTOR_VERSION.into(),
            backend: "sparse-legacy-records".into(),
            backend_version: "1".into(),
        },
    );
    workbook.format_version = Some(
        if cell8 {
            "Cell8 (0x1001)"
        } else if records.iter().any(|r| matches!(r.id, 0xa001 | 0xa011)) {
            "BIFF8 (0x0600; HanCell/Nexcel extensions)"
        } else {
            "BIFF8 (0x0600)"
        }
        .into(),
    );
    workbook.date_system = DateSystem::Excel1900;
    let logical_end = record::framed_end(&records);
    if logical_end < stream.len() {
        let tail = &stream[logical_end..];
        let padding = tail.iter().all(|byte| *byte == 0);
        let message = if padding {
            format!(
                "{} zero padding bytes follow the complete Workbook substreams at byte {logical_end}",
                tail.len()
            )
        } else {
            format!(
                "{} opaque bytes follow all complete declared Workbook substreams at byte {logical_end}; their content is not interpreted; raw_hex={}",
                tail.len(),
                budget.hex(tail)?
            )
        };
        budget.text(&message)?;
        let severity = if padding {
            Severity::Info
        } else {
            Severity::Warning
        };
        let mut diagnostic = Diagnostic::new("legacy_workbook_trailing_bytes", severity, message);
        diagnostic.part = Some(stream_name.into());
        workbook.diagnostics.push(diagnostic);
    }
    let mut infos = Vec::new();
    let mut shared = strings::SharedStrings::default();
    let mut saw_sst = false;
    let mut number_format_records = BTreeMap::new();
    let mut unknown = BTreeMap::<u16, u64>::new();
    let mut extern_sheets = Vec::new();
    let mut external_sheet_prefixes = Vec::new();
    let mut deleted_sheets = Vec::new();
    let mut local_sheet_links = Vec::new();
    let mut name_records = Vec::new();
    let mut supbooks = records[..global_end]
        .iter()
        .filter(|r| r.id == 0x01ae)
        .map(|r| {
            budget.metadata_item()?;
            external::parse(*r, cell8, &mut budget)
        })
        .collect::<Result<Vec<_>, _>>()?;
    // Canonical formula indexes address the emitted external-reference list,
    // which excludes self/add-in SUPBOOKs. Preserve the physical index separately.
    let mut reference_index = 0;
    for book in &mut supbooks {
        if book.encoded_target.is_some() {
            reference_index += 1;
            if book.virtual_path.is_some() {
                book.formula_index = Some(reference_index);
            }
        }
    }
    let mut external_names = formula::ExternalNames {
        older: None,
        xti_books: Vec::new(),
        local_books: supbooks.iter().map(|book| book.self_reference).collect(),
        names: (0..supbooks.len()).map(|_| Vec::new()).collect(),
    };
    let mut preceding_book = None;
    let mut next_book = 0;
    for record in &records[..global_end] {
        if record.id == 0x01ae {
            preceding_book = Some(next_book);
            next_book += 1;
        } else if record.id == 0x0023 {
            budget.metadata_item()?;
            let parsed = preceding_book
                .and_then(|index| supbooks.get(index))
                .map(|book| external::name_reference(*record, book, cell8, &mut budget));
            let (reference, error) = match parsed {
                Some(Ok(reference)) => (reference, None),
                Some(Err(error)) => (None, Some(error.to_string())),
                None => (None, Some("EXTERNNAME has no preceding SUPBOOK".into())),
            };
            let ordinal = preceding_book.map(|index| {
                let names = &mut external_names.names[index];
                names.push(reference.clone());
                names.len()
            });
            let message = format!(
                "EXTERNNAME at Workbook byte {}, SUPBOOK {preceding_book:?}, one-based name index {ordinal:?}, reconstructed identity {reference:?}, decode limitation {error:?}; definition/cache is not evaluated; raw_hex={}",
                record.offset,
                budget.hex(record.data)?
            );
            budget.text(&message)?;
            let mut diagnostic =
                Diagnostic::new("legacy_external_name_source", Severity::Info, message);
            diagnostic.part = Some(stream_name.into());
            workbook.diagnostics.push(diagnostic);
        }
    }
    for (index, book) in supbooks.iter().enumerate() {
        if let Some(encoded) = &book.encoded_target {
            let reference = ExternalReference {
                formula_index: book.formula_index,
                virtual_path: book.virtual_path.clone(),
                relationship_id: Some(format!("legacy-supbook-{index}")),
                target: book.target.clone(),
                part: Some(stream_name.to_owned()),
            };
            if let Some(path) = &reference.virtual_path {
                budget.text(&path.relative_path)?;
            }
            if let Some(target) = &reference.target {
                budget.text(target)?;
            }
            let mut diagnostic = Diagnostic::new(
                "legacy_external_workbook_source",
                Severity::Info,
                format!(
                    "SUPBOOK {index} at Workbook byte {} stores encoded target {encoded:?}; external content is not opened",
                    book.offset
                ),
            );
            budget.text(&diagnostic.message)?;
            diagnostic.part = Some(stream_name.to_owned());
            workbook.diagnostics.push(diagnostic);
            workbook.external_references.push(reference);
        }
    }
    let mut index = 1;
    while index < global_end {
        budget.time()?;
        let record = records[index];
        let b = record.data;
        match record.id {
            0x002f => return Err(encrypted_filepass()),
            0x0085 => {
                if b.len() < 8 {
                    return Err(malformed("short BOUNDSHEET record"));
                }
                let name = strings::simple(&b[6..], cell8, true, &mut budget)?;
                if name.is_empty() {
                    return Err(malformed("empty sheet name"));
                }
                infos.push(SheetInfo {
                    name,
                    offset: read_u32(b, 0)? as usize,
                    visibility: b[4] & 3,
                    kind: b[5],
                });
                if options.sheet_limit.is_some() {
                    budget.metadata_item()?;
                } else {
                    Limits::check("sheets", infos.len() as u64, limits.max_sheets)?;
                }
            }
            0x00fc => {
                if saw_sst {
                    return Err(malformed("duplicate SST"));
                }
                saw_sst = true;
                let total = read_u32(b, 0)?;
                let mut unique = read_u32(b, 4)? as usize;
                let mut parts = vec![b.get(8..).ok_or_else(|| malformed("short SST header"))?];
                while index + 1 < global_end && records[index + 1].id == 0x003c {
                    index += 1;
                    parts.push(records[index].data);
                }
                if cell8 && parts.len() > 1 {
                    return Err(unsupported(
                        "Cell8 SST CONTINUE layout has not been verified",
                    ));
                }
                let mut chunks = strings::Chunks::new(parts);
                if !cell8 && total == 0 && unique != 0 && chunks.remaining() == 0 {
                    let mut diagnostic = Diagnostic::new(
                        "legacy_empty_sst_count_mismatch",
                        Severity::Warning,
                        format!(
                            "SST at Workbook byte {} stores zero total strings, a stale unique count {unique}, and no string bytes; treated as an empty table; raw_hex={}",
                            record.offset,
                            budget.hex(b)?
                        ),
                    );
                    diagnostic.part = Some(stream_name.into());
                    budget.text(&diagnostic.message)?;
                    workbook.diagnostics.push(diagnostic);
                    unique = 0;
                }
                Limits::check("shared strings", unique as u64, limits.max_shared_strings)?;
                for shared_index in 0..unique {
                    let decoded = chunks.string_evidence(
                        cell8,
                        false,
                        true,
                        Some(stream_name),
                        &mut budget,
                    )?;

                    if decoded.unresolved_runs {
                        let message = format!(
                            "SST entry {shared_index} at Workbook byte {} retains its text, but some saved formatting or phonetic metadata is unsupported",
                            record.offset
                        );
                        budget.text(&message)?;
                        let mut diagnostic = Diagnostic::new(
                            "legacy_rich_string_formatting_unresolved",
                            Severity::Warning,
                            message,
                        );
                        budget.text(stream_name)?;
                        diagnostic.part = Some(stream_name.into());
                        workbook.diagnostics.push(diagnostic);
                    }
                    shared.append(decoded, limits)?;
                }
                if chunks.remaining() != 0 {
                    return Err(malformed(
                        "SST contains trailing data or incorrect unique count",
                    ));
                }
            }
            0x041e => {
                let id = read_u16(b, 0)? as u32;
                let parsed = strings::number_format(
                    b.get(2..).ok_or_else(|| malformed("short FORMAT"))?,
                    cell8,
                    &mut budget,
                )?;
                if parsed.declared_units != parsed.actual_units {
                    let mut diagnostic = Diagnostic::new(
                        "legacy_number_format_count_mismatch",
                        Severity::Warning,
                        format!(
                            "FORMAT {id} at Workbook byte {} declares {} character units, while its bounded payload contains {}; decoded from the complete physical units; raw_hex={}",
                            record.offset,
                            parsed.declared_units,
                            parsed.actual_units,
                            budget.hex(b)?
                        ),
                    );
                    diagnostic.part = Some(stream_name.into());
                    budget.text(&diagnostic.message)?;
                    workbook.diagnostics.push(diagnostic);
                }
                if let Some((offset, payload)) = number_format_records.get(&id) {
                    if *payload != b {
                        return Err(malformed("duplicate number format identifier"));
                    }
                    let mut diagnostic = Diagnostic::new(
                        "legacy_identical_number_format",
                        Severity::Warning,
                        format!(
                            "FORMAT {id} at Workbook byte {} repeats the identical definition at byte {offset}; retained once; raw_hex={}",
                            record.offset,
                            budget.hex(b)?
                        ),
                    );
                    budget.metadata_item()?;
                    budget.text(&diagnostic.message)?;
                    budget.text(stream_name)?;
                    diagnostic.part = Some(stream_name.into());
                    workbook.diagnostics.push(diagnostic);
                } else {
                    budget.metadata_item()?;
                    number_format_records.insert(id, (record.offset, b));
                    workbook.styles.number_formats.push(NumberFormatDefinition {
                        id,
                        format_code: parsed.text,
                        decoded_code: None,
                        source_part: stream_name.into(),
                    });
                }
            }
            0x00e0 => {
                if b.len() < 4 {
                    return Err(malformed("short XF record"));
                }
                budget.metadata_item()?;
                let mut attributes = BTreeMap::new();
                attributes.insert("binary_record_hex".into(), budget.hex(b)?);
                workbook.styles.cell_formats.push(CellFormat {
                    index: workbook.styles.cell_formats.len() as u32,
                    number_format_id: Some(read_u16(b, 2)? as u32),
                    attributes,
                    ..Default::default()
                });
            }
            0x0022 => {
                exact(b, 2, "DATEMODE")?;
                workbook.date_system = match read_u16(b, 0)? {
                    0 => DateSystem::Excel1900,
                    1 => DateSystem::Excel1904,
                    _ => return Err(malformed("invalid DATEMODE")),
                };
            }
            0x0017 => {
                let n = read_u16(b, 0)? as usize;
                if b.len() != 2 + n * 6 {
                    return Err(malformed("invalid EXTERNSHEET length"));
                }
                for x in b[2..].as_chunks::<6>().0 {
                    budget.metadata_item()?;
                    let saved_book = read_u16(x, 0)?;
                    let supbook = usize::from(saved_book);
                    let first = read_u16(x, 2)?;
                    let last = read_u16(x, 4)?;
                    external_names
                        .xti_books
                        .push((supbook < supbooks.len()).then_some(supbook));
                    deleted_sheets.push(
                        !cell8
                            && supbooks.get(supbook).is_some_and(|b| b.self_reference)
                            && first == 0xffff
                            && last == 0xffff,
                    );
                    extern_sheets.push(
                        if supbooks.get(supbook).is_some_and(|b| b.self_reference)
                            && first == last
                            && first < 0xfffe
                        {
                            Some(first as usize)
                        } else {
                            None
                        },
                    );
                    external_sheet_prefixes.push(match supbooks.get(supbook) {
                        Some(book) if !cell8 && first == 0xffff && last == 0xffff => {
                            external::missing_sheet_prefix(book, &mut budget)?
                        }
                        Some(book) => external::sheet_prefix(book, first, last, &mut budget)?,
                        None => None,
                    });
                    let book = supbooks.get(supbook);
                    local_sheet_links.push(
                        formula::repeat_links::Link::new(
                            saved_book,
                            first,
                            last,
                            book.is_some_and(|book| book.self_reference),
                        )
                        .with_prior_book(book.map(|book| book.offset), record.offset),
                    );
                }
            }
            0x0018 => name_records.push(record),
            0x01c1 | 0xa101 => {
                workbook
                    .binary_recalculation_ids
                    .push(recalculation::decode(
                        record,
                        stream,
                        stream_name,
                        &mut budget,
                    )?);
            }
            id if cell8 && native_tables::is_global(id) => {
                workbook.native_table_records.push(native_tables::decode(
                    record,
                    stream,
                    stream_name,
                    &mut budget,
                )?);
            }
            _ => {
                if record.id >= 0xa000 {
                    *unknown.entry(record.id).or_default() += 1;
                }
            }
        }
        index += 1;
    }
    if infos.is_empty() {
        return Err(malformed("workbook contains no BOUNDSHEET records"));
    }
    let retained = options.sheet_limit.map_or(infos.len(), |limit| {
        infos
            .len()
            .min(u64::from(limit.get()).min(limits.max_sheets) as usize)
    });
    if retained < infos.len() {
        budget.metadata_item()?;
        let message = format!(
            "Retained the first {retained} of {} workbook sheets",
            infos.len()
        );
        budget.text(&message)?;
        let mut diagnostic = Diagnostic::new("sheet_limit_reached", Severity::Warning, message);
        diagnostic.part = Some(stream_name.into());
        workbook.diagnostics.push(diagnostic);
    }
    let mut offsets = BTreeSet::new();
    for info in &infos {
        budget.time()?;
        if !offsets.insert(info.offset) {
            return Err(malformed("duplicate sheet stream offset"));
        }
        let begin = records
            .binary_search_by_key(&info.offset, |record| record.offset)
            .map_err(|_| malformed("sheet offset does not point to a BOF record"))?;
        if records[begin].id != 0x0809 {
            return Err(malformed("sheet offset does not point to a BOF record"));
        }
        if info.offset <= records[global_end].offset {
            return Err(malformed("sheet offset points inside workbook globals"));
        }
    }
    let sheet_names = infos.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    for (prefix, link) in external_sheet_prefixes.iter_mut().zip(&local_sheet_links) {
        if let Some((first, last)) = link.ordinary_span()
            && [first, last].iter().all(|index| {
                infos
                    .get(*index as usize)
                    .is_some_and(|info| matches!(info.kind, 0 | 1))
            })
        {
            *prefix = external::local_sheet_span_prefix(&sheet_names, first, last, &mut budget)?;
        }
    }
    // Defined-name token streams remain exact binary evidence even where the
    // subset expression decoder cannot reconstruct a supported expression.
    // Ordinary native NameX needs these same physical catalogs even when no
    // row is repeated. Assess once for the workbook, never once per formula.
    let assess_native_names = cell8;
    let mut repeat_link_globals = formula::repeat_links::Globals::new();
    let mut table_imports_allowed = true;
    let mut repeat_name_definitions = true;
    let mut repeat_builtin_visitors = Some(0usize);
    if assess_native_names {
        for &record in &records[..global_end] {
            budget.time()?;
            repeat_link_globals.observe(record);
            if record.id == 0xb00b {
                table_imports_allowed &=
                    formula::repeat_names::table_import_allowed_with_links(record.data, |index| {
                        repeat_link_globals.import_namex_loaded(
                            &local_sheet_links,
                            index,
                            repeat_builtin_visitors,
                        )
                    });
            }
            if record.id == 0x0018 {
                repeat_name_definitions = repeat_name_definitions
                    && formula::repeat_names::definition_allowed_with_links(record.data, |index| {
                        table_imports_allowed
                            && repeat_link_globals.import_namex_loaded(
                                &local_sheet_links,
                                index,
                                repeat_builtin_visitors,
                            )
                    });
                // A built-in's visitor runs after its own definition converts.
                if formula::repeat_names::potential_builtin_visitor(record.data) {
                    repeat_builtin_visitors =
                        repeat_builtin_visitors.and_then(|count| count.checked_add(1));
                }
            }
        }
    }
    let mut name_expressions = Vec::new();
    let mut filter_names = BTreeMap::new();
    for &record in &name_records {
        if assess_native_names {
            budget.time()?;
        }
        let (name, tokens, extra) = defined_name(record, cell8, &sheet_names, &mut budget)?;
        if name.name == "_xlnm._FilterDatabase"
            && read_u16(record.data, 0)? & 0x20 != 0
            && let Some(sheet_index) = read_u16(record.data, 8)?.checked_sub(1).map(usize::from)
            && sheet_index < sheet_names.len()
        {
            let defined_name_index = workbook.defined_names.len();
            let candidate = formula::absolute_area3d(tokens, cell8)
                .filter(|_| extra.is_empty())
                .filter(|(link_index, _)| {
                    local_sheet_links
                        .get(usize::from(*link_index))
                        .and_then(|link| link.worksheet_target_before(record.offset))
                        == Some(sheet_index)
                })
                .map(|(_, range)| (defined_name_index, range));
            filter_names
                .entry(sheet_index)
                .and_modify(|candidate| *candidate = None)
                .or_insert(candidate);
        }
        workbook.defined_names.push(name);
        name_expressions.push((tokens, extra));
    }
    let mut local_names = BTreeSet::new();
    for name in &workbook.defined_names {
        if !matches!(name.scope, NameScope::Workbook) {
            let key = formula::name_case_key(&name.name);
            budget.text(&key)?;
            local_names.insert(key);
        }
    }
    let mut names = Vec::with_capacity(workbook.defined_names.len());
    for name in &workbook.defined_names {
        let reference = match &name.scope {
            NameScope::Workbook => formula::workbook_name_reference(&name.name, &local_names),
            NameScope::Sheet { sheet_id } => sheet_id
                .strip_prefix("sheet")
                .and_then(|index| index.parse::<usize>().ok())
                .and_then(|index| index.checked_sub(1))
                .and_then(|index| sheet_names.get(index))
                .and_then(|sheet| formula::name_reference(&name.name, Some(sheet))),
            NameScope::Unresolved { .. } => None,
        };
        // Preserve every original index, including unrenderable placeholders.
        let reference = reference.unwrap_or_default();
        budget.text(&reference)?;
        names.push(reference);
    }
    let workbook_context = formula::FormulaContext {
        cell8,
        origin: CellAddress::new(1, 1).unwrap(),
        sheet_names: &sheet_names,
        extern_sheets: &extern_sheets,
        defined_names: &names,
        repeat_names: None,
        repeat_links: None,
        external_sheet_prefixes: &external_sheet_prefixes,
        deleted_sheets: &deleted_sheets,
        external_names: Some(&external_names),
    };
    for (name, (tokens, extra)) in workbook.defined_names.iter_mut().zip(name_expressions) {
        match formula::decode_defined_name_with_context(tokens, extra, &workbook_context) {
            Ok(decoded) => {
                if decoded.native_import {
                    name.attributes.insert(
                        "native_import_assumption".into(),
                        formula::NATIVE_IMPORT_ASSUMPTION.into(),
                    );
                }
                if decoded.qualified_self_names {
                    name.attributes.insert("name_qualification_assumption".into(),
                        "Canonical workbook index [0] selects this workbook's global NAME and avoids sheet-local name shadowing; original authored spelling is unavailable".into());
                }
                budget.text(&decoded.expression)?;
                name.attributes
                    .insert("derived_expression".into(), decoded.expression);
                name.attributes.insert(
                    "expression_origin".into(),
                    if decoded.native_import {
                        "cell8_native_import_token_decode"
                    } else {
                        "legacy_postfix_token_decode"
                    }
                    .into(),
                );
                name.attributes.insert(
                    "binary_formula_extra_bytes_used".into(),
                    decoded.extra_bytes_used.to_string(),
                );
            }
            Err(error) => {
                budget.text(&error)?;
                name.attributes
                    .insert("expression_decode_error".into(), error);
            }
        }
    }
    // Borrow the original physical slots, including zero/unrenderable names.
    // Existing ordinary Name spelling and Name-free repeats remain independent.
    let repeat_names = assess_native_names.then_some(formula::repeat_names::Catalog::new(
        &name_records,
        sheet_names.len(),
        repeat_name_definitions,
    ));
    if cell8 {
        let table_names = repeat_names.filter(|_| table_imports_allowed && repeat_name_definitions);
        let context = formula::FormulaContext {
            repeat_names: table_names,
            repeat_links: Some(repeat_link_globals.table_catalog(
                &local_sheet_links,
                sheet_names.len(),
                infos.iter().all(|info| matches!(info.kind, 0 | 1)),
                repeat_name_definitions,
                repeat_builtin_visitors,
                table_imports_allowed,
            )),
            external_names: None,
            ..workbook_context
        };
        for (evidence, source) in workbook.native_table_records.iter_mut().zip(
            records[..global_end]
                .iter()
                .filter(|record| native_tables::is_global(record.id)),
        ) {
            if let Some(formulas) = &mut evidence.formula_evidence {
                native_table_formulas::annotate(
                    formulas,
                    source.data,
                    Some(&context),
                    &mut budget,
                )?;
            }
        }
    }
    let repeat_links = assess_native_names.then(|| {
        repeat_link_globals.catalog(
            &local_sheet_links,
            sheet_names.len(),
            infos.iter().all(|info| matches!(info.kind, 0 | 1)),
            repeat_name_definitions,
            repeat_builtin_visitors,
        )
    });
    let sheet_context = formula::FormulaContext {
        repeat_names,
        repeat_links,
        ..workbook_context
    };
    let mut picture_store = PictureStore::new(&records[..global_end])?;
    let mut comment_notes = 0usize;
    let mut unsupported_comment_notes = 0usize;
    let mut hyperlink_counts = (0usize, 0usize, 0usize, 0usize);
    for (order, info) in infos.iter().enumerate() {
        budget.time()?;
        let begin = records
            .binary_search_by_key(&info.offset, |record| record.offset)
            .map_err(|_| malformed("missing sheet BOF"))?;
        let end =
            modern_substream_end(&records, begin).ok_or_else(|| malformed("missing sheet EOF"))?;
        let next = offsets
            .range((Excluded(info.offset), Unbounded))
            .next()
            .copied()
            .unwrap_or(stream.len());
        if records[end].offset >= next {
            return Err(malformed("sheet EOF overlaps another sheet"));
        }
        if read_u16(records[begin].data, 0)? != version {
            return Err(malformed("inconsistent sheet BOF version"));
        }
        let sheet_type = read_u16(records[begin].data, 2)?;
        if !matches!(
            (info.kind, sheet_type),
            (0, 0x0010) | (1, 0x0040) | (2, 0x0020) | (6, 0x0006)
        ) {
            return Err(malformed("sheet BOF type disagrees with BOUNDSHEET type"));
        }
        let visibility = match info.visibility {
            0 => SheetVisibility::Visible,
            1 => SheetVisibility::Hidden,
            2 => SheetVisibility::VeryHidden,
            _ => return Err(malformed("invalid sheet visibility")),
        };
        if order >= retained {
            continue;
        }
        let mut sheet = Sheet::new(
            format!("sheet{}", order + 1),
            info.name.clone(),
            order as u32,
            stream_name,
        );
        sheet.source_sheet_id = Some(format!("offset:{}", info.offset));
        sheet.visibility = visibility;
        if !crate::spreadsheet::includes_sheet(options.sheet_indices, sheet.order) {
            workbook.sheets.push(sheet);
            continue;
        }
        let counts = if info.kind == 2 {
            // Chart substreams reuse worksheet cell record identifiers for
            // independent SIIndex cache tables. Their repeated coordinates do
            // not represent worksheet cells. Skip them without inventing a grid.
            let chart_end = records[end].byte_range().end;
            let mut diagnostic = Diagnostic::new(
                "legacy_chart_substream_source",
                Severity::Warning,
                format!(
                    "Chart sheet records at Workbook bytes {}..{chart_end} contain chart caches and drawing data; worksheet cells are not inferred; chart rendering is outside extraction scope",
                    info.offset,
                ),
            );
            diagnostic.part = Some(stream_name.into());
            budget.text(&diagnostic.message)?;
            sheet.diagnostics.push(diagnostic);
            SheetFeatureCounts::default()
        } else {
            let counts = worksheet::parse_sheet(
                &records[begin + 1..end],
                worksheet::SheetSources {
                    stream,
                    stream_name,
                    shared: &shared,
                    styles: &workbook.styles,
                    recover_value_columns: options.recover_value_columns,
                    cell_retention: options.cell_retention,
                },
                &sheet_context,
                &mut sheet,
                &mut budget,
                &mut unknown,
            )?;
            if options.include_charts && cell8 && info.kind == 0 {
                chart_content::extract_native_sheet(
                    &records[begin + 1..end],
                    stream_name,
                    &mut sheet,
                    &mut budget,
                )?;
            }
            images::extract_sheet(
                &records[begin + 1..end],
                cell8,
                stream_name,
                &mut picture_store,
                &counts.drawing_text_locations,
                &mut sheet,
                &mut budget,
            )?;
            counts
        };
        if counts.omitted_cells != 0
            && let Some(omitted) = options.omitted_cells.as_deref_mut()
        {
            omitted.insert(sheet.order, counts.omitted_cells);
        }
        if info.kind == 0
            && let Some(Some((defined_name_index, range))) = filter_names.get(&order).copied()
            && let Some(custom_view_filter_ranges) = &counts.custom_view_filter_ranges
        {
            auto_filters::associate_worksheet_range(
                &mut sheet,
                range,
                defined_name_index,
                name_records[defined_name_index],
                custom_view_filter_ranges,
                stream,
                &mut budget,
            )?;
        }
        comment_notes += counts.notes;
        unsupported_comment_notes += counts.unsupported_notes;
        hyperlink_counts.0 += counts.links;
        hyperlink_counts.1 += counts.unsupported_links;
        hyperlink_counts.2 += counts.tooltips;
        hyperlink_counts.3 += counts.unsupported_tooltips;
        for cell in &mut sheet.cells {
            for derived in &mut cell.derived {
                if matches!(
                    derived.kind.as_str(),
                    "legacy_redundant_blank_source" | "binary_row_repetition"
                ) {
                    if derived.kind == "binary_row_repetition" {
                        budget.metadata_item()?;
                        budget.text(workbook.source.sha256.as_str())?;
                        budget.text(&sheet.id)?;
                    }
                    derived.provenance.sources.push(SourceRef {
                        file_hash: workbook.source.sha256.clone(),
                        sheet_id: sheet.id.clone(),
                        range: CellRange::single(if derived.kind == "binary_row_repetition" {
                            CellAddress::new(
                                derived.value["source_row"].as_u64().unwrap() as u32,
                                cell.address.column(),
                            )
                            .unwrap()
                        } else {
                            cell.address
                        }),
                    });
                }
            }
            let formula = cell.formula.as_ref();
            let method = formula
                .and_then(|formula| formula.derived_expression.as_ref())
                .map(|derived| derived.provenance.method.as_str());
            let grouped_repeat = matches!(
                method,
                Some(row_repeats::SHARED_TEXT_METHOD | row_repeats::ARRAY_TEXT_METHOD)
            );
            let group_anchor = formula
                .and_then(|formula| {
                    formula.attributes.get(if grouped_repeat {
                        "binary_repeat_source_group_anchor"
                    } else {
                        "binary_group_anchor"
                    })
                })
                .and_then(|anchor| anchor.parse::<CellAddress>().ok());
            let repeated_text_source = if grouped_repeat || method == Some(row_repeats::TEXT_METHOD)
            {
                // Repetitions keep their earliest source and append later links.
                // The column never changes. Avoid assuming a physical record
                // header width or citing the destination as stored FORMULA bytes.
                let row = cell
                    .derived
                    .iter()
                    .find(|derived| derived.kind == "binary_row_repetition")
                    .and_then(|derived| derived.value["source_row"].as_u64())
                    .and_then(|row| u32::try_from(row).ok())
                    .ok_or_else(|| malformed("repeated formula text lacks its physical source"))?;
                let address = CellAddress::new(row, cell.address.column())
                    .map_err(|_| malformed("invalid repeated formula text source address"))?;
                budget.metadata_item()?;
                budget.text(workbook.source.sha256.as_str())?;
                budget.text(&sheet.id)?;
                Some(address)
            } else {
                None
            };
            if let Some(derived) = cell
                .formula
                .as_mut()
                .and_then(|f| f.derived_expression.as_mut())
            {
                let source = repeated_text_source.unwrap_or(cell.address);
                derived.provenance.sources.push(SourceRef {
                    file_hash: workbook.source.sha256.clone(),
                    sheet_id: sheet.id.clone(),
                    range: CellRange::single(source),
                });
                if let Some(anchor) = group_anchor.filter(|anchor| *anchor != source) {
                    if grouped_repeat {
                        budget.metadata_item()?;
                        budget.text(workbook.source.sha256.as_str())?;
                        budget.text(&sheet.id)?;
                    }
                    derived.provenance.sources.push(SourceRef {
                        file_hash: workbook.source.sha256.clone(),
                        sheet_id: sheet.id.clone(),
                        range: CellRange::single(anchor),
                    });
                }
            }
        }
        if info.kind != 0 {
            let mut d = Diagnostic::new(
                "legacy_nonworksheet_sheet",
                Severity::Warning,
                format!(
                    "Stored sheet type {} is not a normal worksheet; values are read without executing any content",
                    info.kind
                ),
            );
            d.part = Some(stream_name.into());
            sheet.diagnostics.push(d);
            workbook.coverage.push(FeatureCoverage::new(
                if info.kind == 1 {
                    "macros"
                } else {
                    "nonworksheet_sheets"
                },
                CoverageStatus::PresentButUnsupported,
            ));
        }
        workbook.sheets.push(sheet);
    }
    native_tables::associate(&mut workbook, &mut budget)?;
    if options.include_charts && cell8 {
        let mut coverage = FeatureCoverage::new("chart_content", CoverageStatus::Extracted);
        for sheet in &workbook.sheets {
            let unsupported = sheet
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "cell8_chart_content_unsupported");
            if unsupported {
                coverage.status = CoverageStatus::PresentButUnsupported;
            }
            if unsupported || !sheet.charts.is_empty() {
                budget.text(&sheet.id)?;
                coverage.sheet_ids.push(sheet.id.clone());
            }
        }
        if !coverage.sheet_ids.is_empty() {
            budget.text(stream_name)?;
            coverage.parts.push(stream_name.to_owned());
            workbook.coverage.push(coverage);
        }
    }
    for feature in [
        "cells",
        "saved_formula_results",
        "sheet_names",
        "merged_cells",
        "number_formats",
        "row_column_metadata",
    ] {
        workbook
            .coverage
            .push(FeatureCoverage::new(feature, CoverageStatus::Extracted));
    }
    let has_drawing_text = workbook
        .sheets
        .iter()
        .any(|sheet| !sheet.drawing_text.is_empty());
    let unresolved_biff8 = !cell8
        && workbook.sheets.iter().any(|sheet| {
            sheet
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == drawing_text::BIFF8_UNRESOLVED)
        });
    let drawing_status = if unresolved_biff8 {
        CoverageStatus::PresentButUnsupported
    } else if has_drawing_text {
        CoverageStatus::Extracted
    } else {
        CoverageStatus::Unverified
    };
    let mut drawing_coverage = FeatureCoverage::new("drawing_text", drawing_status);
    drawing_coverage.detail = Some(if unresolved_biff8 {
        "Some recognized BIFF8 text boxes could not be decoded. Readable TXO paragraphs and verified placements are retained".into()
    } else if !cell8 && has_drawing_text {
        "Verified BIFF8 TXO paragraphs and associated placement are retained where available".into()
    } else if has_drawing_text {
        "Verified Cell8 TXO paragraphs and associated placement are retained where available".into()
    } else {
        "Verified Cell8 TXO text is retained separately; drawing geometry and other text layouts are unsupported".into()
    });
    workbook.coverage.push(drawing_coverage);
    let streams = workbook
        .sheets
        .iter()
        .flat_map(|sheet| &sheet.images)
        .map(|image| image.drawing_part.clone())
        .collect();
    crate::images::finish(&mut workbook, "OfficeArt", streams, |text| {
        budget.text(text)
    })?;
    let undecoded = workbook
        .sheets
        .iter()
        .flat_map(|s| &s.cells)
        .filter_map(|c| c.formula.as_ref())
        .filter(|f| f.derived_expression.is_none())
        .count();
    let mut f = FeatureCoverage::new(
        "formula_expressions",
        if undecoded == 0 {
            CoverageStatus::Extracted
        } else {
            CoverageStatus::PresentButUnsupported
        },
    );
    f.detail = Some(format!(
        "Binary postfix expressions are reconstructed as derived evidence; {undecoded} expressions have unsupported token layouts"
    ));
    workbook.coverage.push(f);
    for (feature, kind) in [
        ("shared_formulas", FormulaKind::Shared),
        ("array_formulas", FormulaKind::Array),
    ] {
        let mut physical_members = 0usize;
        let mut repeated_members = 0usize;
        let mut expressions = 0usize;
        for formula in workbook
            .sheets
            .iter()
            .flat_map(|s| &s.cells)
            .filter_map(|c| c.formula.as_ref())
            .filter(|f| f.kind == kind)
        {
            budget.time()?;
            if formula
                .attributes
                .contains_key(row_repeats::SOURCE_FORMULA_KIND)
            {
                repeated_members += 1;
            } else {
                physical_members += 1;
            }
            expressions += usize::from(formula.derived_expression.is_some());
        }
        let members = physical_members + repeated_members;
        let mut coverage = FeatureCoverage::new(
            feature,
            if members == 0 {
                CoverageStatus::Unverified
            } else if members == expressions {
                CoverageStatus::Extracted
            } else {
                CoverageStatus::PresentButUnsupported
            },
        );
        let repetition = if repeated_members == 0 {
            String::new()
        } else {
            format!(" and {repeated_members} repeated members")
        };
        let detail = format!(
            "{physical_members} physical formula cells{repetition} linked to source groups; {expressions} derived expressions reconstructed. Original member tokens and saved results are preserved; formulas are not recalculated."
        );
        budget.text(&detail)?;
        coverage.detail = Some(detail);
        workbook.coverage.push(coverage);
    }
    pivots::extract_globals(
        &records[..global_end],
        stream,
        stream_name,
        cell8,
        &mut workbook,
        &mut budget,
        pivot_streams,
    )?;
    if !workbook.binary_recalculation_ids.is_empty() {
        let mut coverage =
            FeatureCoverage::new("binary_recalculation_ids", CoverageStatus::Extracted);
        let detail = format!(
            "{} physical workbook-global calculation identifiers retained with distinct BIFF and HanCell namespaces and exact source records. Repeated identifiers are not resolved; saved formula results are not recalculated or certified fresh.",
            workbook.binary_recalculation_ids.len()
        );
        budget.metadata_item()?;
        budget.text(stream_name)?;
        budget.text(&detail)?;
        coverage.parts.push(stream_name.to_owned());
        coverage.detail = Some(detail);
        workbook.coverage.push(coverage);
    }
    let native_table_records = workbook.native_table_records.len()
        + workbook
            .sheets
            .iter()
            .map(|sheet| sheet.native_table_records.len())
            .sum::<usize>();
    if native_table_records > 0 {
        let (mut linked, mut unresolved) = (0, 0);
        for association in workbook
            .sheets
            .iter()
            .flat_map(|s| &s.native_table_associations)
        {
            if association.status == NativeTableAssociationStatus::Linked {
                linked += 1;
            } else {
                unresolved += 1;
            }
        }
        let mut coverage =
            FeatureCoverage::new("native_tables", CoverageStatus::PresentButUnsupported);
        coverage.parts.push(stream_name.to_owned());
        let mut detail = format!(
            "{native_table_records} physical Cell8 table records retained with ranges, IDs, positional fields, strings, flags, raw bytes and named definition/column properties. Derived ID associations: {linked} linked, {unresolved} unresolved. Formula tails, unknown codes/flags, effective ownership and style application remain uninterpreted. No worksheet cells are synthesized."
        );
        let (mut formula_records, mut sections, mut unresolved_formulas, mut token_expressions) =
            (0, 0, 0, 0);
        for record in &workbook.native_table_records {
            budget.time()?;
            if let Some(formulas) = &record.formula_evidence {
                formula_records += 1;
                sections += formulas.sections.len();
                token_expressions += formulas
                    .sections
                    .iter()
                    .filter(|section| section.token_expression.is_some())
                    .count();
                if formulas.status != NativeTableFormulaStatus::Complete {
                    unresolved_formulas += 1;
                }
            }
        }
        if formula_records != 0 {
            detail = format!(
                "{native_table_records} physical Cell8 table records retained with ranges, IDs, positional fields, strings, flags, raw bytes and named definition/column properties. Derived ID associations: {linked} linked, {unresolved} unresolved. Formula framing: {sections} sections across {formula_records} columns, {unresolved_formulas} columns with unresolved tails. {token_expressions} sections have reconstructed unbound token expressions; worksheet binding, other expressions, formula origins, unknown codes/flags and effective ownership remain uninterpreted. No worksheet cells are synthesized."
            );
        }
        budget.metadata_item()?;
        budget.text(stream_name)?;
        budget.text(&detail)?;
        coverage.detail = Some(detail);
        workbook.coverage.push(coverage);
    }
    let filter_records = workbook
        .sheets
        .iter()
        .map(|sheet| sheet.binary_auto_filter_records.len())
        .sum::<usize>();
    if filter_records > 0 {
        let mut coverage =
            FeatureCoverage::new("auto_filters", CoverageStatus::PresentButUnsupported);
        coverage.parts.push(stream_name.to_owned());
        let filter_ranges = workbook
            .sheets
            .iter()
            .filter(|sheet| sheet.binary_worksheet_auto_filter.is_some())
            .count();
        let detail = if filter_ranges == 0 {
            format!(
                "{filter_records} physical filter records retained with counts, flags, scalar criteria and raw bytes. Filter ranges and native table IDs are not resolved; unknown types and trailing bytes remain opaque. Criteria are not applied and row visibility is unchanged."
            )
        } else {
            format!(
                "{filter_records} physical filter records retained with counts, flags, scalar criteria and raw bytes. Saved worksheet ranges and criterion columns are linked for {filter_ranges} sheets. Row visibility comes from saved worksheet state. Criteria execution, unknown types and trailing bytes remain outside the supported scope."
            )
        };
        budget.metadata_item()?;
        budget.text(stream_name)?;
        budget.text(&detail)?;
        coverage.detail = Some(detail);
        workbook.coverage.push(coverage);
    }
    workbook.coverage.extend(coverage::unsupported_metadata(
        &records,
        stream_name,
        cell8,
        &workbook.sheets,
        &mut budget,
    )?);
    let mut comment_coverage = FeatureCoverage::new(
        "comments",
        if unsupported_comment_notes > 0 {
            CoverageStatus::PresentButUnsupported
        } else if comment_notes > 0 {
            CoverageStatus::Extracted
        } else {
            CoverageStatus::Unverified
        },
    );
    if comment_notes > 0 {
        comment_coverage.parts.push(stream_name.to_owned());
        let detail = format!(
            "Decoded {}/{} NOTE records through unique dialect-specific NOTE/OBJ/TXO associations; text runs and phonetic annotations are retained; decorative formatting is omitted",
            comment_notes - unsupported_comment_notes,
            comment_notes,
        );
        budget.text(&detail)?;
        comment_coverage.detail = Some(detail);
    }
    workbook.coverage.push(comment_coverage);
    let rich_coverage = strings::rich_coverage(&workbook, stream_name, &mut budget)?;
    workbook.coverage.push(rich_coverage);
    let derived_names = workbook
        .defined_names
        .iter()
        .filter(|name| name.attributes.contains_key("derived_expression"))
        .count();
    let mut name_coverage = FeatureCoverage::new(
        "defined_name_expressions",
        if workbook.defined_names.is_empty() {
            CoverageStatus::Unverified
        } else if derived_names == workbook.defined_names.len() {
            CoverageStatus::Extracted
        } else {
            CoverageStatus::PresentButUnsupported
        },
    );
    let detail = format!(
        "Reconstructed {derived_names}/{} definitions as derived attributes from supported origin-independent tokens; authored spelling and unresolved reference contexts remain unavailable",
        workbook.defined_names.len(),
    );
    budget.text(&detail)?;
    name_coverage.detail = Some(detail);
    workbook.coverage.push(name_coverage);
    let mut external_coverage = FeatureCoverage::new(
        "external_references",
        if workbook.external_references.is_empty() && external_names.names.iter().all(Vec::is_empty)
        {
            CoverageStatus::Unverified
        } else {
            CoverageStatus::PresentButUnsupported
        },
    );
    external_coverage.detail = Some("Verified SUPBOOK targets, XTI sheet identities and EXTERNNAME/add-in identities are preserved where decodable; external workbooks are not opened, external definitions and link caches are not evaluated, saved DDE service/topic/item identities are decoded without activation or evaluation, and OLE item payloads remain opaque".into());
    workbook.coverage.push(external_coverage);
    let mut physical_table_members = 0usize;
    let mut repeated_table_members = 0usize;
    let mut table_groups = 0usize;
    let mut metadata_records = 0usize;
    for (cell, formula) in workbook
        .sheets
        .iter()
        .flat_map(|s| &s.cells)
        .filter_map(|cell| cell.formula.as_ref().map(|formula| (cell, formula)))
    {
        budget.time()?;
        if cell
            .derived
            .iter()
            .any(|derived| derived.kind == "binary_row_repetition")
        {
            repeated_table_members += usize::from(formula.kind == FormulaKind::DataTable);
            continue;
        }
        physical_table_members += usize::from(formula.kind == FormulaKind::DataTable);
        table_groups += usize::from(formula.attributes.contains_key("binary_table_flags"));
        metadata_records += formula
            .attributes
            .keys()
            .filter(|key| key.starts_with("binary_formula_metadata_"))
            .count();
    }
    let repetition = if repeated_table_members == 0 {
        String::new()
    } else {
        format!(" and {repeated_table_members} repeated members")
    };
    for (feature, count, detail) in [
        (
            "data_tables",
            table_groups,
            format!(
                "{physical_table_members} physical saved-result cells{repetition} linked to {table_groups} TABLE records; ranges, input cells, deletion flags and original metadata are retained. No data-table evaluation or formula text is invented."
            ),
        ),
        (
            "formula_metadata",
            metadata_records,
            format!(
                "{metadata_records} shared/array/data-table source records decoded with exact physical member links and raw metadata. Expression reconstruction is reported separately."
            ),
        ),
    ] {
        let mut coverage = FeatureCoverage::new(
            feature,
            if count > 0 {
                CoverageStatus::Extracted
            } else {
                CoverageStatus::Unverified
            },
        );
        if count > 0 {
            coverage.parts.push(stream_name.to_owned());
        }
        budget.text(&detail)?;
        coverage.detail = Some(detail);
        workbook.coverage.push(coverage);
    }
    let (links, unsupported_links, tooltips, unsupported_tooltips) = hyperlink_counts;
    let mut link_coverage = FeatureCoverage::new(
        "hyperlinks",
        if unsupported_links + unsupported_tooltips > 0 {
            CoverageStatus::PresentButUnsupported
        } else if links + tooltips > 0 {
            CoverageStatus::Extracted
        } else {
            CoverageStatus::Unverified
        },
    );
    if links + tooltips > 0 {
        link_coverage.parts.push(stream_name.to_owned());
    }
    let detail = format!(
        "Decoded {}/{} HLINK records and {}/{} tooltip records with physical source offsets and payload hashes. Targets are inert text; ranges do not create cells.",
        links - unsupported_links,
        links,
        tooltips - unsupported_tooltips,
        tooltips
    );
    budget.text(&detail)?;
    link_coverage.detail = Some(detail);
    workbook.coverage.push(link_coverage);
    if !unknown.is_empty() {
        let mut coverage = FeatureCoverage::new(
            "legacy_extension_records",
            CoverageStatus::PresentButUnsupported,
        );
        coverage.parts.push(stream_name.into());
        coverage.detail = Some(
            unknown
                .iter()
                .map(|(id, n)| format!("0x{id:04x}: {n}"))
                .collect::<Vec<_>>()
                .join(", "),
        );
        workbook.coverage.push(coverage);
        workbook.diagnostics.push(Diagnostic::new("legacy_extensions_preserved_in_source",Severity::Warning,"HanCell extension records are present; their effects on layout and other workbook features remain unsupported"));
    }
    workbook.extraction_status = ExtractionStatus::Partial;
    budget.time()?;
    Ok(workbook)
}

fn defined_name<'a>(
    record: Record<'a>,
    cell8: bool,
    sheets: &[String],
    budget: &mut Budget<'_>,
) -> Result<(DefinedName, &'a [u8], &'a [u8]), PackageError> {
    let b = record.data;
    if b.len() < 14 {
        return Err(malformed("short defined-name record"));
    }
    let flags = read_u16(b, 0)?;
    let cch = b[3] as usize;
    let tokens_len = read_u16(b, 4)? as usize;
    let scope = read_u16(b, 8)?;
    let (raw_name, begin) = {
        let mut bytes = vec![cch as u8];
        bytes.extend_from_slice(
            b.get(14..)
                .ok_or_else(|| malformed("short defined-name text"))?,
        );
        let flags = *bytes
            .get(1)
            .ok_or_else(|| malformed("missing name encoding flag"))?;
        let size = 2 + cch * if cell8 || flags & 1 != 0 { 2 } else { 1 };
        let s = strings::simple(
            bytes
                .get(..size)
                .ok_or_else(|| malformed("truncated defined-name text"))?,
            cell8,
            true,
            budget,
        )?;
        (s, 14 + size - 1)
    };
    let name = if flags & 0x20 != 0 {
        let id = raw_name
            .chars()
            .next()
            .ok_or_else(|| malformed("missing built-in name identifier"))? as u32;
        if raw_name.chars().count() != 1 {
            return Err(malformed("built-in name has more than one identifier"));
        }
        format!(
            "_xlnm.{}",
            match id {
                6 => "Print_Area".into(),
                7 => "Print_Titles".into(),
                13 => "_FilterDatabase".into(),
                _ => format!("Builtin_{id}"),
            }
        )
    } else {
        raw_name
    };
    let tokens = b
        .get(
            begin
                ..begin
                    .checked_add(tokens_len)
                    .ok_or_else(|| malformed("defined-name token overflow"))?,
        )
        .ok_or_else(|| malformed("truncated defined-name tokens"))?;
    let mut attrs = BTreeMap::new();
    attrs.insert("binary_tokens_hex".into(), budget.hex(tokens)?);
    attrs.insert("binary_record_offset".into(), record.offset.to_string());
    attrs.insert("binary_flags".into(), flags.to_string());
    attrs.insert("binary_name_record_hex".into(), budget.hex(record.data)?);
    let extra = &b[begin + tokens_len..];
    if !extra.is_empty() {
        attrs.insert("binary_extra_hex".into(), budget.hex(extra)?);
    }
    let definition = String::new();
    let scope = if scope == 0 {
        NameScope::Workbook
    } else if (scope as usize) <= sheets.len() {
        NameScope::Sheet {
            sheet_id: format!("sheet{scope}"),
        }
    } else {
        NameScope::Unresolved {
            local_sheet_id: scope.to_string(),
        }
    };
    Ok((
        DefinedName {
            name,
            definition,
            scope,
            hidden: flags & 1 != 0,
            attributes: attrs,
            resolved_ranges: Vec::new(),
        },
        tokens,
        extra,
    ))
}

fn scalar_number(number: f64) -> (RawValue, CellValue) {
    if number.is_finite() {
        (
            RawValue::Text(number.to_string()),
            CellValue::Number(number),
        )
    } else {
        let raw = format!("0x{:016x}", number.to_bits());
        (
            RawValue::Text(raw.clone()),
            CellValue::Unsupported {
                storage_type: Some("nonfinite_binary_f64".into()),
                raw: Some(raw),
            },
        )
    }
}

fn rk_number(bytes: &[u8], at: usize) -> Result<f64, PackageError> {
    let bits = read_u32(bytes, at)?;
    let value = if bits & 2 != 0 {
        (bits as i32 >> 2) as f64
    } else {
        f64::from_bits(((bits & 0xfffffffc) as u64) << 32)
    };
    Ok(if bits & 1 != 0 { value / 100.0 } else { value })
}

fn error_value(byte: u8) -> CellValue {
    let error = match byte {
        0 => "#NULL!",
        7 => "#DIV/0!",
        15 => "#VALUE!",
        23 => "#REF!",
        29 => "#NAME?",
        36 => "#NUM!",
        42 => "#N/A",
        43 => "#GETTING_DATA",
        _ => {
            return CellValue::Unsupported {
                storage_type: Some("binary_error".into()),
                raw: Some(byte.to_string()),
            };
        }
    };
    CellValue::Error(error.into())
}

fn charged_number_format<'a>(
    index: u16,
    styles: &'a Styles,
    budget: &mut Budget<'_>,
) -> Result<(Option<u32>, Option<&'a str>), PackageError> {
    let format = styles.cell_formats.get(index as usize);
    let id = format.and_then(|f| f.number_format_id);
    let custom = id.and_then(|id| styles.number_formats.iter().find(|f| f.id == id));
    let code = custom.map(|format| format.format_code.as_str());
    if let Some(code) = code {
        budget.text(code)?;
    }
    Ok((id, code))
}

fn style(index: u16, styles: &Styles, budget: &mut Budget<'_>) -> Result<CellStyle, PackageError> {
    let (id, custom) = charged_number_format(index, styles, budget)?;
    let (code, origin) = if let Some(code) = custom {
        (Some(code.to_owned()), NumberFormatOrigin::Custom)
    } else if id.is_some_and(|n| n <= 163) {
        (None, NumberFormatOrigin::BuiltIn)
    } else {
        (None, NumberFormatOrigin::Unresolved)
    };
    Ok(CellStyle {
        style_index: Some(index as u32),
        number_format_id: id,
        number_format_code: code,
        number_format_origin: origin,
        apply_number_format: Some(true),
        ..Default::default()
    })
}

fn physical_cell_bytes<'a>(
    record: Record<'a>,
    stream: &'a [u8],
    budget: &mut Budget<'_>,
    local_range: Option<Range<usize>>,
) -> Result<(&'a [u8], Option<u64>), PackageError> {
    budget.cell()?;
    let end = record
        .offset
        .checked_add(record.header_size())
        .and_then(|n| n.checked_add(record.data.len()))
        .ok_or_else(|| malformed("record evidence offset overflow"))?;
    let (raw, raw_offset) = if let Some(range) = local_range {
        let absolute = record.offset + record.header_size() + range.start;
        (
            record
                .data
                .get(range)
                .ok_or_else(|| malformed("cell evidence lies outside record"))?,
            Some(absolute as u64),
        )
    } else {
        (
            stream
                .get(record.offset..end)
                .ok_or_else(|| malformed("record evidence lies outside stream"))?,
            None,
        )
    };
    Ok((raw, raw_offset))
}

struct CellSources<'a> {
    stream: &'a [u8],
    stream_name: &'a str,
    styles: &'a Styles,
}

impl CellSources<'_> {
    fn charge_discarded_cell(
        &self,
        record: Record<'_>,
        xf: u16,
        budget: &mut Budget<'_>,
        local_range: Option<Range<usize>>,
    ) -> Result<(), PackageError> {
        let (raw, _) = physical_cell_bytes(record, self.stream, budget, local_range)?;
        budget.charge_hex(raw)?;
        charged_number_format(xf, self.styles, budget)?;
        budget.text(self.stream_name)
    }

    fn physical_cell(
        &self,
        record: Record<'_>,
        address: CellAddress,
        xf: u16,
        stored: StoredCell,
        budget: &mut Budget<'_>,
        local_range: Option<Range<usize>>,
    ) -> Result<Cell, PackageError> {
        let (raw, raw_offset) = physical_cell_bytes(record, self.stream, budget, local_range)?;
        let raw_hex = budget.hex(raw)?;
        let mut cell = Cell::new(address, stored);
        cell.style = Some(style(xf, self.styles, budget)?);
        budget.text(self.stream_name)?;
        cell.binary_source = Some(Box::new(BinaryRecordEvidence {
            stream: self.stream_name.into(),
            offset: record.offset as u64,
            record_id: record.id,
            raw_hex,
            raw_offset,
        }));
        Ok(cell)
    }
}

fn coordinate(bytes: &[u8], cell8: bool) -> Result<(CellAddress, u16, usize), PackageError> {
    let width = if cell8 { 4 } else { 2 };
    let row = if cell8 {
        read_u32(bytes, 0)?
    } else {
        read_u16(bytes, 0)? as u32
    };
    let col = read_u16(bytes, width)? as u32;
    if !cell8 && (row >= 65536 || col >= 256) {
        return Err(malformed("BIFF8 cell coordinate is out of range"));
    }
    let address = CellAddress::from_zero_based(row, col)
        .map_err(|_| malformed("cell coordinate is out of range"))?;
    Ok((address, read_u16(bytes, width + 2)?, width + 4))
}

enum SheetCells {
    Ordered(Vec<Cell>),
    Indexed(BTreeMap<CellAddress, Cell>),
}

impl SheetCells {
    fn new(require_index: bool) -> Self {
        if require_index {
            Self::Indexed(BTreeMap::new())
        } else {
            Self::Ordered(Vec::new())
        }
    }

    fn get_mut(&mut self, address: &CellAddress) -> Option<&mut Cell> {
        match self {
            Self::Ordered(cells) => {
                let index = cells
                    .binary_search_by_key(address, |cell| cell.address)
                    .ok()?;
                Some(&mut cells[index])
            }
            Self::Indexed(cells) => cells.get_mut(address),
        }
    }

    fn into_ordered(self) -> Vec<Cell> {
        match self {
            Self::Ordered(cells) => cells,
            Self::Indexed(cells) => cells.into_values().collect(),
        }
    }
}

fn insert_cell(
    cells: &mut SheetCells,
    cell: Cell,
    cell8: bool,
    stream: &[u8],
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    use std::collections::btree_map::Entry;
    let cells = match cells {
        SheetCells::Ordered(ordered) => {
            debug_assert!(
                ordered
                    .last()
                    .is_none_or(|last| last.address < cell.address)
            );
            ordered.push(cell);
            return Ok(());
        }
        SheetCells::Indexed(index) => index,
    };
    match cells.entry(cell.address) {
        Entry::Vacant(entry) => {
            entry.insert(cell);
        }
        Entry::Occupied(mut entry) => {
            let blank = |cell: &Cell| {
                cell.formula.is_none()
                    && cell.stored.storage_type == CellStorageType::Blank
                    && cell
                        .binary_source
                        .as_ref()
                        .is_some_and(|source| matches!(source.record_id, 0x0201 | 0x00be))
            };
            let previous_blank = blank(entry.get());
            let incoming_blank = blank(&cell);
            let previous_xf = entry
                .get()
                .style
                .as_ref()
                .and_then(|style| style.style_index);
            let incoming_xf = cell.style.as_ref().and_then(|style| style.style_index);
            let same_xf = previous_xf.is_some() && previous_xf == incoming_xf;
            if cell8 || (!previous_blank && !incoming_blank) {
                return Err(malformed(format!("duplicate cell {}", cell.address)));
            }
            let redundant = if previous_blank && !incoming_blank {
                std::mem::replace(entry.get_mut(), cell)
            } else {
                cell
            };
            let selected = entry.get_mut();
            selected.derived.extend(redundant.derived);
            if !same_xf {
                selected.style = None;
            }
            let evidence = redundant
                .binary_source
                .ok_or_else(|| malformed("duplicate BLANK lacks source evidence"))?;
            let message = if same_xf {
                format!(
                    "{} has an overlapping BLANK with the same XF at Workbook byte {}; selected the value-bearing cell when present and retained the redundant BLANK source bytes",
                    selected.address, evidence.offset
                )
            } else {
                format!(
                    "{} has an overlapping BLANK at Workbook byte {} with conflicting XF indices {previous_xf:?} and {incoming_xf:?}; retained the stored value and both source records; cell style is unresolved",
                    selected.address, evidence.offset
                )
            };
            budget.text(&message)?;
            let mut diagnostic = Diagnostic::new(
                if same_xf {
                    "legacy_redundant_blank_cell"
                } else {
                    "legacy_blank_style_ambiguity"
                },
                Severity::Warning,
                message,
            );
            diagnostic.part = Some(evidence.stream.clone());
            sheet.diagnostics.push(diagnostic);
            let mut value = serde_json::to_value(&evidence)
                .map_err(|_| malformed("cannot encode redundant BLANK evidence"))?;
            if evidence.raw_offset.is_some() {
                let start = evidence.offset as usize;
                let size = read_u16(stream, start + 2)? as usize;
                let raw = stream
                    .get(start..start + 4 + size)
                    .ok_or_else(|| malformed("redundant BLANK source record is truncated"))?;
                value["physical_record_hex"] = serde_json::Value::String(budget.hex(raw)?);
            }
            if let Some(source) = selected
                .binary_source
                .as_ref()
                .filter(|source| source.raw_offset.is_some())
            {
                let start = source.offset as usize;
                let size = read_u16(stream, start + 2)? as usize;
                let raw = stream
                    .get(start..start + 4 + size)
                    .ok_or_else(|| malformed("selected overlapping source record is truncated"))?;
                value["selected_physical_record_hex"] = serde_json::Value::String(budget.hex(raw)?);
                value["selected_physical_record_offset"] = serde_json::Value::from(source.offset);
            }
            selected.derived.push(DerivedContent {
                kind: "legacy_redundant_blank_source".into(),
                value,
                provenance: DerivationProvenance {
                    method: "blank_value_reconciliation".into(),
                    version: Some("1".into()),
                    sources: Vec::new(),
                    assumptions: vec![if same_xf {
                        "An overlapping BLANK with the same XF adds no conflicting stored value"
                            .into()
                    } else {
                        "The BLANK adds no stored value; conflicting styles remain unresolved"
                            .into()
                    }],
                },
            });
        }
    }
    Ok(())
}

#[derive(Default)]
struct SheetFeatureCounts {
    omitted_cells: u64,
    notes: usize,
    unsupported_notes: usize,
    links: usize,
    unsupported_links: usize,
    tooltips: usize,
    unsupported_tooltips: usize,
    drawing_text_locations: Vec<drawing_text::TextLocation>,
    /// Indices in the physical filter records. None when view boundaries are uncertain.
    custom_view_filter_ranges: Option<Vec<Range<usize>>>,
}

fn modern_substream_end(records: &[Record<'_>], begin: usize) -> Option<usize> {
    let mut depth = 1usize;
    records[begin + 1..]
        .iter()
        .position(|record| {
            match record.id {
                0x0809 => depth += 1,
                0x000a => depth -= 1,
                _ => {}
            }
            depth == 0
        })
        .map(|index| begin + 1 + index)
}

#[cfg(test)]
mod tests;
