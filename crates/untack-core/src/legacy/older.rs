//! Original BIFF2/3/4 worksheet streams and BIFF5/7 workbook streams.
//!
//! Layouts follow OpenOffice's Excel File Format documentation, §§2.5.2,
//! 2.5.13, 5.8, 5.33, 5.35, 5.49–50, 5.63, 5.68–71, 5.87–89,
//! 5.95, 5.102 and 5.115: <https://www.openoffice.org/sc/excelfileformat.pdf>.
//! No bytes, BOF versions, coordinates or formula tokens are rewritten.

use super::{Budget, formula, record};
use crate::{
    address::{CellAddress, CellRange},
    limits::Limits,
    model::*,
    package::{PackageError, PackageFormat},
};
use record::{Record, exact, malformed, read_u16, read_u32};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

#[path = "codepages.rs"]
mod codepages;
#[path = "older_links.rs"]
mod links;
mod worksheet;
#[path = "older_workspace.rs"]
mod workspace;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Version {
    Two,
    Three,
    Four,
    Five,
    MacFive,
}

impl Version {
    fn from_bof(record: Record<'_>) -> Result<Self, PackageError> {
        Ok(match record.id {
            0x0009 => Self::Two,
            0x0209 => Self::Three,
            0x0409 => Self::Four,
            0x0809 => match read_u16(record.data, 0)? {
                0x0200 => Self::Two,
                0x0300 => Self::Three,
                0x0400 => Self::Four,
                0x0000 | 0x0500 => Self::Five,
                0x0580 => Self::MacFive,
                value => {
                    return Err(unsupported(format!(
                        "unsupported older BIFF version 0x{value:04x}"
                    )));
                }
            },
            _ => return Err(malformed("missing older BIFF BOF")),
        })
    }
    fn workbook(self) -> bool {
        matches!(self, Self::Five | Self::MacFive)
    }
    fn label(self) -> &'static str {
        match self {
            Self::Two => "BIFF2",
            Self::Three => "BIFF3",
            Self::Four => "BIFF4",
            Self::Five => "BIFF5/7 (0x0500)",
            Self::MacFive => "BIFF5 Macintosh (0x0580)",
        }
    }
    fn formula_version(self) -> u8 {
        match self {
            Self::Two => 2,
            Self::Three => 3,
            Self::Four => 4,
            Self::Five | Self::MacFive => 5,
        }
    }
}

fn unsupported(reason: impl Into<String>) -> PackageError {
    PackageError::UnsupportedFormat {
        format: PackageFormat::OleCompound,
        reason: reason.into(),
    }
}

fn is_bof(id: u16) -> bool {
    matches!(id, 0x0009 | 0x0209 | 0x0409 | 0x0809)
}

/// End of the BOF's substream, accounting for embedded charts.
fn substream_end(records: &[Record<'_>], start: usize) -> Result<usize, PackageError> {
    let mut depth = 0usize;
    for (index, record) in records.iter().enumerate().skip(start) {
        if is_bof(record.id) {
            depth += 1;
        }
        if record.id == 0x000a {
            exact(record.data, 0, "EOF")?;
            depth = depth
                .checked_sub(1)
                .ok_or_else(|| malformed("unmatched older BIFF EOF"))?;
            if depth == 0 {
                return Ok(index);
            }
        }
    }
    Err(malformed("missing older BIFF substream EOF"))
}

#[derive(Clone, Copy)]
pub(super) struct CodePage(pub(super) u16);

impl CodePage {
    pub(super) fn decode(
        self,
        bytes: &[u8],
        budget: &mut Budget<'_>,
    ) -> Result<String, PackageError> {
        budget.string_bound(bytes.len())?;
        if let Some(decoded) = codepages::decode(self.0, bytes) {
            let value = decoded.map_err(malformed)?;
            budget.text(&value)?;
            return Ok(value);
        }
        let encoding = match self.0 {
            // No CODEPAGE is common in third-party BIFF5 writers. Preserve
            // all byte values with the same Latin-1 default as xlrd.
            0 | 28591 => None,
            367 | 20127 if bytes.is_ascii() => None,
            367 | 20127 => return Err(malformed("non-ASCII bytes in declared ASCII BIFF text")),
            874 => Some(encoding_rs::WINDOWS_874),
            932 => Some(encoding_rs::SHIFT_JIS),
            936 => Some(encoding_rs::GBK),
            949 => Some(encoding_rs::EUC_KR),
            950 => Some(encoding_rs::BIG5),
            1250 => Some(encoding_rs::WINDOWS_1250),
            1251 => Some(encoding_rs::WINDOWS_1251),
            1252 | 32769 => Some(encoding_rs::WINDOWS_1252),
            1253 => Some(encoding_rs::WINDOWS_1253),
            1254 => Some(encoding_rs::WINDOWS_1254),
            1255 => Some(encoding_rs::WINDOWS_1255),
            1256 => Some(encoding_rs::WINDOWS_1256),
            1257 => Some(encoding_rs::WINDOWS_1257),
            1258 => Some(encoding_rs::WINDOWS_1258),
            10000 | 32768 => Some(encoding_rs::MACINTOSH),
            10007 => Some(encoding_rs::X_MAC_CYRILLIC),
            1200 => Some(encoding_rs::UTF_16LE),
            1201 => Some(encoding_rs::UTF_16BE),
            65001 => Some(encoding_rs::UTF_8),
            value => {
                return Err(unsupported(format!(
                    "older BIFF text codepage {value} is unsupported"
                )));
            }
        };
        let value = if let Some(encoding) = encoding {
            encoding
                .decode_without_bom_handling_and_without_replacement(bytes)
                .ok_or_else(|| malformed(format!("invalid text for BIFF codepage {}", self.0)))?
                .into_owned()
        } else {
            bytes.iter().map(|byte| char::from(*byte)).collect()
        };
        budget.text(&value)?;
        Ok(value)
    }

    pub(super) fn counted(
        self,
        bytes: &[u8],
        at: usize,
        wide_length: bool,
        budget: &mut Budget<'_>,
    ) -> Result<(String, usize), PackageError> {
        let (length, start) = if wide_length {
            (read_u16(bytes, at)? as usize, at + 2)
        } else {
            (
                *bytes
                    .get(at)
                    .ok_or_else(|| malformed("missing byte string length"))?
                    as usize,
                at + 1,
            )
        };
        let end = start
            .checked_add(length)
            .ok_or_else(|| malformed("byte string length overflow"))?;
        let raw = bytes
            .get(start..end)
            .ok_or_else(|| malformed("truncated older BIFF byte string"))?;
        Ok((self.decode(raw, budget)?, end))
    }
}

struct SheetInfo {
    name: String,
    record_index: usize,
    visibility: u8,
    kind: u8,
}

#[cfg(test)]
pub(super) fn parse_stream(
    stream: &[u8],
    stream_name: &str,
    source: SourceFile,
    limits: &Limits,
    started: Instant,
) -> Result<Workbook, PackageError> {
    parse_stream_with_pivots(stream, stream_name, source, limits, started, None)
}

pub(super) fn parse_stream_with_pivots(
    stream: &[u8],
    stream_name: &str,
    source: SourceFile,
    limits: &Limits,
    started: Instant,
    pivot_streams: Option<&BTreeMap<String, Vec<u8>>>,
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
    let records = record::frame(stream, false, limits, started)?;
    let streams = WorkbookStreams {
        stream,
        stream_name,
        pivot_streams,
    };
    parse_records(&records, &streams, source, &mut budget, None, 0)
}

struct WorkbookStreams<'a> {
    stream: &'a [u8],
    stream_name: &'a str,
    pivot_streams: Option<&'a BTreeMap<String, Vec<u8>>>,
}

fn parse_records(
    records: &[Record<'_>],
    streams: &WorkbookStreams<'_>,
    source: SourceFile,
    budget: &mut Budget<'_>,
    raw_context: Option<(&str, CodePage)>,
    external_reference_base: usize,
) -> Result<Workbook, PackageError> {
    let limits = budget.limits;
    let first = *records
        .first()
        .ok_or_else(|| malformed("empty older BIFF stream"))?;
    let version = Version::from_bof(first)?;
    // Encrypted BIFF record headers remain readable while record payloads do
    // not. Reject before treating any encrypted value as plaintext evidence.
    if records.iter().any(|record| record.id == 0x002f) {
        return Err(PackageError::UnsupportedFormat {
            format: PackageFormat::Encrypted,
            reason: "encrypted BIFF FILEPASS records require an explicit password; use --password-file or the password extraction API".into(),
        });
    }
    if read_u16(first.data, 2)? == 0x100 {
        return workspace::parse(
            records,
            streams,
            source,
            version,
            budget,
            external_reference_base,
        );
    }
    let WorkbookStreams {
        stream,
        stream_name,
        pivot_streams,
    } = *streams;
    let first_end = substream_end(records, 0)?;
    let global = if version.workbook() {
        if read_u16(first.data, 2)? != 5 {
            return Err(malformed("older workbook BOF is not globals"));
        }
        &records[1..first_end]
    } else {
        if !matches!(read_u16(first.data, 2)?, 0x0010 | 0x0020 | 0x0040) {
            return Err(unsupported("BIFF2/3/4 workspace streams are unsupported"));
        }
        if first_end + 1 != records.len() {
            return Err(malformed("records after raw BIFF worksheet EOF"));
        }
        &records[1..first_end]
    };
    // Worksheet-local BIFF2–4 metadata shares the physical stream with
    // embedded chart substreams. Their own CODEPAGE/DATEMODE/NAME/FORMAT/XF
    // records must not change the containing worksheet's interpretation.
    let top_level_global = global.iter().any(|record| is_bof(record.id)).then(|| {
        let mut depth = 0usize;
        global
            .iter()
            .copied()
            .filter(|record| {
                if is_bof(record.id) {
                    depth += 1;
                    return false;
                }
                if record.id == 10 && depth > 0 {
                    depth -= 1;
                    return false;
                }
                depth == 0
            })
            .collect::<Vec<_>>()
    });
    let global = top_level_global.as_deref().unwrap_or(global);
    let cp = global
        .iter()
        .find(|record| record.id == 0x0042)
        .map(|record| read_u16(record.data, 0))
        .transpose()?;
    let codepage = CodePage(cp.unwrap_or(if let Some((_, codepage)) = raw_context {
        codepage.0
    } else if version == Version::MacFive {
        10000
    } else {
        0
    }));
    let mut workbook = Workbook::new(
        source,
        DetectedFormat::BiffSpreadsheet,
        ExtractorInfo {
            name: env!("CARGO_PKG_NAME").into(),
            version: crate::EXTRACTOR_VERSION.into(),
            backend: "sparse-legacy-records".into(),
            backend_version: "1".into(),
        },
    );
    workbook.format_version = Some(version.label().into());
    workbook.extraction_status = ExtractionStatus::Partial;
    workbook.date_system = DateSystem::Excel1900;
    if cp.is_none() && raw_context.is_none() {
        workbook.diagnostics.push(Diagnostic::new("legacy_codepage_absent", Severity::Warning,
            "No CODEPAGE is stored; byte strings use the documented decoder default (Latin-1, or Macintosh Roman for BIFF 0x0580)"));
    }
    for record in global.iter().filter(|record| record.id == 0x0022) {
        exact(record.data, 2, "DATEMODE")?;
        workbook.date_system = match read_u16(record.data, 0)? {
            0 => DateSystem::Excel1900,
            1 => DateSystem::Excel1904,
            _ => return Err(malformed("invalid older BIFF date system")),
        };
    }
    workbook.styles = parse_styles(global, stream_name, version, codepage, budget)?;
    let mut infos = Vec::new();
    if version.workbook() {
        let offsets: BTreeMap<usize, usize> = records
            .iter()
            .enumerate()
            .map(|(i, r)| (r.offset, i))
            .collect();
        let mut seen = BTreeSet::new();
        for record in global.iter().filter(|record| record.id == 0x0085) {
            Limits::check("sheets", infos.len() as u64 + 1, limits.max_sheets)?;
            let b = record.data;
            let offset = read_u32(b, 0)? as usize;
            if !seen.insert(offset) {
                return Err(malformed("duplicate older BIFF sheet offset"));
            }
            let index = *offsets
                .get(&offset)
                .ok_or_else(|| malformed("older BIFF sheet offset is not a record boundary"))?;
            if index <= first_end || !is_bof(records[index].id) {
                return Err(malformed(
                    "older BIFF sheet offset does not point to sheet BOF",
                ));
            }
            let visibility = *b.get(4).ok_or_else(|| malformed("short BOUNDSHEET"))?;
            if visibility > 2 {
                return Err(malformed("invalid older BIFF sheet visibility"));
            }
            let kind = *b.get(5).ok_or_else(|| malformed("short BOUNDSHEET"))?;
            let (name, end) = codepage.counted(b, 6, false, budget)?;
            exact(b, end, "BOUNDSHEET")?;
            infos.push(SheetInfo {
                name,
                record_index: index,
                visibility,
                kind,
            });
        }
        // Every top-level sheet must be accounted for, even if its features
        // are unsupported. A boundsheet may not hide an unreferenced stream.
        let mut next = first_end + 1;
        let mut top_level = BTreeSet::new();
        while next < records.len() {
            top_level.insert(records[next].offset);
            if !seen.contains(&records[next].offset) {
                return Err(malformed("unreferenced older BIFF sheet substream"));
            }
            next = substream_end(records, next)? + 1;
        }
        if top_level != seen {
            return Err(malformed(
                "BOUNDSHEET references an embedded older BIFF substream",
            ));
        }
    } else {
        Limits::check("sheets", 1, limits.max_sheets)?;
        infos.push(SheetInfo {
            name: raw_context.map_or("Sheet 1", |(name, _)| name).into(),
            record_index: 0,
            visibility: 0,
            kind: if read_u16(first.data, 2)? == 0x0020 {
                2
            } else {
                0
            },
        });
        if raw_context.is_none() {
            workbook.diagnostics.push(Diagnostic::new("legacy_raw_sheet_name_absent", Severity::Info,
            "A standalone BIFF worksheet stores no sheet name; Sheet 1 is an extractor-assigned label"));
        }
    }
    let sheet_names = infos
        .iter()
        .map(|info| info.name.clone())
        .collect::<Vec<_>>();
    let mut global_links = links::extract(
        global,
        stream_name,
        version,
        codepage,
        links::Scope {
            sheet_names: &sheet_names,
            // BIFF2–4 sheet streams have one document-local NAME/link table,
            // including when embedded in BIFF4W (Excel 4 SDK chSelf encoding).
            current_sheet: (!version.workbook()).then_some(0),
            reference_base: external_reference_base,
        },
        &mut workbook.diagnostics,
        budget,
    )?;
    workbook
        .external_references
        .append(&mut global_links.references);
    let mut name_expressions = Vec::new();
    for record in global
        .iter()
        .filter(|record| matches!(record.id, 0x0018 | 0x0218))
    {
        budget.metadata_item()?;
        let (mut name, expression) = parse_name(
            *record,
            version,
            codepage,
            &sheet_names,
            &global_links,
            budget,
        )?;
        if raw_context.is_some() {
            name.scope = NameScope::Sheet {
                sheet_id: "sheet1".into(),
            };
        }
        workbook.defined_names.push(name);
        name_expressions.push(expression);
    }
    let mut local_names = BTreeSet::new();
    for name in &workbook.defined_names {
        if !matches!(name.scope, NameScope::Workbook) {
            let key = formula::name_case_key(&name.name);
            budget.text(&key)?;
            local_names.insert(key);
        }
    }
    // PtgName outside a sheet wrapper selects the document-local NAME table.
    // Wrapped external operands are resolved separately by the formula decoder.
    let mut names = Vec::new();
    for name in &workbook.defined_names {
        let reference = match &name.scope {
            NameScope::Workbook => formula::workbook_name_reference(&name.name, &local_names),
            NameScope::Sheet { sheet_id } => sheet_id
                .strip_prefix("sheet")
                .and_then(|id| id.parse::<usize>().ok())
                .and_then(|id| id.checked_sub(1))
                .and_then(|id| sheet_names.get(id))
                .and_then(|sheet| formula::name_reference(&name.name, Some(sheet))),
            NameScope::Unresolved { .. } => None,
        }
        .unwrap_or_default();
        budget.text(&reference)?;
        names.push(reference);
    }
    let context = global_links.formula_context(&sheet_names, &names);
    for (name, expression) in workbook.defined_names.iter_mut().zip(name_expressions) {
        match formula::decode_older(
            expression.tokens,
            expression.extra,
            &context,
            version.formula_version(),
            true,
            &mut |bytes| {
                codepage
                    .decode(bytes, budget)
                    .map_err(|error| error.to_string())
            },
        ) {
            Ok(decoded) => {
                if decoded.qualified_self_names {
                    name.attributes.insert("name_qualification_assumption".into(),
                        "Canonical workbook index [0] selects this workbook's global NAME and avoids sheet-local name shadowing; original authored spelling is unavailable".into());
                }
                budget.text(&decoded.expression)?;
                name.attributes
                    .insert("derived_expression".into(), decoded.expression);
                name.attributes.insert(
                    "expression_origin".into(),
                    "legacy_postfix_token_decode".into(),
                );
                name.attributes.insert(
                    "binary_formula_extra_bytes_used".into(),
                    decoded.extra_bytes_used.to_string(),
                );
                let mut at = decoded.extra_bytes_used;
                for (field, &length) in ["menu", "description", "help_topic", "status_bar"]
                    .into_iter()
                    .zip(expression.ui_lengths)
                {
                    let end = at + usize::from(length);
                    let value = codepage.decode(
                        expression
                            .extra
                            .get(at..end)
                            .ok_or_else(|| malformed("truncated older NAME UI text"))?,
                        budget,
                    )?;
                    if length != 0 {
                        name.attributes
                            .insert(format!("binary_name_{field}_text"), value);
                    }
                    at = end;
                }
            }
            Err(error) => {
                budget.text(&error)?;
                name.attributes
                    .insert("expression_decode_error".into(), error);
            }
        }
    }
    let mut unsupported_records = BTreeMap::<u16, u64>::new();
    for (order, info) in infos.iter().enumerate() {
        budget.text(&info.name)?;
        budget.text(stream_name)?;
        let mut sheet = Sheet::new(
            format!("sheet{}", order + 1),
            &info.name,
            order as u32,
            stream_name,
        );
        sheet.source_sheet_id = Some(format!("offset:{}", records[info.record_index].offset));
        sheet.visibility = match info.visibility {
            1 => SheetVisibility::Hidden,
            2 => SheetVisibility::VeryHidden,
            _ => SheetVisibility::Visible,
        };
        let end = substream_end(records, info.record_index)?;
        let bof = records[info.record_index];
        let subtype = read_u16(bof.data, 2)?;
        if version.workbook() {
            let stored_version = read_u16(bof.data, 0)?;
            if bof.id != 0x0809 || !matches!(stored_version, 0x0000 | 0x0500 | 0x0580 | 0x0600) {
                return Err(malformed("incompatible older BIFF sheet BOF version"));
            }
        }
        let valid_subtype = match info.kind {
            0 => matches!(subtype, 0x0010 | 0x0040),
            2 => subtype == 0x0020 || (version == Version::MacFive && subtype == 0x8000),
            6 => subtype == 0x0006,
            _ => true,
        };
        if !valid_subtype {
            return Err(malformed(
                "older BIFF sheet kind disagrees with BOF subtype",
            ));
        }
        let mut sheet_links = links::extract(
            &records[info.record_index + 1..end],
            stream_name,
            version,
            codepage,
            links::Scope {
                sheet_names: &sheet_names,
                current_sheet: Some(order),
                reference_base: external_reference_base + workbook.external_references.len(),
            },
            &mut sheet.diagnostics,
            budget,
        )?;
        workbook
            .external_references
            .append(&mut sheet_links.references);
        if info.kind == 0 {
            let context = sheet_links.formula_context(&sheet_names, &names);
            worksheet::parse_sheet(
                &records[info.record_index + 1..end],
                worksheet::SheetSources {
                    cells: super::CellSources {
                        stream,
                        stream_name,
                        styles: &workbook.styles,
                    },
                    version,
                    codepage,
                },
                &context,
                &mut sheet,
                budget,
                &mut unsupported_records,
            )?;
            if version.workbook() {
                super::pivots::extract_older_sheet(
                    &records[info.record_index + 1..end],
                    stream,
                    stream_name,
                    codepage,
                    &mut sheet,
                    budget,
                )?;
            }
        }
        if info.kind != 0 {
            for record in &records[info.record_index + 1..end] {
                *unsupported_records.entry(record.id).or_default() += 1;
            }
            let mut diagnostic = Diagnostic::new(
                "legacy_nonworksheet_sheet",
                Severity::Warning,
                format!(
                    "Sheet type 0x{:02x} is retained without executing content. Stored chart caches use cache positions rather than worksheet cell addresses",
                    info.kind
                ),
            );
            diagnostic.part = Some(stream_name.into());
            budget.text(&diagnostic.message)?;
            sheet.diagnostics.push(diagnostic);
            let byte_end = records[end].byte_range().end;
            let mut diagnostic = Diagnostic::new(
                if info.kind == 2 {
                    "legacy_chart_substream_source"
                } else {
                    "legacy_nonworksheet_substream_source"
                },
                Severity::Warning,
                format!(
                    "Nonworksheet substream at Workbook bytes {}..{byte_end}; {}",
                    bof.offset,
                    if info.kind == 2 {
                        "chart rendering is outside extraction scope".into()
                    } else {
                        format!("raw_hex={}", budget.hex(&stream[bof.offset..byte_end])?)
                    }
                ),
            );
            diagnostic.part = Some(stream_name.into());
            budget.text(&diagnostic.message)?;
            sheet.diagnostics.push(diagnostic);
        }
        for cell in &mut sheet.cells {
            let group_anchor = cell
                .formula
                .as_ref()
                .and_then(|formula| formula.attributes.get("binary_group_anchor"))
                .and_then(|text| text.parse::<CellAddress>().ok());
            if let Some(derived) = cell
                .formula
                .as_mut()
                .and_then(|formula| formula.derived_expression.as_mut())
            {
                derived.provenance.sources.push(SourceRef {
                    file_hash: workbook.source.sha256.clone(),
                    sheet_id: sheet.id.clone(),
                    range: CellRange::single(cell.address),
                });
                if let Some(anchor) = group_anchor.filter(|anchor| *anchor != cell.address) {
                    derived.provenance.sources.push(SourceRef {
                        file_hash: workbook.source.sha256.clone(),
                        sheet_id: sheet.id.clone(),
                        range: CellRange::single(anchor),
                    });
                }
            }
        }
        workbook.sheets.push(sheet);
    }
    if version.workbook() {
        super::pivots::extract_older_globals(
            global,
            stream,
            stream_name,
            codepage,
            &mut workbook,
            budget,
            pivot_streams,
        )?;
    }
    let has_formulas = workbook
        .sheets
        .iter()
        .flat_map(|sheet| &sheet.cells)
        .any(|cell| cell.formula.is_some());
    let rich_coverage = super::strings::rich_coverage(&workbook, stream_name, budget)?;
    workbook.coverage.push(rich_coverage);
    let comments = workbook
        .sheets
        .iter()
        .map(|sheet| {
            sheet.unattached_comments.len()
                + sheet
                    .cells
                    .iter()
                    .map(|cell| cell.comments.len())
                    .sum::<usize>()
        })
        .sum::<usize>();
    let mut comment_coverage = FeatureCoverage::new(
        "comments",
        if comments == 0 {
            CoverageStatus::NotPresent
        } else {
            CoverageStatus::Extracted
        },
    );
    if comments != 0 {
        budget.text(stream_name)?;
        comment_coverage.parts.push(stream_name.into());
        let detail = format!(
            "Decoded {comments} BIFF2-5 byte-text NOTE annotations and adjacent NOTE continuations. Original payload bytes remain in source diagnostics; author and rich formatting are absent from this layout."
        );
        budget.text(&detail)?;
        comment_coverage.detail = Some(detail);
    }
    workbook.coverage.push(comment_coverage);
    for (feature, detail) in [
        (
            "cells",
            "Physical scalar and explicit blank records are decoded sparsely with original record offsets and bytes.",
        ),
        (
            "formula_cached_results",
            "Saved number, string, boolean, error and empty-string results are retained; freshness is unknown. Formulas are never evaluated.",
        ),
        (
            "styles",
            "Number formats and XF indexes are decoded using the original BIFF version.",
        ),
        (
            "row_column_metadata",
            "Stored row heights, column widths and hidden flags are decoded without creating cells.",
        ),
    ] {
        let mut coverage = FeatureCoverage::new(
            feature,
            if feature == "formula_cached_results" && !has_formulas {
                CoverageStatus::NotPresent
            } else if feature == "styles" || infos.iter().any(|info| info.kind == 0) {
                CoverageStatus::Extracted
            } else {
                CoverageStatus::NotPresent
            },
        );
        coverage.parts.push(stream_name.into());
        coverage.detail = Some(detail.into());
        workbook.coverage.push(coverage);
    }
    let expressions = workbook
        .sheets
        .iter()
        .flat_map(|sheet| &sheet.cells)
        .filter_map(|cell| cell.formula.as_ref())
        .filter(|formula| formula.derived_expression.is_some())
        .count();
    let formulas = workbook
        .sheets
        .iter()
        .flat_map(|sheet| &sheet.cells)
        .filter(|cell| cell.formula.is_some())
        .count();
    let mut coverage = FeatureCoverage::new(
        "formula_expressions",
        if formulas == 0 {
            CoverageStatus::NotPresent
        } else if expressions == formulas {
            CoverageStatus::Extracted
        } else {
            CoverageStatus::PresentButUnsupported
        },
    );
    coverage.detail = Some(format!(
        "{expressions} of {formulas} saved formula expressions reconstructed directly from original BIFF2/3/4/5/7 token layouts; shared/array/data-table groups and external-link identities are associated from physical records. Raw tokens and caches are preserved; reconstructed text is not authored spelling."
    ));
    workbook.coverage.push(coverage);
    for (feature, kind) in [
        ("shared_formulas", FormulaKind::Shared),
        ("array_formulas", FormulaKind::Array),
        ("what_if_data_tables", FormulaKind::DataTable),
    ] {
        let members = workbook
            .sheets
            .iter()
            .flat_map(|sheet| &sheet.cells)
            .filter_map(|cell| cell.formula.as_ref())
            .filter(|formula| formula.kind == kind)
            .count();
        let mut coverage = FeatureCoverage::new(
            feature,
            if members == 0 {
                CoverageStatus::NotPresent
            } else {
                CoverageStatus::Extracted
            },
        );
        coverage.detail = Some(format!(
            "{members} physical saved-result members linked to original version-specific group records. Ranges never create implicit cells; data tables are not evaluated."
        ));
        workbook.coverage.push(coverage);
    }
    let mut external_coverage = FeatureCoverage::new(
        "external_references",
        if workbook.external_references.is_empty() {
            CoverageStatus::Unverified
        } else {
            CoverageStatus::Extracted
        },
    );
    external_coverage.detail=Some("Original EXTERNSHEET/EXTERNNAME/XCT/CRN records and decoded targets/names are retained as metadata; referenced documents and add-ins are never opened, saved DDE service/topic/item identities are decoded without activation, and OLE payloads remain raw evidence.".into());
    workbook.coverage.push(external_coverage);
    if !workbook.defined_names.is_empty() {
        let expressions = workbook
            .defined_names
            .iter()
            .filter(|name| name.attributes.contains_key("derived_expression"))
            .count();
        let mut coverage = FeatureCoverage::new(
            "defined_names",
            if expressions != workbook.defined_names.len() {
                CoverageStatus::PresentButUnsupported
            } else {
                CoverageStatus::Extracted
            },
        );
        coverage.detail = Some(format!(
            "Names, scope, flags and original token bytes are retained; {expressions} origin-independent expressions reconstructed. Relative name origins and resolved ranges remain unsupported."
        ));
        workbook.coverage.push(coverage);
    }
    if infos.iter().any(|info| info.kind != 0) {
        workbook.coverage.push(FeatureCoverage::new(
            "nonworksheet_sheets",
            CoverageStatus::PresentButUnsupported,
        ));
    }
    if !unsupported_records.is_empty() {
        let detail = unsupported_records
            .iter()
            .map(|(id, count)| format!("0x{id:04x}: {count}"))
            .collect::<Vec<_>>()
            .join(", ");
        budget.text(&detail)?;
        let mut coverage = FeatureCoverage::new(
            "legacy_records_outside_scalar_scope",
            CoverageStatus::PresentButUnsupported,
        );
        coverage.detail = Some(detail);
        coverage.parts.push(stream_name.into());
        workbook.coverage.push(coverage);
    }
    budget.time()?;
    Ok(workbook)
}

fn parse_styles(
    records: &[Record<'_>],
    stream_name: &str,
    version: Version,
    codepage: CodePage,
    budget: &mut Budget<'_>,
) -> Result<Styles, PackageError> {
    let mut styles = Styles::default();
    for record in records {
        budget.time()?;
        let b = record.data;
        match record.id {
            0x001e | 0x041e => {
                budget.metadata_item()?;
                let id = if version.workbook() {
                    read_u16(b, 0)? as u32
                } else {
                    styles.number_formats.len() as u32
                };
                let at = if record.id == 0x001e { 0 } else { 2 };
                let (format_code, end) = codepage.counted(b, at, false, budget)?;
                exact(b, end, "FORMAT")?;
                budget.text(stream_name)?;
                styles.number_formats.push(NumberFormatDefinition {
                    id,
                    format_code,
                    decoded_code: None,
                    source_part: stream_name.into(),
                });
            }
            0x0043 | 0x0243 | 0x0443 | 0x00e0 => {
                budget.metadata_item()?;
                let (format, parent, flags) = match record.id {
                    0x0043 => {
                        exact(b, 4, "BIFF2 XF")?;
                        ((b[2] & 0x3f) as u32, None, None)
                    }
                    0x0243 => {
                        exact(b, 12, "BIFF3 XF")?;
                        (b[1] as u32, Some((read_u16(b, 4)? >> 4) as u32), Some(b[3]))
                    }
                    0x0443 => {
                        exact(b, 12, "BIFF4 XF")?;
                        (b[1] as u32, Some((read_u16(b, 2)? >> 4) as u32), Some(b[5]))
                    }
                    _ => {
                        exact(b, 16, "BIFF5 XF")?;
                        (
                            read_u16(b, 2)? as u32,
                            Some((read_u16(b, 4)? >> 4) as u32),
                            Some(b[7]),
                        )
                    }
                };
                let mut attributes = BTreeMap::new();
                attributes.insert("binary_record_offset".into(), record.offset.to_string());
                attributes.insert("binary_record_id".into(), format!("0x{:04x}", record.id));
                attributes.insert("binary_xf_hex".into(), budget.hex(b)?);
                styles.cell_formats.push(CellFormat {
                    index: styles.cell_formats.len() as u32,
                    number_format_id: Some(format),
                    apply_number_format: flags.map(|flags| flags & 4 != 0),
                    xf_id: parent,
                    attributes,
                });
            }
            _ => {}
        }
    }
    Ok(styles)
}

struct NameExpression<'a> {
    tokens: &'a [u8],
    extra: &'a [u8],
    ui_lengths: &'a [u8],
}

fn parse_name<'a>(
    record: Record<'a>,
    version: Version,
    codepage: CodePage,
    sheet_names: &[String],
    links: &links::Links,
    budget: &mut Budget<'_>,
) -> Result<(DefinedName, NameExpression<'a>), PackageError> {
    let b = record.data;
    let flags = if version == Version::Two {
        *b.first().ok_or_else(|| malformed("short defined name"))? as u16
    } else {
        read_u16(b, 0)?
    };
    let length = *b.get(3).ok_or_else(|| malformed("short defined name"))? as usize;
    let token_length = if version == Version::Two {
        *b.get(4).ok_or_else(|| malformed("short defined name"))? as usize
    } else {
        read_u16(b, 4)? as usize
    };
    let at = if version == Version::Two {
        5
    } else if version.workbook() {
        14
    } else {
        6
    };
    let name_bytes = b
        .get(at..at + length)
        .ok_or_else(|| malformed("truncated defined name"))?;
    let name = if flags & 0x20 != 0 && name_bytes.len() == 1 {
        format!(
            "_xlnm.{}",
            match name_bytes[0] {
                6 => "Print_Area".into(),
                7 => "Print_Titles".into(),
                13 => "_FilterDatabase".into(),
                id => format!("Builtin_{id}"),
            }
        )
    } else {
        codepage.decode(name_bytes, budget)?
    };
    let end = at + length + token_length;
    let tokens = b
        .get(at + length..end)
        .ok_or_else(|| malformed("truncated defined-name tokens"))?;
    let mut attributes = BTreeMap::new();
    attributes.insert("binary_tokens_hex".into(), budget.hex(tokens)?);
    attributes.insert("binary_record_offset".into(), record.offset.to_string());
    attributes.insert("binary_flags".into(), flags.to_string());
    attributes.insert("binary_name_record_hex".into(), budget.hex(b)?);
    let raw_extra = &b[end..];
    let extra = if version == Version::Two {
        let (&duplicate, extra) = raw_extra
            .split_first()
            .ok_or_else(|| malformed("missing BIFF2 NAME duplicate formula size"))?;
        if usize::from(duplicate) != token_length {
            return Err(malformed("BIFF2 NAME duplicate formula size mismatch"));
        }
        attributes.insert(
            "binary_name_duplicate_formula_size".into(),
            duplicate.to_string(),
        );
        extra
    } else {
        raw_extra
    };
    if !raw_extra.is_empty() {
        attributes.insert("binary_extra_hex".into(), budget.hex(raw_extra)?);
    }
    let scope = if version.workbook() {
        let external_index = usize::from(read_u16(b, 6)?);
        attributes.insert(
            "binary_name_externsheet_index".into(),
            external_index.to_string(),
        );
        attributes.insert(
            "binary_name_stored_sheet_index".into(),
            read_u16(b, 8)?.to_string(),
        );
        if external_index == 0 {
            NameScope::Workbook
        } else if let Some(index) = links
            .local_sheets
            .get(external_index - 1)
            .and_then(|index| *index)
            .filter(|index| *index < sheet_names.len())
        {
            NameScope::Sheet {
                sheet_id: format!("sheet{}", index + 1),
            }
        } else {
            NameScope::Unresolved {
                local_sheet_id: format!("externsheet:{external_index}"),
            }
        }
    } else {
        NameScope::Workbook
    };
    Ok((
        DefinedName {
            name,
            definition: String::new(),
            scope,
            hidden: flags & 1 != 0,
            attributes,
            resolved_ranges: Vec::new(),
        },
        NameExpression {
            tokens,
            extra,
            ui_lengths: if version.workbook() { &b[10..14] } else { &[] },
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: u16, data: &[u8]) -> Vec<u8> {
        let mut bytes = id.to_le_bytes().to_vec();
        bytes.extend_from_slice(&(data.len() as u16).to_le_bytes());
        bytes.extend_from_slice(data);
        bytes
    }

    fn source() -> SourceFile {
        SourceFile {
            sha256: FileHash::parse(&"00".repeat(32)).unwrap(),
            size_bytes: 0,
            file_name: None,
        }
    }

    fn parse(bytes: &[u8], limits: &Limits) -> Result<Workbook, PackageError> {
        parse_stream(bytes, "raw-biff", source(), limits, Instant::now())
    }

    fn raw(id: u16, body: Vec<u8>) -> Vec<u8> {
        [rec(id, &[0, 0, 0x10, 0]), body, rec(0x000a, &[])].concat()
    }

    #[test]
    fn biff3_and_4_keep_sparse_cells_original_offsets_and_version_specific_caches() {
        for (bof, formula_id) in [(0x0209, 0x0206), (0x0409, 0x0406)] {
            // Actual BIFF3/4 FORMULA layout has its token count at offset 16;
            // this is deliberately different from BIFF5/8 offset 20.
            let mut formula = vec![1, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0];
            formula.extend_from_slice(&[3, 0, 0x1e, 5, 0]);
            let bytes = raw(
                bof,
                [
                    rec(0x0042, &932u16.to_le_bytes()),
                    // A 65535-by-256 declared area creates no implicit cells.
                    rec(0x0200, &[0, 0, 0xff, 0xff, 0, 0, 0, 1, 0, 0]),
                    rec(formula_id, &formula),
                    // Shift-JIS for Japanese U+65E5 U+672C.
                    rec(0x0207, &[4, 0, 0x93, 0xfa, 0x96, 0x7b]),
                    rec(0x0201, &[8, 0, 7, 0, 0, 0]),
                ]
                .concat(),
            );
            let workbook = parse(&bytes, &Limits::default()).unwrap();
            let sheet = &workbook.sheets[0];
            assert_eq!(sheet.cells.len(), 2);
            assert_eq!(sheet.observed_bounds.unwrap().to_string(), "C2:H9");
            let cell = &sheet.cells[0];
            let formula = cell.formula.as_ref().unwrap();
            assert_eq!(formula.cache.value, Some(CellValue::String("日本".into())));
            assert_eq!(formula.cache.freshness, CacheFreshness::Unknown);
            assert_eq!(formula.attributes["binary_tokens_hex"], "1e0500");
            assert!(formula.text.is_empty());
            let evidence = cell.binary_source.as_ref().unwrap();
            assert_eq!(evidence.record_id, formula_id);
            let at = evidence.offset as usize;
            assert_eq!(hex::decode(&evidence.raw_hex).unwrap(), bytes[at..at + 25]);
            assert!(matches!(
                sheet.cells[1].stored.value,
                Some(CellValue::Blank)
            ));
            assert_eq!(workbook.extraction_status, ExtractionStatus::Partial);
        }
    }

    #[test]
    fn biff2_attributes_integer_label_and_extended_xf_are_preserved() {
        let bytes = raw(
            0x0009,
            [
                rec(0x0042, &1252u16.to_le_bytes()),
                rec(0x0044, &72u16.to_le_bytes()),
                rec(0x0002, &[5, 0, 3, 0, 63, 4, 0, 0xff, 0xff]),
                rec(0x0004, &[0, 0, 0, 0, 0, 0, 0, 2, b'A', 0x80]),
            ]
            .concat(),
        );
        let workbook = parse(&bytes, &Limits::default()).unwrap();
        let sheet = &workbook.sheets[0];
        assert_eq!(
            sheet.cells[0].stored.value,
            Some(CellValue::String("A€".into()))
        );
        assert_eq!(
            sheet.cells[1].stored.value,
            Some(CellValue::Number(65535.0))
        );
        assert_eq!(
            sheet.cells[1].style.as_ref().unwrap().number_format_id,
            Some(4)
        );
        assert_eq!(
            sheet.cells[1].binary_source.as_ref().unwrap().raw_hex,
            "02000900050003003f0400ffff"
        );
    }

    #[test]
    fn biff5_original_sheet_names_visibility_formats_and_newer_sheet_bofs() {
        let mut globals = [
            rec(0x0809, &[0, 5, 5, 0, 1, 0, 0xcc, 7]),
            rec(0x0042, &1252u16.to_le_bytes()),
            rec(0x0022, &[1, 0]),
            rec(0x041e, &[0xa4, 0, 4, b'0', b'.', b'0', b'0']),
            rec(0x00e0, &[0, 0, 0xa4, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0]),
        ]
        .concat();
        let mut boundsheet = vec![0, 0, 0, 0, 2, 0, 4, b'C', b'a', b'f', 0xe9];
        let offset = globals.len() + 4 + boundsheet.len() + 4;
        boundsheet[..4].copy_from_slice(&(offset as u32).to_le_bytes());
        globals.extend(rec(0x0085, &boundsheet));
        globals.extend(rec(0x000a, &[]));
        let mut number = vec![2, 0, 1, 0, 0, 0];
        number.extend_from_slice(&12.5f64.to_le_bytes());
        globals.extend(
            [
                // Excel 97 writes BIFF8 BOF version on BIFF5 sheets. The global
                // version remains authoritative for cell layouts and encodings.
                rec(0x0809, &[0, 6, 0x10, 0, 1, 0, 0xcc, 7]),
                rec(0x0203, &number),
                rec(0x000a, &[]),
            ]
            .concat(),
        );
        let workbook = parse(&globals, &Limits::default()).unwrap();
        assert_eq!(workbook.date_system, DateSystem::Excel1904);
        let sheet = &workbook.sheets[0];
        assert_eq!(sheet.name, "Café");
        assert_eq!(sheet.visibility, SheetVisibility::VeryHidden);
        assert_eq!(sheet.cells[0].stored.value, Some(CellValue::Number(12.5)));
        assert_eq!(
            sheet.cells[0]
                .style
                .as_ref()
                .unwrap()
                .number_format_code
                .as_deref(),
            Some("0.00")
        );
    }

    #[test]
    fn macintosh_chart_cache_positions_do_not_become_worksheet_cells() {
        let mut sheet_info = vec![0, 0, 0, 0, 0, 2, 0];
        // BOF(12), CODEPAGE(6), BOUNDSHEET(11), EOF(4).
        sheet_info[..4].copy_from_slice(&33u32.to_le_bytes());
        let mut number = vec![1, 0, 1, 0, 0, 0, 0];
        number.extend_from_slice(&0.5f64.to_le_bytes());
        let bytes = [
            rec(0x0809, &[0x80, 5, 5, 0, 0x8c, 0x0c, 0xca, 7]),
            rec(0x0042, &10000u16.to_le_bytes()),
            rec(0x0085, &sheet_info),
            rec(0x000a, &[]),
            rec(0x0809, &[0x80, 5, 0, 0x80, 0x8c, 0x0c, 0xca, 7]),
            rec(0x0004, &[0, 0, 1, 0, 0, 0, 0, 4, b'D', b'a', b'w', b'n']),
            rec(0x0003, &number),
            rec(0x000a, &[]),
        ]
        .concat();
        let workbook = parse(&bytes, &Limits::default()).unwrap();
        assert_eq!(workbook.sheets[0].name, "");
        assert!(workbook.sheets[0].cells.is_empty());
        assert!(workbook.sheets[0].diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "legacy_chart_substream_source"
                && diagnostic.message.contains("outside extraction scope")
        }));
        assert!(
            workbook
                .coverage
                .iter()
                .any(|coverage| coverage.feature == "nonworksheet_sheets"
                    && coverage.status == CoverageStatus::PresentButUnsupported)
        );
    }

    #[test]
    fn malformed_encrypted_and_budget_limited_inputs_fail_before_fabricating_values() {
        let bytes = raw(0x0209, rec(0x0201, &[0, 0, 0, 0, 0, 0]));
        for limits in [
            Limits {
                max_cells: 0,
                ..Limits::default()
            },
            Limits {
                max_binary_records: 1,
                ..Limits::default()
            },
            Limits {
                max_sheets: 0,
                ..Limits::default()
            },
            Limits {
                max_decoded_text_bytes: 1,
                ..Limits::default()
            },
            Limits {
                max_processing_millis: 0,
                ..Limits::default()
            },
        ] {
            assert!(matches!(
                parse(&bytes, &limits),
                Err(PackageError::Limit(_))
            ));
        }
        let encrypted = raw(
            0x0209,
            [rec(0x002f, &[1, 2, 3, 4]), rec(0x0204, &[0xff])].concat(),
        );
        assert!(matches!(
            parse(&encrypted, &Limits::default()),
            Err(PackageError::UnsupportedFormat {
                format: PackageFormat::Encrypted,
                ..
            })
        ));
        let duplicate = raw(
            0x0209,
            [
                rec(0x0201, &[0, 0, 0, 0, 0, 0]),
                rec(0x0201, &[0, 0, 0, 0, 0, 0]),
            ]
            .concat(),
        );
        assert!(parse(&duplicate, &Limits::default()).is_err());
        assert!(parse(&bytes[..bytes.len() - 4], &Limits::default()).is_err());
    }

    fn formula_record(
        version: u8,
        row: u16,
        column: u16,
        tokens: &[u8],
        cache: f64,
        shared: bool,
    ) -> Vec<u8> {
        let mut b = row.to_le_bytes().to_vec();
        b.extend(column.to_le_bytes());
        b.extend(vec![0; if version == 2 { 3 } else { 2 }]);
        b.extend(cache.to_le_bytes());
        if version == 2 {
            b.push(0);
            b.push(tokens.len() as u8);
        } else {
            b.extend(if shared { 8u16 } else { 0u16 }.to_le_bytes());
            if version == 5 {
                b.extend([0; 4]);
            }
            b.extend((tokens.len() as u16).to_le_bytes());
        }
        b.extend(tokens);
        rec(
            if version == 3 {
                0x206
            } else if version == 4 {
                0x406
            } else {
                6
            },
            &b,
        )
    }

    fn workbook5(global: Vec<Vec<u8>>, sheets: Vec<(&str, Vec<u8>)>) -> Vec<u8> {
        let bof = rec(0x809, &[0, 5, 5, 0, 0, 0, 0, 0]);
        let globals = global.concat();
        let mut offset = bof.len()
            + globals.len()
            + sheets
                .iter()
                .map(|(name, _)| 11 + name.len())
                .sum::<usize>()
            + 4;
        let mut bounds = Vec::new();
        let mut bodies = Vec::new();
        for (name, records) in sheets {
            let mut b = (offset as u32).to_le_bytes().to_vec();
            b.extend([0, 0, name.len() as u8]);
            b.extend(name.as_bytes());
            bounds.extend(rec(0x85, &b));
            let sheet = [
                rec(0x809, &[0, 5, 0x10, 0, 0, 0, 0, 0]),
                records,
                rec(10, &[]),
            ]
            .concat();
            offset += sheet.len();
            bodies.extend(sheet);
        }
        [bof, globals, bounds, rec(10, &[]), bodies].concat()
    }

    #[test]
    fn all_older_array_header_widths_bind_physical_results_and_keep_caches() {
        for version in 2..=5 {
            let pointer = if version == 2 {
                vec![1, 0, 0, 0]
            } else {
                vec![1, 0, 0, 0, 0]
            };
            let expression = [0x1e, 2, 0];
            let mut group = vec![0, 0, 0, 0, 0, 1];
            group.extend(vec![0; if version == 2 { 1 } else { 2 }]);
            if version == 5 {
                group.extend([0; 4]);
            }
            if version == 2 {
                group.push(3);
            } else {
                group.extend(3u16.to_le_bytes());
            }
            group.extend(expression);
            let body = [
                formula_record(version, 0, 0, &pointer, 2., false),
                rec(if version == 2 { 0x21 } else { 0x221 }, &group),
                formula_record(version, 0, 1, &pointer, 9., false),
            ]
            .concat();
            let bytes = if version == 5 {
                workbook5(vec![], vec![("Sheet", body)])
            } else {
                raw(
                    if version == 2 {
                        9
                    } else if version == 3 {
                        0x209
                    } else {
                        0x409
                    },
                    body,
                )
            };
            let workbook = parse(&bytes, &Limits::default()).unwrap();
            let cells = &workbook.sheets[0].cells;
            assert_eq!(cells.len(), 2);
            for cell in cells {
                let f = cell.formula.as_ref().unwrap();
                assert_eq!(f.kind, FormulaKind::Array);
                assert_eq!(f.derived_expression_text(), Some("2"));
                assert_eq!(f.range.unwrap().to_string(), "A1:B1");
                assert_eq!(f.attributes["binary_tokens_hex"], hex::encode(&pointer));
                assert!(f.text.is_empty());
            }
            assert_eq!(
                cells[1].formula.as_ref().unwrap().cache.value,
                Some(CellValue::Number(9.))
            );
            assert_eq!(
                cells[0].formula.as_ref().unwrap().attributes["binary_group_metadata_hex"],
                hex::encode(group)
            );
            assert_eq!(
                cells[1]
                    .formula
                    .as_ref()
                    .unwrap()
                    .derived_expression
                    .as_ref()
                    .unwrap()
                    .provenance
                    .sources
                    .len(),
                2
            );
        }
    }

    #[test]
    fn biff5_shared_groups_and_external_name_scope_use_local_link_tables() {
        let pointer = [1, 1, 0, 1, 0];
        let mut group = vec![1, 0, 2, 0, 1, 1, 0, 2, 4, 0];
        group.extend([0x4c, 0xff, 0xff, 0xff]);
        let body = [
            formula_record(5, 1, 1, &pointer, 11., true),
            rec(0x4bc, &group),
            formula_record(5, 2, 1, &pointer, 12., true),
        ]
        .concat();
        let workbook = parse(
            &workbook5(vec![], vec![("Sheet", body)]),
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(
            workbook.sheets[0].cells[0]
                .formula
                .as_ref()
                .unwrap()
                .derived_expression_text(),
            Some("A1")
        );
        assert_eq!(
            workbook.sheets[0].cells[1]
                .formula
                .as_ref()
                .unwrap()
                .derived_expression_text(),
            Some("A2")
        );
        let mut name = vec![0u8; 14];
        name[3] = 4;
        name[4] = 3;
        name[6] = 1;
        name[8] = 2;
        name[10..14].copy_from_slice(&[4, 0, 4, 2]);
        name.extend(b"Rate");
        name.extend([0x1e, 7, 0]);
        name.extend(b"MenuHelpOK");
        let globals = vec![
            rec(0x17, &[5, 3, b'F', b'i', b'r', b's', b't']),
            rec(0x18, &name),
        ];
        let workbook = parse(
            &workbook5(globals, vec![("First", vec![]), ("Second", vec![])]),
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(
            workbook.defined_names[0].scope,
            NameScope::Sheet {
                sheet_id: "sheet1".into()
            }
        );
        let attributes = &workbook.defined_names[0].attributes;
        assert_eq!(attributes["binary_name_stored_sheet_index"], "2");
        assert_eq!(attributes["derived_expression"], "7");
        assert_eq!(attributes["binary_name_menu_text"], "Menu");
        assert!(!attributes.contains_key("binary_name_description_text"));
        assert_eq!(attributes["binary_name_help_topic_text"], "Help");
        assert_eq!(attributes["binary_name_status_bar_text"], "OK");
    }

    #[test]
    fn older_data_tables_are_structural_and_do_not_replace_saved_results() {
        for version in 2..=5 {
            let pointer = if version == 2 {
                vec![2, 1, 0, 1]
            } else {
                vec![2, 1, 0, 1, 0]
            };
            let mut table = vec![1, 0, 1, 0, 1, 1, 0, 0, 0, 0, 0, 0];
            if version > 2 {
                table.extend([0; 4]);
            }
            let body = [
                formula_record(version, 1, 1, &pointer, 77., false),
                rec(if version == 2 { 0x36 } else { 0x236 }, &table),
            ]
            .concat();
            let bytes = if version == 5 {
                workbook5(vec![], vec![("Sheet", body)])
            } else {
                raw(
                    if version == 2 {
                        9
                    } else if version == 3 {
                        0x209
                    } else {
                        0x409
                    },
                    body,
                )
            };
            let workbook = parse(&bytes, &Limits::default()).unwrap();
            let f = workbook.sheets[0].cells[0].formula.as_ref().unwrap();
            assert_eq!(f.kind, FormulaKind::DataTable);
            assert_eq!(f.cache.value, Some(CellValue::Number(77.)));
            assert!(f.derived_expression.is_none());
            assert_eq!(
                f.attributes["binary_table_metadata_hex"],
                hex::encode(table)
            );
        }
    }
}
