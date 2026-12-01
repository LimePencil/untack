use super::{Budget, ExtractOptions, StyledBlankRetention, extract_path_with_budget};
use crate::{
    address::CellAddress,
    limits::Limits,
    model::{Cell, ExtractionStatus, Workbook},
    package::PackageError,
    query::{QueryError, bounded_json},
};
use serde::de::IgnoredAny;
use std::{
    collections::BTreeMap,
    io::{self, Write},
    ops::Range,
    path::Path,
    time::Instant,
};

#[derive(Default)]
pub(super) struct SheetBlanks {
    pub(super) prototypes: BTreeMap<u32, Cell>,
    pub(super) runs: Vec<BlankRun>,
}

pub(super) struct BlankRun {
    pub(super) first: CellAddress,
    last_column: u32,
    style: u32,
}

impl SheetBlanks {
    pub(super) fn push(&mut self, address: CellAddress, style: u32) {
        self.push_range(address, address.column(), style);
    }

    pub(super) fn push_range(&mut self, first: CellAddress, last_column: u32, style: u32) {
        if let Some(run) = self.runs.last_mut()
            && run.style == style
            && run.first.row() == first.row()
            && run.last_column + 1 == first.column()
        {
            run.last_column = last_column;
        } else {
            self.runs.push(BlankRun {
                first,
                last_column,
                style,
            });
        }
    }
}

/// Parsed state for the CLI's canonical JSON output.
pub struct CanonicalSnapshot {
    workbook: Workbook,
    blanks: BTreeMap<u32, SheetBlanks>,
}

pub fn extract_canonical_path(
    path: &Path,
    limits: &Limits,
    options: ExtractOptions,
) -> Result<CanonicalSnapshot, PackageError> {
    extract_snapshot(path, limits, options, None).map(|(snapshot, _)| snapshot)
}

/// Return no snapshot when the validated canonical output certainly exceeds the byte budget.
/// A returned snapshot still requires exact output admission.
pub fn extract_canonical_with_output_limit(
    path: &Path,
    limits: &Limits,
    options: ExtractOptions,
    max_bytes: u64,
) -> Result<Option<CanonicalSnapshot>, PackageError> {
    extract_snapshot(path, limits, options, Some(max_bytes))
        .map(|(snapshot, over_limit)| (!over_limit).then_some(snapshot))
}

// Even a bare JSON cell includes the fixed fields of both Cell and StoredCell,
// their delimiters, and values. Styles and lexical values only increase its size.
const MIN_CELL_JSON_BYTES: u64 = 128;

fn extract_snapshot(
    path: &Path,
    limits: &Limits,
    options: ExtractOptions,
    max_bytes: Option<u64>,
) -> Result<(CanonicalSnapshot, bool), PackageError> {
    let started = Instant::now();
    limits.validate()?;
    let mut budget = Budget::new(limits, started);
    budget.include_charts = options.include_charts;
    budget.styled_blanks = StyledBlankRetention::Canonical(BTreeMap::new());
    budget.canonical_numbers_remaining = max_bytes.map(|max| max / MIN_CELL_JSON_BYTES + 1);
    let workbook = extract_path_with_budget(path, &mut budget)?;
    let over_limit = budget.canonical_numbers_remaining == Some(0);
    let StyledBlankRetention::Canonical(blanks) = budget.styled_blanks else {
        unreachable!("canonical extraction retains blank runs")
    };
    Ok((CanonicalSnapshot { workbook, blanks }, over_limit))
}

impl CanonicalSnapshot {
    pub fn status(&self) -> ExtractionStatus {
        self.workbook.extraction_status
    }

    /// Return the ordinary workbook when extraction retained every stored cell.
    pub fn workbook(&self) -> Option<&Workbook> {
        self.blanks.is_empty().then_some(&self.workbook)
    }

    pub fn prepare(&mut self, max_bytes: u64) -> Result<CanonicalOutput<'_>, QueryError> {
        if self.blanks.is_empty() {
            return Ok(CanonicalOutput {
                workbook: &self.workbook,
                plan: OutputPlan {
                    metadata: bounded_json(&self.workbook, max_bytes)?,
                    sheets: Vec::new(),
                    columns: Vec::new(),
                },
            });
        }

        // Keep every cell array out of the metadata buffer, including dense
        // sheets that happened to contain no eligible blanks.
        let removed: Vec<_> = self
            .workbook
            .sheets
            .iter_mut()
            .map(|sheet| std::mem::take(&mut sheet.cells))
            .collect();
        let plan = self.prepare_with_slots(&removed, max_bytes);
        for (sheet, cells) in self.workbook.sheets.iter_mut().zip(removed) {
            sheet.cells = cells;
        }
        Ok(CanonicalOutput {
            workbook: &self.workbook,
            plan: plan?,
        })
    }

    fn prepare_with_slots(
        &self,
        removed: &[Vec<Cell>],
        max_bytes: u64,
    ) -> Result<OutputPlan, QueryError> {
        let metadata = bounded_json(&self.workbook, max_bytes)?;
        let mut output = OutputPlan {
            metadata,
            sheets: Vec::new(),
            columns: Vec::new(),
        };
        let mut bytes_left = max_bytes - output.metadata.len() as u64;
        // Inspect only the typed field path. The real Serde implementation
        // determines field ordering, escaping, and the rest of the schema.
        let sheets_range = object_field(&output.metadata, br#""sheets""#)?;
        let mut slots = JsonCursor::new(&output.metadata[sheets_range.clone()]);
        slots.expect(b'[')?;
        let last_column = self
            .blanks
            .values()
            .flat_map(|sheet| &sheet.runs)
            .map(|run| run.last_column)
            .max()
            .unwrap();
        let mut column_widths = vec![0u32];
        for column in 1..=last_column {
            let mut letters = CellAddress::new(1, column).unwrap().to_string();
            assert_eq!(letters.pop(), Some('1'));
            column_widths.push(column_widths.last().unwrap() + letters.len() as u32);
            output.columns.push(letters);
        }
        let no_blanks = SheetBlanks::default();
        for (index, cells) in removed.iter().enumerate() {
            if index != 0 {
                slots.expect(b',')?;
            }
            let sheet_range = slots.value()?;
            let sheet = &slots.json[sheet_range.clone()];
            let cells_range = object_field(sheet, br#""cells""#)?;
            if &sheet[cells_range.clone()] != b"[]" {
                return Err(layout_error("canonical sheet cells slot is not empty"));
            }
            let offset = sheets_range.start + sheet_range.start + cells_range.start + 1;
            let blanks = self
                .blanks
                .get(&self.workbook.sheets[index].order)
                .unwrap_or(&no_blanks);
            let planned = SheetOutput::plan(cells, blanks, &column_widths, &mut bytes_left)?;
            output.sheets.push((offset, planned));
        }
        slots.expect(b']')?;
        Ok(output)
    }
}

struct JsonCursor<'a> {
    json: &'a [u8],
    offset: usize,
}

impl<'a> JsonCursor<'a> {
    fn new(json: &'a [u8]) -> Self {
        Self { json, offset: 0 }
    }

    fn expect(&mut self, byte: u8) -> Result<(), QueryError> {
        if self.json.get(self.offset) != Some(&byte) {
            return Err(layout_error("unexpected canonical JSON layout"));
        }
        self.offset += 1;
        Ok(())
    }

    fn value(&mut self) -> Result<Range<usize>, QueryError> {
        let start = self.offset;
        let mut values =
            serde_json::Deserializer::from_slice(&self.json[start..]).into_iter::<IgnoredAny>();
        values
            .next()
            .transpose()
            .map_err(serialization_error)?
            .ok_or_else(|| layout_error("missing value in canonical JSON"))?;
        self.offset += values.byte_offset();
        Ok(start..self.offset)
    }
}

fn object_field(json: &[u8], name: &[u8]) -> Result<Range<usize>, QueryError> {
    let mut cursor = JsonCursor::new(json);
    cursor.expect(b'{')?;
    while cursor.json.get(cursor.offset) == Some(&b'"') {
        let key = cursor.value()?;
        cursor.expect(b':')?;
        let value = cursor.value()?;
        if &json[key] == name {
            return Ok(value);
        }
        if cursor.json.get(cursor.offset) == Some(&b'}') {
            break;
        }
        cursor.expect(b',')?;
    }
    Err(layout_error("missing field in canonical JSON"))
}

struct Template {
    json: Vec<u8>,
    address: Range<usize>,
}

impl Template {
    fn new(cell: &Cell) -> Result<Self, QueryError> {
        let json = serde_json::to_vec(cell).map_err(serialization_error)?;
        let slot = object_field(&json, br#""address""#)?;
        let raw = &json[slot.clone()];
        if raw
            .strip_prefix(b"\"")
            .and_then(|value| value.strip_suffix(b"\""))
            != Some(cell.address.to_string().as_bytes())
        {
            return Err(layout_error(
                "canonical cell address is not a plain A1 string",
            ));
        }
        Ok(Self {
            json,
            address: slot.start + 1..slot.end - 1,
        })
    }
}

/// An exact byte-admitted canonical response. The sparse numeric blank spans
/// are expanded only while writing.
pub struct CanonicalOutput<'a> {
    workbook: &'a Workbook,
    plan: OutputPlan,
}

struct OutputPlan {
    metadata: Vec<u8>,
    sheets: Vec<(usize, SheetOutput)>,
    columns: Vec<String>,
}

impl CanonicalOutput<'_> {
    pub fn write(&self, writer: &mut impl Write) -> io::Result<()> {
        let plan = &self.plan;
        let mut previous = 0;
        for ((offset, sheet), workbook_sheet) in plan.sheets.iter().zip(&self.workbook.sheets) {
            writer.write_all(&plan.metadata[previous..*offset])?;
            sheet.write(writer, &plan.columns, &workbook_sheet.cells)?;
            previous = *offset;
        }
        writer.write_all(&plan.metadata[previous..])
    }
}

struct SheetOutput {
    spans: Vec<Span>,
    templates: BTreeMap<u32, Template>,
}

enum Span {
    Rich {
        cells: Range<usize>,
        starts_array: bool,
    },
    Blanks {
        style: u32,
        columns: Range<usize>,
        row: String,
        starts_array: bool,
    },
}

impl SheetOutput {
    fn plan(
        cells: &[Cell],
        blanks: &SheetBlanks,
        column_widths: &[u32],
        bytes_left: &mut u64,
    ) -> Result<Self, QueryError> {
        let templates = blanks
            .prototypes
            .iter()
            .map(|(&style, cell)| Template::new(cell).map(|template| (style, template)))
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        let mut spans = Vec::new();
        let mut starts_array = true;
        let mut first_rich = 0;
        for run in &blanks.runs {
            let end_rich = first_rich
                + cells[first_rich..]
                    .iter()
                    .take_while(|cell| cell.address < run.first)
                    .count();
            plan_rich(
                &mut spans,
                cells,
                first_rich..end_rich,
                &mut starts_array,
                bytes_left,
            )?;
            first_rich = end_rich;
            let columns = (run.first.column() as usize - 1)..run.last_column as usize;
            let row = run.first.row().to_string();
            let template = &templates[&run.style];
            let fixed_bytes = template.json.len() - template.address.len() + row.len() + 1;
            let letters = column_widths[columns.end] - column_widths[columns.start];
            let size =
                (fixed_bytes * columns.len() + letters as usize - usize::from(starts_array)) as u64;
            charge(bytes_left, size).map_err(|_| output_limit())?;
            spans.push(Span::Blanks {
                style: run.style,
                columns,
                row,
                starts_array,
            });
            starts_array = false;
        }
        plan_rich(
            &mut spans,
            cells,
            first_rich..cells.len(),
            &mut starts_array,
            bytes_left,
        )?;
        Ok(Self { spans, templates })
    }

    fn write(
        &self,
        writer: &mut impl Write,
        column_letters: &[String],
        rich: &[Cell],
    ) -> io::Result<()> {
        for span in &self.spans {
            match span {
                Span::Rich {
                    cells,
                    starts_array,
                } => {
                    write_cells(writer, &rich[cells.clone()], *starts_array)?;
                }
                Span::Blanks {
                    style,
                    columns,
                    row,
                    starts_array,
                } => {
                    let template = &self.templates[style];
                    let before = &template.json[..template.address.start];
                    let after = &template.json[template.address.end..];
                    let mut separator = if *starts_array { &b""[..] } else { &b","[..] };
                    for column in &column_letters[columns.clone()] {
                        writer.write_all(separator)?;
                        writer.write_all(before)?;
                        writer.write_all(column.as_bytes())?;
                        writer.write_all(row.as_bytes())?;
                        writer.write_all(after)?;
                        separator = b",";
                    }
                }
            }
        }
        Ok(())
    }
}

fn plan_rich(
    spans: &mut Vec<Span>,
    cells: &[Cell],
    range: Range<usize>,
    starts_array: &mut bool,
    bytes_left: &mut u64,
) -> Result<(), QueryError> {
    if range.is_empty() {
        return Ok(());
    }
    write_cells(
        &mut Preflight(bytes_left),
        &cells[range.clone()],
        *starts_array,
    )
    .map_err(|error| {
        if error.is_io() {
            output_limit()
        } else {
            serialization_error(error)
        }
    })?;
    spans.push(Span::Rich {
        cells: range,
        starts_array: *starts_array,
    });
    *starts_array = false;
    Ok(())
}

fn write_cells(
    writer: &mut impl Write,
    cells: &[Cell],
    mut starts_array: bool,
) -> serde_json::Result<()> {
    for cell in cells {
        if !starts_array {
            writer.write_all(b",").map_err(serde_json::Error::io)?;
        }
        serde_json::to_writer(&mut *writer, cell)?;
        starts_array = false;
    }
    Ok(())
}

struct Preflight<'a>(&'a mut u64);

impl Write for Preflight<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.write_all(bytes)?;
        Ok(bytes.len())
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        charge(self.0, bytes.len() as u64)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn charge(bytes_left: &mut u64, size: u64) -> io::Result<()> {
    *bytes_left = bytes_left
        .checked_sub(size)
        .ok_or_else(|| io::Error::other("encoded output byte limit exceeded"))?;
    Ok(())
}

fn output_limit() -> QueryError {
    QueryError {
        code: "output_limit".into(),
        message: "canonical JSON exceeds the output budget; use inspect, find, and read to recover bounded evidence, or raise the configured output limit".into(),
    }
}

fn serialization_error(error: serde_json::Error) -> QueryError {
    layout_error(&error.to_string())
}

fn layout_error(message: &str) -> QueryError {
    QueryError {
        code: "serialization_error".into(),
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CellStorageType, StoredCell};

    #[test]
    fn bare_cells_exceed_the_canonical_size_lower_bound() {
        let address = CellAddress::new(1, 1).unwrap();
        let cell = Cell::new(
            address,
            StoredCell {
                storage_type: CellStorageType::Date,
                ..StoredCell::default()
            },
        );
        assert!(serde_json::to_vec(&cell).unwrap().len() as u64 >= MIN_CELL_JSON_BYTES);
    }
}
