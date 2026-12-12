//! Compact saved spreadsheet content with bounded, sparse sheet selection.

use crate::{
    address::{CellAddress, CellRange, MAX_COLUMNS, MAX_ROWS},
    chunks::{
        self, ChunkError, ChunkOptions, ChunkPage, ChunkPageError, ChunkSelection, SnapshotStream,
    },
    export::{saved_cell_text, saved_scalar},
    limits::{LimitError, Limits},
    model::{
        Cell, CellValue, Comment, CoverageStatus, Diagnostic, ExtractionStatus, FileHash,
        Hyperlink, RawValue, Severity, Sheet, ThreadedComment, Workbook,
    },
    package::PackageError,
    query::{BoundedJsonError, write_bounded_json},
};
use serde::{
    Serialize, Serializer,
    ser::{SerializeStruct, SerializeTuple},
};
use std::{
    num::{NonZeroU32, NonZeroU64},
    ops::RangeInclusive,
    time::Instant,
};

/// A saved-content snapshot that can be read repeatedly without reopening the source.
pub struct Spreadsheet {
    workbook: Workbook,
    stream: Option<Box<SnapshotStream>>,
}

/// A passage selection on an open snapshot. A range requires a zero-based sheet index.
#[derive(Clone, Copy, Debug)]
pub struct ChunkRequest {
    pub sheet_index: Option<usize>,
    pub range: Option<CellRange>,
    pub include_hidden: bool,
    pub chunk_bytes: u64,
    pub options: ChunkOptions,
}

impl ChunkRequest {
    pub(crate) fn selection(self, workbook: &Workbook) -> Result<ChunkSelection<'_>, ChunkError> {
        let sheet_id = self
            .sheet_index
            .map(|index| {
                workbook
                    .sheets
                    .get(index)
                    .map(|sheet| sheet.id.as_str())
                    .ok_or_else(|| ChunkError::UnknownSheet(format!("index {index}")))
            })
            .transpose()?;
        Ok(ChunkSelection {
            sheet_id,
            range: self.range,
            include_hidden: self.include_hidden,
            chunk_bytes: self.chunk_bytes,
        })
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
    /// Workbook identity and sheet slots, names, visibility and bounds only.
    Catalog,
}

impl ProjectionMode {
    fn includes_metadata(self) -> bool {
        matches!(self, Self::All | Self::Metadata)
    }

    fn includes_cells(self) -> bool {
        matches!(self, Self::All | Self::Cells)
    }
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
    let content = crate::content::extract_saved_values_bytes_with_options(bytes, limits, options)?;
    Ok(Spreadsheet {
        workbook: content.workbook,
        stream: None,
    })
}

/// Open a UTF-8 CSV or TSV snapshot. Sheet 0 is the only sheet in the catalog.
pub fn extract_delimited_bytes_with_options(
    bytes: Vec<u8>,
    limits: &Limits,
    format: crate::extract::DelimitedFormat,
    options: OpenOptions,
) -> Result<Spreadsheet, PackageError> {
    let workbook =
        crate::extract::extract_delimited_bytes_with_options(bytes, limits, format, options)?;
    Ok(Spreadsheet {
        workbook,
        stream: None,
    })
}

impl Spreadsheet {
    /// SHA-256 of the original workbook bytes, independent of sheet selection.
    pub fn file_hash(&self) -> &FileHash {
        &self.workbook.source.sha256
    }

    pub fn extraction_status(&self) -> ExtractionStatus {
        self.workbook.extraction_status
    }

    /// Serialize cited passages from the saved content retained by this snapshot.
    /// The output limit counts the entire JSON Lines stream, including newlines.
    /// An error yields no records.
    pub fn chunks_jsonl(
        &self,
        request: ChunkRequest,
        limits: &Limits,
    ) -> Result<Vec<u8>, ChunkError> {
        chunks::jsonl_with_options(
            &self.workbook,
            request.selection(&self.workbook)?,
            limits,
            request.options,
        )
    }

    /// Replace any current stream and read its first JSON page (`records`, `more`).
    /// Both the record and byte limits apply per page, including its final newline.
    pub fn start_chunk_pages(
        &mut self,
        request: ChunkRequest,
        page_size: NonZeroU64,
        limits: &Limits,
    ) -> Result<ChunkPage, ChunkPageError> {
        self.cancel_chunk_pages();
        let stream = SnapshotStream::new(request, page_size, limits)?;
        self.read_chunk_page(Box::new(stream))
    }

    /// Return the next page or `None` after completion, cancellation or an error.
    pub fn next_chunk_page(&mut self) -> Result<Option<ChunkPage>, ChunkPageError> {
        self.stream
            .take()
            .map(|stream| self.read_chunk_page(stream))
            .transpose()
    }

    fn read_chunk_page(
        &mut self,
        mut stream: Box<SnapshotStream>,
    ) -> Result<ChunkPage, ChunkPageError> {
        let page = stream.next(&self.workbook)?;
        if stream.has_more() {
            self.stream = Some(stream);
        }
        Ok(page)
    }

    /// Release the current passage position and any derived labels and indexes.
    pub fn cancel_chunk_pages(&mut self) {
        self.stream = None;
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
        let workbook = &self.workbook;
        limits.check_processing_time(started)?;
        let sheets = match selection.sheet_index {
            Some(index) => std::slice::from_ref(
                workbook
                    .sheets
                    .get(index)
                    .ok_or(ProjectionError::SheetIndex(index))?,
            ),
            None if selection.start_row.is_some() || selection.end_row.is_some() => {
                return Err(ProjectionError::MissingSheet);
            }
            None => &workbook.sheets,
        };
        let start = selection.start_row.unwrap_or(1);
        let end = selection.end_row.unwrap_or(MAX_ROWS);
        if start == 0 || start > end || end > MAX_ROWS {
            return Err(ProjectionError::RowBounds);
        }
        let view = WorkbookView {
            workbook,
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
    workbook: &'a Workbook,
    sheets: &'a [Sheet],
    start: u32,
    end: u32,
    columns: Option<RangeInclusive<u32>>,
    mode: ProjectionMode,
}

impl Serialize for WorkbookView<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let workbook = self.workbook;
        let metadata = self.mode.includes_metadata();
        let core_properties = workbook.core_properties.as_ref().filter(|_| metadata);
        let mut output = serializer
            .serialize_struct("Spreadsheet", 10 + usize::from(core_properties.is_some()))?;
        output.serialize_field("schema_version", &1)?;
        output.serialize_field("file_hash", &workbook.source.sha256)?;
        output.serialize_field("format", &workbook.format)?;
        output.serialize_field("date_system", &workbook.date_system)?;
        output.serialize_field("extraction_status", &workbook.extraction_status)?;
        output.serialize_field("sheet_count", &workbook.sheets.len())?;
        if let Some(properties) = core_properties {
            output.serialize_field("core_properties", properties)?;
        }
        output.serialize_field(
            "number_formats",
            &Items(
                when(metadata, &workbook.styles.number_formats)
                    .iter()
                    .map(|format| NumberFormatView {
                        id: format.id,
                        code: format
                            .decoded_code
                            .as_deref()
                            .unwrap_or(&format.format_code),
                    }),
            ),
        )?;
        output.serialize_field(
            "diagnostics",
            &Items(
                when(metadata, &workbook.diagnostics)
                    .iter()
                    .map(DiagnosticView::from),
            ),
        )?;
        output.serialize_field(
            "coverage",
            &Items(when(metadata, &workbook.coverage).iter().filter(|scope| {
                matches!(
                    scope.status,
                    CoverageStatus::PresentButUnsupported | CoverageStatus::Unverified
                )
            })),
        )?;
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

#[derive(Serialize)]
struct NumberFormatView<'a> {
    id: u32,
    code: &'a str,
}

struct SheetView<'a> {
    sheet: &'a Sheet,
    scope: &'a WorkbookView<'a>,
}

impl Serialize for SheetView<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let sheet = self.sheet;
        let scope = self.scope;
        let metadata = scope.mode.includes_metadata();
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
                when(scope.mode.includes_cells(), cells)
                    .iter()
                    .filter(|cell| {
                        scope
                            .columns
                            .as_ref()
                            .is_none_or(|columns| columns.contains(&cell.address.column()))
                    })
                    .filter(has_saved_content)
                    .map(|cell| CellView(cell, scope.workbook)),
            ),
        )?;
        output.serialize_field(
            "merges",
            &Items(
                when(metadata, &sheet.merges)
                    .iter()
                    .filter(|merge| intersects(merge.range))
                    .map(|merge| merge.range),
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
                when(metadata, cells)
                    .iter()
                    .flat_map(|cell| {
                        cell.comments
                            .iter()
                            .map(move |comment| CommentView::new(cell.address, comment))
                    })
                    .chain(
                        when(metadata, &sheet.unattached_comments)
                            .iter()
                            .filter(|entry| in_rows(entry.address))
                            .map(|entry| CommentView::new(entry.address, &entry.comment)),
                    ),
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

fn cells_between(cells: &[Cell], start: (u32, u32), end: (u32, u32)) -> &[Cell] {
    let position = |cell: &Cell| (cell.address.row(), cell.address.column());
    let first = cells.partition_point(|cell| position(cell) < start);
    let last = cells.partition_point(|cell| position(cell) <= end);
    &cells[first..last]
}

fn has_saved_content(cell: &&Cell) -> bool {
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

struct CellView<'a>(&'a Cell, &'a Workbook);

impl Serialize for CellView<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self(cell, workbook) = *self;
        let display = saved_cell_text(cell, workbook);
        let (value, raw) = saved_scalar(cell);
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
        let style = match kind {
            Some(CellKind::Number) => cell.style.as_ref(),
            _ => None,
        };
        let number_format_id = style
            .and_then(|style| style.number_format_id)
            .filter(|id| *id != 0);
        let effective_number_format_id = style
            .and_then(|style| style.effective_number_format.as_deref())
            .map(|format| format.number_format_id)
            .filter(|id| *id != number_format_id.unwrap_or(0));
        let formula = cell
            .formula
            .as_ref()
            .filter(|_| display.as_deref().is_none_or(str::is_empty))
            .map(|formula| formula.text.as_str());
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
