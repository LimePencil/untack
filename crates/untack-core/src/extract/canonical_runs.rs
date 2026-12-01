use super::{Budget, ExtractOptions, StyledBlankRetention, extract_path_with_budget};
use crate::{
    address::CellAddress,
    limits::Limits,
    model::{
        Cell, CellStorageType, CellStyle, CellValue, ExtractionStatus, RawValue, StoredCell,
        Workbook,
    },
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
pub(super) struct DeferredCells {
    pub(super) prototypes: BTreeMap<u32, Cell>,
    pub(super) runs: Vec<BlankRun>,
    numbers: Vec<CompactNumber>,
    numeric_text: String,
    number_styles: BTreeMap<u32, CellStyle>,
}

pub(super) struct BlankRun {
    pub(super) first: CellAddress,
    last_column: u32,
    style: u32,
}

struct CompactNumber {
    address: CellAddress,
    raw: Range<usize>,
    number: f64,
    style: u32,
}

impl DeferredCells {
    pub(super) fn finish(&mut self) -> bool {
        self.runs.sort_unstable_by_key(|run| run.first);
        self.numbers.sort_unstable_by_key(|number| number.address);
        !self.runs.is_empty() || !self.numbers.is_empty()
    }

    pub(super) fn push_number(&mut self, mut cell: Cell) -> Option<Cell> {
        // The row parser has already validated direct styles, formulas, and
        // cell metadata. This further restricts the serialized shapes.
        if cell.stored.storage_type != CellStorageType::Number
            || cell.stored.type_attribute.is_some()
            || !matches!(cell.stored.raw_value, RawValue::Text(_))
        {
            return Some(cell);
        }
        let Some(style) = cell.style.as_ref() else {
            return Some(cell);
        };
        let Some(index) = style.style_index else {
            return Some(cell);
        };
        if style.number_format_code.is_some() || style.style_index_attribute.is_some() {
            return Some(cell);
        }
        let Some(CellValue::Number(number)) = cell.stored.value else {
            unreachable!("only validated numeric cells reach canonical compaction");
        };
        let RawValue::Text(raw) = cell.stored.raw_value else {
            unreachable!("raw text checked above");
        };
        self.number_styles
            .entry(index)
            .or_insert_with(|| cell.style.take().unwrap());
        let start = self.numeric_text.len();
        self.numeric_text.push_str(&raw);
        self.numbers.push(CompactNumber {
            address: cell.address,
            raw: start..self.numeric_text.len(),
            number,
            style: index,
        });
        None
    }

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
    blanks: BTreeMap<u32, DeferredCells>,
}

pub fn extract_canonical_path(
    path: &Path,
    limits: &Limits,
    options: ExtractOptions,
) -> Result<CanonicalSnapshot, PackageError> {
    extract_snapshot(path, limits, options, None, false).map(|(snapshot, _)| snapshot)
}

/// Return no snapshot when the validated canonical output certainly exceeds the byte budget.
/// A returned snapshot still requires exact output admission.
pub fn extract_canonical_with_output_limit(
    path: &Path,
    limits: &Limits,
    options: ExtractOptions,
    max_bytes: u64,
) -> Result<Option<CanonicalSnapshot>, PackageError> {
    extract_snapshot(path, limits, options, Some(max_bytes), false)
        .map(|(snapshot, over_limit)| (!over_limit).then_some(snapshot))
}

/// Prepare a CLI-only compact numeric snapshot for wide canonical output.
/// Callers obtain exact JSON through prepare; omitted cells are not exposed through workbook().
pub fn extract_compact_canonical_path(
    path: &Path,
    limits: &Limits,
    options: ExtractOptions,
    max_bytes: u64,
) -> Result<Option<CanonicalSnapshot>, PackageError> {
    extract_snapshot(path, limits, options, Some(max_bytes), true)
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
    compact_numbers: bool,
) -> Result<(CanonicalSnapshot, bool), PackageError> {
    let started = Instant::now();
    limits.validate()?;
    let mut budget = Budget::new(limits, started);
    budget.include_charts = options.include_charts;
    budget.styled_blanks = StyledBlankRetention::Canonical(BTreeMap::new());
    budget.canonical_compact_numbers = compact_numbers;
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
                blanks: &self.blanks,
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
            blanks: &self.blanks,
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
            .unwrap_or(0);
        let mut column_widths = vec![0u32];
        for column in 1..=last_column {
            let mut letters = CellAddress::new(1, column).unwrap().to_string();
            assert_eq!(letters.pop(), Some('1'));
            column_widths.push(column_widths.last().unwrap() + letters.len() as u32);
            output.columns.push(letters);
        }
        let no_blanks = DeferredCells::default();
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
    blanks: &'a BTreeMap<u32, DeferredCells>,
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
            let empty = DeferredCells::default();
            let deferred = self.blanks.get(&workbook_sheet.order).unwrap_or(&empty);
            sheet.write(writer, &plan.columns, &workbook_sheet.cells, deferred)?;
            previous = *offset;
        }
        writer.write_all(&plan.metadata[previous..])
    }
}

struct SheetOutput {
    templates: BTreeMap<u32, Template>,
}

enum Segment<'a> {
    Rich(&'a [Cell]),
    Blanks(&'a BlankRun),
    Numbers(&'a [CompactNumber]),
}

// Merge the same sorted ranges during byte admission and output. No intermediate
// vector of spans or row strings is kept with the original workbook.
fn segments<'a>(
    mut cells: &'a [Cell],
    deferred: &'a DeferredCells,
) -> impl Iterator<Item = (Segment<'a>, bool)> {
    let mut runs = deferred.runs.as_slice();
    let mut numbers = deferred.numbers.as_slice();
    let mut starts_array = true;
    std::iter::from_fn(move || {
        let cell = cells.first().map(|cell| cell.address);
        let run = runs.first().map(|run| run.first);
        let number = numbers.first().map(|number| number.address);
        let first = [cell, run, number].into_iter().flatten().min()?;
        let segment = if run == Some(first) {
            let (run, rest) = runs.split_first().unwrap();
            runs = rest;
            Segment::Blanks(run)
        } else if number == Some(first) {
            let next = [cell, run].into_iter().flatten().min();
            let end = numbers
                .iter()
                .take_while(|number| next.is_none_or(|next| number.address < next))
                .count();
            let (selected, rest) = numbers.split_at(end);
            numbers = rest;
            Segment::Numbers(selected)
        } else {
            let next = [run, number].into_iter().flatten().min();
            let end = cells
                .iter()
                .take_while(|cell| next.is_none_or(|next| cell.address < next))
                .count();
            let (selected, rest) = cells.split_at(end);
            cells = rest;
            Segment::Rich(selected)
        };
        Some((segment, std::mem::replace(&mut starts_array, false)))
    })
}

impl SheetOutput {
    fn plan(
        cells: &[Cell],
        blanks: &DeferredCells,
        column_widths: &[u32],
        bytes_left: &mut u64,
    ) -> Result<Self, QueryError> {
        let templates = blanks
            .prototypes
            .iter()
            .map(|(&style, cell)| Template::new(cell).map(|template| (style, template)))
            .collect::<Result<BTreeMap<_, _>, _>>()?;
        let number_widths = number_static_widths(&blanks.number_styles)?;
        for (segment, starts_array) in segments(cells, blanks) {
            match segment {
                Segment::Rich(cells) => {
                    write_cells(&mut Preflight(bytes_left), cells, starts_array).map_err(
                        |error| {
                            if error.is_io() {
                                output_limit()
                            } else {
                                serialization_error(error)
                            }
                        },
                    )?;
                }
                Segment::Numbers(numbers) => {
                    plan_numbers(numbers, blanks, &number_widths, bytes_left, starts_array)?;
                }
                Segment::Blanks(run) => {
                    let row_width = run.first.row().ilog10() as usize + 1;
                    let template = &templates[&run.style];
                    let fixed_bytes = template.json.len() - template.address.len() + row_width + 1;
                    let start = run.first.column() as usize - 1;
                    let end = run.last_column as usize;
                    let letters = column_widths[end] - column_widths[start];
                    let size = (fixed_bytes * (end - start) + letters as usize
                        - usize::from(starts_array)) as u64;
                    charge(bytes_left, size).map_err(|_| output_limit())?;
                }
            }
        }
        Ok(Self { templates })
    }

    fn write(
        &self,
        writer: &mut impl Write,
        column_letters: &[String],
        cells: &[Cell],
        deferred: &DeferredCells,
    ) -> io::Result<()> {
        let mut number_cell = None;
        for (segment, starts_array) in segments(cells, deferred) {
            match segment {
                Segment::Rich(cells) => {
                    write_cells(writer, cells, starts_array)?;
                }
                Segment::Numbers(numbers) => {
                    write_numbers(writer, numbers, deferred, &mut number_cell, starts_array)?;
                }
                Segment::Blanks(run) => {
                    let row = run.first.row().to_string();
                    let template = &self.templates[&run.style];
                    let before = &template.json[..template.address.start];
                    let after = &template.json[template.address.end..];
                    let mut separator = if starts_array { &b""[..] } else { &b","[..] };
                    let start = run.first.column() as usize - 1;
                    let end = run.last_column as usize;
                    for column in &column_letters[start..end] {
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

fn number_static_widths(
    styles: &BTreeMap<u32, CellStyle>,
) -> Result<BTreeMap<u32, u64>, QueryError> {
    let Some(first_style) = styles.values().next() else {
        return Ok(BTreeMap::new());
    };
    let sample = Cell {
        style: Some(first_style.clone()),
        ..Cell::new(
            CellAddress::new(1, 1).unwrap(),
            StoredCell {
                raw_value: RawValue::Text(String::new()),
                value: Some(CellValue::Number(0.0)),
                ..StoredCell::default()
            },
        )
    };
    let variable = serde_width(&sample.address)?
        + serde_width("")?
        + serde_width(&0.0_f64)?
        + serde_width(&sample.style)?;
    let invariant = serde_width(&sample)?
        .checked_sub(variable)
        .ok_or_else(|| layout_error("canonical numeric exemplar is shorter than its fields"))?;
    styles
        .iter()
        .map(|(&id, style)| Ok((id, invariant + serde_width(&Some(style))?)))
        .collect()
}

fn serde_width(value: &(impl serde::Serialize + ?Sized)) -> Result<u64, QueryError> {
    let mut remaining = u64::MAX;
    serde_json::to_writer(Preflight(&mut remaining), value).map_err(serialization_error)?;
    Ok(u64::MAX - remaining)
}

fn plan_numbers(
    numbers: &[CompactNumber],
    deferred: &DeferredCells,
    widths: &BTreeMap<u32, u64>,
    bytes_left: &mut u64,
    mut starts_array: bool,
) -> Result<(), QueryError> {
    let mut style_width = None;
    for number in numbers {
        let width = match style_width {
            Some((style, width)) if style == number.style => width,
            _ => {
                let width = widths[&number.style];
                style_width = Some((number.style, width));
                width
            }
        };
        charge(bytes_left, width + u64::from(!starts_array)).map_err(|_| output_limit())?;
        let mut count = Preflight(bytes_left);
        serde_json::to_writer(&mut count, &number.address).map_err(number_preflight_error)?;
        serde_json::to_writer(&mut count, &deferred.numeric_text[number.raw.clone()])
            .map_err(number_preflight_error)?;
        serde_json::to_writer(&mut count, &number.number).map_err(number_preflight_error)?;
        starts_array = false;
    }
    Ok(())
}

fn number_preflight_error(error: serde_json::Error) -> QueryError {
    if error.is_io() {
        output_limit()
    } else {
        serialization_error(error)
    }
}

fn write_numbers(
    writer: &mut impl Write,
    numbers: &[CompactNumber],
    deferred: &DeferredCells,
    scratch: &mut Option<Cell>,
    mut starts_array: bool,
) -> serde_json::Result<()> {
    for number in numbers {
        let cell = scratch.get_or_insert_with(|| {
            Cell::new(
                number.address,
                StoredCell {
                    raw_value: RawValue::Text(String::new()),
                    ..StoredCell::default()
                },
            )
        });
        cell.address = number.address;
        if cell.style.as_ref().and_then(|style| style.style_index) != Some(number.style) {
            cell.style = Some(deferred.number_styles[&number.style].clone());
        }
        let RawValue::Text(raw) = &mut cell.stored.raw_value else {
            unreachable!("numeric scratch stores raw text");
        };
        raw.clear();
        raw.push_str(&deferred.numeric_text[number.raw.clone()]);
        cell.stored.value = Some(CellValue::Number(number.number));
        write_cells(writer, std::slice::from_ref(cell), starts_array)?;
        starts_array = false;
    }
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
    fn compact_numeric_admission_counts_actual_serde_bytes() {
        let mut deferred = DeferredCells::default();
        let long = format!("{}-1.25E+2", " \r\n\t".repeat(4096));
        let examples = [
            ("XFD1048576", "-0.0", -0.0, 1),
            ("A1", "0.0", 0.0, 0),
            ("Z10", "1.25E+2", 125.0, 1),
            ("AA2", "5e-324", f64::from_bits(1), 0),
            ("BA100", " \t\n\r\"\\ 원본 ", f64::MAX, 17),
            ("B2", long.as_str(), -125.0, 0),
        ];
        for (address, raw, number, style) in examples {
            let mut cell = Cell::new(
                address.parse().unwrap(),
                StoredCell {
                    raw_value: RawValue::Text(raw.into()),
                    value: Some(CellValue::Number(number)),
                    ..StoredCell::default()
                },
            );
            cell.style = Some(CellStyle {
                style_index: Some(style),
                number_format_id: Some(if style == 0 { 0 } else { 101 }),
                xf_id: (style == 17).then_some(431),
                apply_number_format: (style != 0).then_some(true),
                ..CellStyle::default()
            });
            assert!(deferred.push_number(cell).is_none());
        }
        assert!(deferred.finish());
        let widths = number_static_widths(&deferred.number_styles).unwrap();
        for starts_array in [false, true] {
            for numbers in [deferred.numbers.as_slice(), &deferred.numbers[1..4]] {
                let mut exact = Vec::new();
                write_numbers(&mut exact, numbers, &deferred, &mut None, starts_array).unwrap();
                let mut allowed = exact.len() as u64;
                plan_numbers(numbers, &deferred, &widths, &mut allowed, starts_array).unwrap();
                assert_eq!(allowed, 0);
                let mut short = exact.len() as u64 - 1;
                assert_eq!(
                    plan_numbers(numbers, &deferred, &widths, &mut short, starts_array)
                        .unwrap_err(),
                    output_limit(),
                );
            }
        }
    }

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
