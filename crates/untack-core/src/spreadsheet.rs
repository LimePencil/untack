//! Compact saved spreadsheet content with bounded, sparse sheet selection.

use crate::{
    address::{CellAddress, CellRange, MAX_COLUMNS, MAX_ROWS},
    export::SavedValue,
    limits::{LimitError, Limits},
    model::{
        Cell, CellFormat, CellStorageType, CellStyle, CellValue, Chart, Comment, CoreProperties,
        CoverageStatus, DateSystem, DetectedFormat, Diagnostic, DrawingText, ExtractionStatus,
        FeatureCoverage, FileHash, Hyperlink, RawValue, Severity, Sheet, SheetVisibility,
        ThreadedComment,
    },
    package::PackageError,
    query::{BoundedJsonError, write_bounded_json},
};
use serde::{
    Serialize, Serializer,
    ser::{SerializeStruct, SerializeTuple},
};
use std::{num::NonZeroU32, ops::RangeInclusive, time::Instant};

/// A saved-content snapshot that can be read repeatedly without reopening the source.
pub struct Spreadsheet {
    source_sheet_count: usize,
    file_hash: FileHash,
    format: DetectedFormat,
    date_system: DateSystem,
    extraction_status: ExtractionStatus,
    core_properties: Option<CoreProperties>,
    number_formats: Vec<NumberFormat>,
    base_formats: Vec<CellFormat>,
    diagnostics: Vec<Diagnostic>,
    coverage: Vec<FeatureCoverage>,
    sheets: Vec<SavedSheet>,
}

#[derive(Serialize)]
struct NumberFormat {
    id: u32,
    code: String,
}

struct SavedSheet {
    id: String,
    name: String,
    order: u32,
    part: String,
    visibility: SheetVisibility,
    observed_bounds: Option<CellRange>,
    cells: Vec<SavedCell>,
    merges: Vec<CellRange>,
    hyperlinks: Vec<Hyperlink>,
    comments: Vec<(CellAddress, Comment)>,
    threaded_comments: Vec<ThreadedComment>,
    drawing_text: Vec<DrawingText>,
    charts: Vec<Chart>,
    diagnostics: Vec<Diagnostic>,
}

struct SavedCell {
    address: CellAddress,
    value: Option<CellValue>,
    raw: RawValue,
    source_text: Option<String>,
    storage_type: CellStorageType,
    formula: Option<String>,
    style: Option<CellStyle>,
}

impl From<Sheet> for SavedSheet {
    fn from(sheet: Sheet) -> Self {
        let mut comments = Vec::new();
        let cells = sheet
            .cells
            .into_iter()
            .filter_map(|cell| {
                let keep = has_saved_content(&cell);
                let address = cell.address;
                for comment in cell.comments {
                    comments.push((address, comment));
                }
                if !keep {
                    return None;
                }
                let stored = cell.stored;
                let (formula, value, raw) = match cell.formula {
                    Some(formula) => (Some(formula.text), formula.cache.value, formula.cache.raw),
                    None => (None, stored.value, stored.raw_value),
                };
                let style = cell
                    .style
                    .filter(|_| matches!(value, Some(CellValue::Number(_))));
                let source_text = match (&value, &raw) {
                    (None | Some(CellValue::Unsupported { raw: None, .. }), RawValue::Missing) => {
                        stored.source_text
                    }
                    _ => None,
                };
                Some(SavedCell {
                    address,
                    value,
                    raw,
                    source_text,
                    storage_type: stored.storage_type,
                    formula,
                    style,
                })
            })
            .collect();
        comments.extend(
            sheet
                .unattached_comments
                .into_iter()
                .map(|entry| (entry.address, entry.comment)),
        );
        Self {
            id: sheet.id,
            name: sheet.name,
            order: sheet.order,
            part: sheet.part,
            visibility: sheet.visibility,
            observed_bounds: sheet.observed_bounds,
            cells,
            merges: sheet.merges.into_iter().map(|merge| merge.range).collect(),
            hyperlinks: sheet.hyperlinks,
            comments,
            threaded_comments: sheet.threaded_comments,
            drawing_text: sheet.drawing_text,
            charts: sheet.charts,
            diagnostics: sheet.diagnostics,
        }
    }
}

/// Options for opening a compact spreadsheet snapshot.
#[derive(Debug, Clone, Default)]
pub struct OpenOptions {
    pub include_charts: bool,
    /// Recover unambiguous OOXML worksheet bindings and keep readable
    /// cells when optional parts fail. Keep original sheet slots in a
    /// partial workbook or an explicit sheet selection. In BIFF8, skip
    /// out-of-grid scalar records.
    pub recover_sheets: bool,
    /// For OOXML, BIFF8, and Cell8, retain at most this many initial sheets
    /// within the configured sheet ceiling. The projected count is the retained count.
    pub sheet_limit: Option<NonZeroU32>,
    /// Decode these original zero-based sheet orders. An empty list reads the
    /// catalog only. Omitted sheets retain their original slots and metadata.
    /// Repeated or nonexistent indices have no effect.
    pub sheet_indices: Option<Vec<u32>>,
}

pub(crate) fn includes_sheet(sorted_indices: Option<&[u32]>, order: u32) -> bool {
    sorted_indices.is_none_or(|indices| indices.binary_search(&order).is_ok())
}

/// The portion of each selected sheet to serialize.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProjectionMode {
    #[default]
    All,
    Metadata,
    Cells,
}

/// A zero-based workbook sheet index and optional one-based inclusive row bounds.
/// Row bounds require an explicit sheet index.
#[derive(Debug, Clone, Copy, Default)]
pub struct Selection {
    pub sheet_index: Option<usize>,
    pub start_row: Option<u32>,
    pub end_row: Option<u32>,
    pub mode: ProjectionMode,
}

#[derive(Debug, thiserror::Error)]
pub enum ProjectionError {
    #[error("sheet index {0} is outside the workbook")]
    SheetIndex(usize),
    #[error("row selection requires a sheet index")]
    MissingSheet,
    #[error("row bounds must be ordered and between 1 and {MAX_ROWS}")]
    RowBounds,
    #[error("column selection requires a sheet index and cells-only mode")]
    ColumnSelection,
    #[error("column bounds must be ordered and between 1 and {MAX_COLUMNS}")]
    ColumnBounds,
    #[error(
        "spreadsheet JSON exceeds the output budget. Select a sheet, row range, or cells-only column range, or raise the configured output limit"
    )]
    OutputLimit,
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error("{0}")]
    Serialization(String),
}

/// Extract saved values from workbook bytes without recalculating formulas.
/// Charts are opt-in. The same input and extraction limits apply as for other readers.
pub fn extract_bytes(
    bytes: Vec<u8>,
    limits: &Limits,
    include_charts: bool,
) -> Result<Spreadsheet, PackageError> {
    extract_bytes_with_options(
        bytes,
        limits,
        OpenOptions {
            include_charts,
            ..OpenOptions::default()
        },
    )
}

pub fn extract_bytes_with_options(
    bytes: Vec<u8>,
    limits: &Limits,
    options: OpenOptions,
) -> Result<Spreadsheet, PackageError> {
    let started = Instant::now();
    let content = crate::content::extract_saved_values_bytes_with_options(bytes, limits, options)?;
    let workbook = content.workbook;
    let snapshot = Spreadsheet {
        source_sheet_count: content.source_sheet_count,
        file_hash: workbook.source.sha256,
        format: workbook.format,
        date_system: workbook.date_system,
        extraction_status: workbook.extraction_status,
        core_properties: workbook.core_properties,
        number_formats: workbook
            .styles
            .number_formats
            .into_iter()
            .map(|format| NumberFormat {
                id: format.id,
                code: format.decoded_code.unwrap_or(format.format_code),
            })
            .collect(),
        base_formats: workbook.styles.cell_style_formats,
        diagnostics: workbook.diagnostics,
        coverage: workbook
            .coverage
            .into_iter()
            .filter(|scope| {
                matches!(
                    scope.status,
                    CoverageStatus::PresentButUnsupported | CoverageStatus::Unverified
                )
            })
            .collect(),
        sheets: workbook.sheets.into_iter().map(SavedSheet::from).collect(),
    };
    limits.check_processing_time(started)?;
    Ok(snapshot)
}

impl Spreadsheet {
    /// Number of source sheets before applying the snapshot's sheet limit.
    pub fn source_sheet_count(&self) -> usize {
        self.source_sheet_count
    }

    /// SHA-256 of the original workbook bytes, independent of sheet selection.
    pub fn file_hash(&self) -> &FileHash {
        &self.file_hash
    }

    pub fn extraction_status(&self) -> ExtractionStatus {
        self.extraction_status
    }

    /// Serialize the requested projection within the encoded byte budget.
    /// The writer stops on overflow and returns no partial JSON.
    pub fn bounded_json(
        &self,
        selection: Selection,
        limits: &Limits,
    ) -> Result<Vec<u8>, ProjectionError> {
        self.serialize_selection(selection, None, limits)
    }

    /// Serialize a cells-only selection within inclusive, one-based column bounds.
    /// The selection must identify one sheet.
    pub fn bounded_json_in_columns(
        &self,
        selection: Selection,
        columns: RangeInclusive<u32>,
        limits: &Limits,
    ) -> Result<Vec<u8>, ProjectionError> {
        if selection.sheet_index.is_none() || selection.mode != ProjectionMode::Cells {
            return Err(ProjectionError::ColumnSelection);
        }
        if columns.is_empty() || *columns.start() == 0 || *columns.end() > MAX_COLUMNS {
            return Err(ProjectionError::ColumnBounds);
        }
        self.serialize_selection(selection, Some(columns), limits)
    }

    fn serialize_selection(
        &self,
        selection: Selection,
        columns: Option<RangeInclusive<u32>>,
        limits: &Limits,
    ) -> Result<Vec<u8>, ProjectionError> {
        let started = Instant::now();
        limits.check_processing_time(started)?;
        let sheets = match selection.sheet_index {
            Some(index) => std::slice::from_ref(
                self.sheets
                    .get(index)
                    .ok_or(ProjectionError::SheetIndex(index))?,
            ),
            None if selection.start_row.is_some() || selection.end_row.is_some() => {
                return Err(ProjectionError::MissingSheet);
            }
            None => &self.sheets,
        };
        let start = selection.start_row.unwrap_or(1);
        let end = selection.end_row.unwrap_or(MAX_ROWS);
        if start == 0 || start > end || end > MAX_ROWS {
            return Err(ProjectionError::RowBounds);
        }
        let view = WorkbookView {
            workbook: self,
            sheets,
            start,
            end,
            columns,
            mode: selection.mode,
        };
        write_bounded_json(&view, limits.max_output_bytes, || {
            limits.check_processing_time(started)
        })
        .map_err(|error| match error {
            BoundedJsonError::OutputLimit => ProjectionError::OutputLimit,
            BoundedJsonError::Limit(error) => ProjectionError::Limit(error),
            BoundedJsonError::Serialization(error) => {
                ProjectionError::Serialization(error.to_string())
            }
        })
    }
}

/// Serialize borrowed items lazily so large projections need no intermediate tree.
struct Items<I>(I);

impl<I> Serialize for Items<I>
where
    I: Iterator + Clone,
    I::Item: Serialize,
{
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.clone())
    }
}

fn when<T>(included: bool, items: &[T]) -> &[T] {
    if included { items } else { &[] }
}

struct WorkbookView<'a> {
    workbook: &'a Spreadsheet,
    sheets: &'a [SavedSheet],
    start: u32,
    end: u32,
    columns: Option<RangeInclusive<u32>>,
    mode: ProjectionMode,
}

impl Serialize for WorkbookView<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let workbook = self.workbook;
        let metadata = self.mode != ProjectionMode::Cells;
        let core_properties = workbook.core_properties.as_ref().filter(|_| metadata);
        let mut output = serializer
            .serialize_struct("Spreadsheet", 10 + usize::from(core_properties.is_some()))?;
        output.serialize_field("schema_version", &1)?;
        output.serialize_field("file_hash", &workbook.file_hash)?;
        output.serialize_field("format", &workbook.format)?;
        output.serialize_field("date_system", &workbook.date_system)?;
        output.serialize_field("extraction_status", &workbook.extraction_status)?;
        output.serialize_field("sheet_count", &workbook.sheets.len())?;
        if let Some(properties) = core_properties {
            output.serialize_field("core_properties", properties)?;
        }
        output.serialize_field("number_formats", when(metadata, &workbook.number_formats))?;
        output.serialize_field(
            "diagnostics",
            &Items(
                when(metadata, &workbook.diagnostics)
                    .iter()
                    .map(DiagnosticView::from),
            ),
        )?;
        output.serialize_field("coverage", when(metadata, &workbook.coverage))?;
        output.serialize_field(
            "sheets",
            &Items(
                self.sheets
                    .iter()
                    .map(|sheet| SheetView { sheet, scope: self }),
            ),
        )?;
        output.end()
    }
}

struct SheetView<'a> {
    sheet: &'a SavedSheet,
    scope: &'a WorkbookView<'a>,
}

impl Serialize for SheetView<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let sheet = self.sheet;
        let scope = self.scope;
        let metadata = scope.mode != ProjectionMode::Cells;
        let in_rows = |address: CellAddress| (scope.start..=scope.end).contains(&address.row());
        let intersects =
            |range: CellRange| range.start().row() <= scope.end && range.end().row() >= scope.start;
        let includes = |range: Option<CellRange>| range.is_none_or(intersects);
        let (first_column, last_column) =
            scope.columns.as_ref().map_or((1, MAX_COLUMNS), |columns| {
                (*columns.start(), *columns.end())
            });
        let cells = cells_between(
            &sheet.cells,
            (scope.start, first_column),
            (scope.end, last_column),
        );

        let mut output = serializer.serialize_struct("Sheet", 14)?;
        output.serialize_field("id", &sheet.id)?;
        output.serialize_field("name", &sheet.name)?;
        output.serialize_field("order", &sheet.order)?;
        output.serialize_field("part", &sheet.part)?;
        output.serialize_field("visibility", &sheet.visibility)?;
        output.serialize_field("observed_bounds", &sheet.observed_bounds)?;
        output.serialize_field(
            "cells",
            &Items(
                when(scope.mode != ProjectionMode::Metadata, cells)
                    .iter()
                    .filter(|cell| {
                        scope
                            .columns
                            .as_ref()
                            .is_none_or(|columns| columns.contains(&cell.address.column()))
                    })
                    .map(|cell| CellView(cell, scope.workbook)),
            ),
        )?;
        output.serialize_field(
            "merges",
            &Items(
                when(metadata, &sheet.merges)
                    .iter()
                    .filter(|range| intersects(**range)),
            ),
        )?;
        output.serialize_field(
            "hyperlinks",
            &Items(
                when(metadata, &sheet.hyperlinks)
                    .iter()
                    .filter(|link| intersects(link.range))
                    .map(HyperlinkView::from),
            ),
        )?;
        output.serialize_field(
            "comments",
            &Items(
                when(metadata, &sheet.comments)
                    .iter()
                    .filter(|(address, _)| in_rows(*address))
                    .map(|(address, comment)| CommentView::new(*address, comment)),
            ),
        )?;
        output.serialize_field(
            "threaded_comments",
            &Items(
                when(metadata, &sheet.threaded_comments)
                    .iter()
                    .filter(|comment| includes(comment.range))
                    .map(ThreadedCommentView::from),
            ),
        )?;
        output.serialize_field(
            "drawing_text",
            &Items(
                when(metadata, &sheet.drawing_text)
                    .iter()
                    .filter(|shape| includes(shape.anchor)),
            ),
        )?;
        output.serialize_field(
            "charts",
            &Items(
                when(metadata, &sheet.charts)
                    .iter()
                    .filter(|chart| includes(chart.anchor)),
            ),
        )?;
        output.serialize_field(
            "diagnostics",
            &Items(
                when(metadata, &sheet.diagnostics)
                    .iter()
                    .filter(|diagnostic| {
                        includes(diagnostic.source.as_ref().map(|source| source.range))
                    })
                    .map(DiagnosticView::from),
            ),
        )?;
        output.end()
    }
}

fn cells_between(cells: &[SavedCell], start: (u32, u32), end: (u32, u32)) -> &[SavedCell] {
    let position = |cell: &SavedCell| (cell.address.row(), cell.address.column());
    let first = cells.partition_point(|cell| position(cell) < start);
    let last = cells.partition_point(|cell| position(cell) <= end);
    &cells[first..last]
}

fn has_saved_content(cell: &Cell) -> bool {
    cell.formula.is_some()
        || !matches!(cell.stored.value, None | Some(CellValue::Blank))
        || matches!(cell.stored.raw_value, RawValue::Text(_))
        || cell.stored.source_text.is_some()
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum CellKind {
    Number,
    Date,
    Boolean,
    Error,
    Blank,
    Unsupported,
}

#[derive(Serialize)]
struct CellDetails<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<CellKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    number_format_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effective_number_format_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    formula: Option<&'a str>,
}

impl CellDetails<'_> {
    fn is_empty(&self) -> bool {
        self.kind.is_none()
            && self.raw.is_none()
            && self.number_format_id.is_none()
            && self.effective_number_format_id.is_none()
            && self.formula.is_none()
    }
}

struct CellView<'a>(&'a SavedCell, &'a Spreadsheet);

impl Serialize for CellView<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self(cell, workbook) = *self;
        let value = cell.value.as_ref();
        let raw = &cell.raw;
        let display = SavedValue {
            value,
            raw,
            source_text: cell.source_text.as_deref(),
            storage_type: cell.storage_type,
            has_formula: cell.formula.is_some(),
            style: cell.style.as_ref(),
        }
        .text(workbook.date_system, &workbook.base_formats);
        let kind = match value {
            Some(CellValue::String(_)) => None,
            Some(CellValue::Number(_)) => Some(CellKind::Number),
            Some(CellValue::Date(_)) => Some(CellKind::Date),
            Some(CellValue::Boolean(_)) => Some(CellKind::Boolean),
            Some(CellValue::Error(_)) => Some(CellKind::Error),
            Some(CellValue::Blank) => Some(CellKind::Blank),
            Some(CellValue::Unsupported { .. }) => Some(CellKind::Unsupported),
            None if display.as_deref().is_some_and(|text| !text.is_empty()) => {
                Some(CellKind::Unsupported)
            }
            None => Some(CellKind::Blank),
        };
        let raw = raw
            .as_text()
            .filter(|raw| kind.is_some() && Some(*raw) != display.as_deref());
        let style = cell.style.as_ref();
        let number_format_id = style
            .and_then(|style| style.number_format_id)
            .filter(|id| *id != 0);
        let effective_number_format_id = style
            .and_then(|style| style.effective_number_format.as_deref())
            .map(|format| format.number_format_id)
            .filter(|id| *id != number_format_id.unwrap_or(0));
        let formula = cell
            .formula
            .as_deref()
            .filter(|_| display.as_deref().is_none_or(str::is_empty));
        let details = CellDetails {
            kind,
            raw,
            number_format_id,
            effective_number_format_id,
            formula,
        };
        let has_details = !details.is_empty();
        let mut tuple = serializer.serialize_tuple(if has_details { 4 } else { 3 })?;
        tuple.serialize_element(&cell.address.row())?;
        tuple.serialize_element(&cell.address.column())?;
        tuple.serialize_element(&display)?;
        if has_details {
            tuple.serialize_element(&details)?;
        }
        tuple.end()
    }
}

#[derive(Serialize)]
struct DiagnosticView<'a> {
    code: &'a str,
    severity: Severity,
    message: &'a str,
    part: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sheet_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    range: Option<CellRange>,
}

impl<'a> From<&'a Diagnostic> for DiagnosticView<'a> {
    fn from(diagnostic: &'a Diagnostic) -> Self {
        Self {
            code: &diagnostic.code,
            severity: diagnostic.severity,
            message: &diagnostic.message,
            part: diagnostic.part.as_deref(),
            sheet_id: diagnostic
                .source
                .as_ref()
                .map(|source| source.sheet_id.as_str()),
            range: diagnostic.source.as_ref().map(|source| source.range),
        }
    }
}

#[derive(Serialize)]
struct HyperlinkView<'a> {
    range: CellRange,
    target: Option<&'a str>,
    location: Option<&'a str>,
    display: Option<&'a str>,
    tooltip: Option<&'a str>,
}

impl<'a> From<&'a Hyperlink> for HyperlinkView<'a> {
    fn from(link: &'a Hyperlink) -> Self {
        Self {
            range: link.range,
            target: link.target.as_deref(),
            location: link.location.as_deref(),
            display: link.display.as_deref(),
            tooltip: link.tooltip.as_deref(),
        }
    }
}

#[derive(Serialize)]
struct CommentView<'a> {
    address: CellAddress,
    author: Option<&'a str>,
    text: &'a str,
}

impl<'a> CommentView<'a> {
    fn new(address: CellAddress, comment: &'a Comment) -> Self {
        Self {
            address,
            author: comment.author.as_deref(),
            text: &comment.text,
        }
    }
}

#[derive(Serialize)]
struct ThreadedCommentView<'a> {
    range: Option<CellRange>,
    text: Option<&'a str>,
    person_id: Option<&'a str>,
    id: Option<&'a str>,
    parent_id: Option<&'a str>,
}

impl<'a> From<&'a ThreadedComment> for ThreadedCommentView<'a> {
    fn from(comment: &'a ThreadedComment) -> Self {
        Self {
            range: comment.range,
            text: comment.text.as_deref(),
            person_id: comment.person_id.as_deref(),
            id: comment.id.as_deref(),
            parent_id: comment.parent_id.as_deref(),
        }
    }
}
