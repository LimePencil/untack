//! Explicit UTF-8 CSV and TSV. Text has no reliable workbook signature.
use super::*;
use sha2::{Digest, Sha256};

/// Delimited inputs are always selected by the caller, even for a path with a known suffix.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DelimitedFormat {
    Csv,
    Tsv,
}

impl std::str::FromStr for DelimitedFormat {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "csv" => Ok(Self::Csv),
            "tsv" => Ok(Self::Tsv),
            _ => Err("expected csv or tsv"),
        }
    }
}

// Identical bytes can yield different cells, even with an unfiltered selection.
pub(crate) fn delimited_cursor_revision(format: DetectedFormat) -> Option<&'static [u8]> {
    match format {
        DetectedFormat::Csv => Some(b"csv_v1\0"),
        DetectedFormat::Tsv => Some(b"tsv_v1\0"),
        _ => None,
    }
}

/// Open a delimited text file as a single visible sheet of literal string cells.
pub fn extract_delimited_path(
    path: impl AsRef<Path>,
    limits: &Limits,
    format: DelimitedFormat,
) -> Result<Workbook, PackageError> {
    let mut budget = content_budget(limits, false, OpenOptions::default())?;
    extract_path_with_format(path.as_ref(), &mut budget, Some(format))
}

/// Hash the original bytes, including a leading UTF-8 BOM, and decode logical records.
pub fn extract_delimited_bytes(
    bytes: Vec<u8>,
    limits: &Limits,
    format: DelimitedFormat,
) -> Result<Workbook, PackageError> {
    extract_delimited_bytes_with_options(bytes, limits, format, OpenOptions::default())
}

pub(crate) fn extract_delimited_bytes_with_options(
    bytes: Vec<u8>,
    limits: &Limits,
    format: DelimitedFormat,
    options: OpenOptions,
) -> Result<Workbook, PackageError> {
    let mut budget = content_budget(limits, false, options)?;
    extract(&bytes, None, format, &mut budget)
}

pub(super) fn extract(
    bytes: &[u8],
    file_name: Option<String>,
    format: DelimitedFormat,
    budget: &mut Budget<'_>,
) -> Result<Workbook, PackageError> {
    let size_bytes = bytes.len() as u64;
    Limits::check("input bytes", size_bytes, budget.limits.max_input_bytes)?;
    Limits::check("part bytes", size_bytes, budget.limits.max_part_bytes)?;
    Limits::check("sheets", 1, budget.limits.max_sheets)?;
    budget.check_time()?;
    let sha256 = FileHash::parse(&hex::encode(Sha256::digest(bytes)))
        .map_err(|_| malformed("invalid internal SHA-256"))?;
    budget.check_time()?;
    let text =
        std::str::from_utf8(bytes).map_err(|_| malformed("expected UTF-8 delimited text"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let (format, delimiter, id, name, part) = match format {
        DelimitedFormat::Csv => (DetectedFormat::Csv, b',', "csv:1", "CSV", "data.csv"),
        DelimitedFormat::Tsv => (DetectedFormat::Tsv, b'\t', "tsv:1", "TSV", "data.tsv"),
    };
    let mut workbook = Workbook::new(
        SourceFile {
            sha256,
            size_bytes,
            file_name,
        },
        format,
        ExtractorInfo {
            name: env!("CARGO_PKG_NAME").into(),
            version: crate::EXTRACTOR_VERSION.into(),
            backend: "delimited-utf8".into(),
            backend_version: crate::EXTRACTOR_VERSION.into(),
        },
    );
    let mut sheet = Sheet::new(
        copied(id, budget)?,
        copied(name, budget)?,
        0,
        copied(part, budget)?,
    );
    let selected = budget.includes_sheet(0);
    read_records(text, delimiter, selected.then_some(&mut sheet), budget)?;
    if selected {
        if let StyledBlankRetention::Inventory(omitted)
        | StyledBlankRetention::RangeWithCounts { omitted, .. } = &mut budget.styled_blanks
        {
            omitted.insert(sheet.order, budget.cells - sheet.cells.len() as u64);
        }
        budget.metadata_item()?;
        let status = if sheet.observed_bounds.is_none() {
            CoverageStatus::NotPresent
        } else {
            CoverageStatus::Extracted
        };
        let mut coverage = FeatureCoverage::new(copied("cells", budget)?, status);
        coverage.sheet_ids.push(copied(id, budget)?);
        workbook.coverage.push(coverage);
    }
    workbook.sheets.push(sheet);
    budget.check_time()?;
    Ok(workbook)
}

fn read_records(
    mut text: &str,
    delimiter: u8,
    mut sheet: Option<&mut Sheet>,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    let mut row = 1;
    while !text.is_empty() {
        budget.check_time()?;
        let mut column = 1;
        loop {
            let address = CellAddress::new(row, column)
                .map_err(|_| malformed("delimited input exceeds the worksheet grid"))?;
            let field = split_field(text, delimiter, address, budget)?;
            if let Some(sheet) = &mut sheet {
                budget.cell()?;
                field.charge_raw_and_string_bytes(budget)?;
                sheet.observed_bounds = Some(match sheet.observed_bounds {
                    None => CellRange::single(address),
                    Some(bounds) => bounds.include(address),
                });
                let retain = match &budget.styled_blanks {
                    StyledBlankRetention::Inventory(_) => false,
                    StyledBlankRetention::Range(range)
                    | StyledBlankRetention::RangeWithCounts { range, .. } => {
                        range.contains(address)
                    }
                    _ => true,
                };
                if retain {
                    sheet.cells.push(field.cell(address));
                }
            }
            text = field.rest;
            if let Some(rest) = text.strip_prefix(char::from(delimiter)) {
                text = rest;
                column += 1;
                continue;
            }
            text = text
                .strip_prefix("\r\n")
                .or_else(|| text.strip_prefix(['\r', '\n']))
                .unwrap_or(text);
            break;
        }
        row += 1;
    }
    Ok(())
}

struct Field<'a> {
    text: &'a str,
    escaped_quotes: usize,
    rest: &'a str,
}

impl Field<'_> {
    fn charge_raw_and_string_bytes(&self, budget: &mut Budget<'_>) -> Result<(), PackageError> {
        let length = self.text.len() - self.escaped_quotes;
        budget.text_bytes(length)?;
        budget.text_bytes(length)
    }

    fn cell(&self, address: CellAddress) -> Cell {
        let value = if self.escaped_quotes == 0 {
            self.text.to_owned()
        } else {
            self.text.replace("\"\"", "\"")
        };
        let stored = StoredCell {
            storage_type: CellStorageType::String,
            raw_value: RawValue::from_present_text(value.clone()),
            value: Some(CellValue::String(value)),
            ..Default::default()
        };
        Cell::new(address, stored)
    }
}

// Keep separators and line endings inside quotes.
fn split_field<'a>(
    input: &'a str,
    delimiter: u8,
    address: CellAddress,
    budget: &Budget<'_>,
) -> Result<Field<'a>, PackageError> {
    let bytes = input.as_bytes();
    let quoted = bytes.first() == Some(&b'"');
    let start = usize::from(quoted);
    let mut pos = start;
    let mut escaped_quotes = 0;
    let mut check_at = 65536;
    let boundary = |byte| byte == delimiter || matches!(byte, b'\r' | b'\n');
    let (end, next) = loop {
        if pos >= check_at {
            budget.check_time()?;
            check_at = pos.saturating_add(65536);
        }
        match bytes.get(pos).copied() {
            None if quoted => return Err(malformed(format!("unclosed quote at {address}"))),
            None => break (pos, pos),
            Some(0) => return Err(malformed(format!("NUL in delimited text at {address}"))),
            Some(b'"') if !quoted => {
                return Err(malformed(format!("unexpected quote at {address}")));
            }
            Some(b'"') if bytes.get(pos + 1) == Some(&b'"') => {
                escaped_quotes += 1;
                pos += 2;
            }
            Some(b'"') => {
                if bytes.get(pos + 1).is_some_and(|byte| !boundary(*byte)) {
                    return Err(malformed(format!("text after closing quote at {address}")));
                }
                break (pos, pos + 1);
            }
            Some(byte) if !quoted && boundary(byte) => break (pos, pos),
            Some(_) => pos += 1,
        }
    };
    Ok(Field {
        text: &input[start..end],
        escaped_quotes,
        rest: &input[next..],
    })
}
