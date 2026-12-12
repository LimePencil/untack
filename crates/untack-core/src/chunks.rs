//! Citable JSON Lines and pages for indexing saved cell values, annotations and picture metadata.

mod annotations;
mod context;
mod output;
mod stream;
mod values;

use crate::{
    address::{CellAddress, CellRange},
    annotations::{AnnotationSelection, Hidden},
    extract::ExtractOptions,
    limits::{LimitError, Limits},
    model::{ExtractionStatus, FileHash, Sheet, SheetVisibility, Workbook},
    query::{OrderedCells, ResponseStatus, SheetQueryCache, VisibilityIndex, ordered_sheets},
};
use serde::Serialize;
use std::{num::NonZeroU64, ops::Range};

use output::{Bookmark, EmitError, Output};
pub(crate) use stream::SnapshotStream;
use values::{SavedValue, Span};

/// Enough space for any single Unicode scalar in the decoded `text` field.
pub const MIN_CHUNK_BYTES: u64 = 4;

#[derive(Debug, thiserror::Error)]
pub enum ChunkError {
    #[error("unknown sheet: {0}")]
    UnknownSheet(String),
    #[error("a chunk range requires a sheet")]
    RangeRequiresSheet,
    #[error("chunk bytes must be at least {MIN_CHUNK_BYTES}")]
    ChunkTooSmall,
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error("cannot serialize chunks: {0}")]
    Serialize(#[from] serde_json::Error),
}

impl ChunkError {
    /// Whether the serialized JSON Lines output exceeded its byte limit.
    pub fn is_output_limit(&self) -> bool {
        matches!(self, Self::Limit(error) if error.resource == output::OUTPUT_BYTES)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ChunkPageError {
    #[error(transparent)]
    Chunk(#[from] ChunkError),
    #[error("invalid chunk continuation: {0}")]
    InvalidContinuation(&'static str),
    #[error("input SHA-256 changed; restart without continuation")]
    ChangedInput,
    #[error(
        "chunk selection changed; restore the original selection or restart without continuation"
    )]
    ChangedRequest,
    #[error(transparent)]
    PageSizeLimit(LimitError),
    #[error(transparent)]
    OutputLimit(#[from] LimitError),
    #[error("chunk record index exceeds the maximum continuation index")]
    IndexOverflow,
}

/// Optional additions to the original chunk stream.
#[derive(Clone, Copy, Debug, Default)]
pub struct ChunkOptions {
    pub include_pictures: bool,
    /// Include compact sheet and table context alongside the unmodified text and citations.
    pub with_context: bool,
}

/// Options that determine the records and order of a chunk stream.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ChunkSelection<'a> {
    /// An already resolved stable sheet ID.
    pub sheet_id: Option<&'a str>,
    /// Exact stored cells and intersecting annotation anchors on the selected sheet.
    pub range: Option<CellRange>,
    pub include_hidden: bool,
    /// Maximum decoded UTF-8 bytes of each `text` field.
    pub chunk_bytes: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct ChunkPageRequest<'a> {
    pub page_size: NonZeroU64,
    /// Opaque token from the previous page of the same stream.
    pub continuation: Option<&'a str>,
}

#[derive(Debug)]
pub struct ChunkPage {
    /// The serialized JSON page, including its trailing newline.
    pub bytes: Vec<u8>,
    pub response_status: ResponseStatus,
}

struct ChunkCache<'a, 'w> {
    sheets: SheetAccess<'a, 'w>,
    context: &'a mut Option<CachedContext>,
}

enum SheetAccess<'a, 'w> {
    Once,
    Pager(&'a mut SheetQueryCache<'w>),
    Snapshot(&'a mut Option<(usize, VisibilityIndex)>),
}

struct CachedContext {
    sheet_address: usize,
    range: Option<CellRange>,
    include_hidden: bool,
    hints: context::SheetContext,
}

impl CachedContext {
    fn for_sheet<'a>(
        slot: &'a mut Option<Self>,
        workbook: &Workbook,
        sheet: &Sheet,
        selection: &AnnotationSelection<'_>,
        stored: &OrderedCells<'_>,
    ) -> &'a context::SheetContext {
        let identity = std::ptr::from_ref(sheet).addr();
        if let Some(previous) = slot
            && (previous.sheet_address != identity
                || previous.range != selection.range
                || previous.include_hidden != selection.include_hidden)
        {
            *slot = None;
        }
        &slot
            .get_or_insert_with(|| Self {
                sheet_address: identity,
                range: selection.range,
                include_hidden: selection.include_hidden,
                hints: context::SheetContext::new(workbook, sheet, selection, stored),
            })
            .hints
    }
}

/// Page an immutable workbook, reusing sheet indexes, table hints and a verified position.
pub struct ChunkPager<'w> {
    workbook: &'w Workbook,
    sheets: Option<SheetQueryCache<'w>>,
    context: Option<CachedContext>,
    bookmark: Option<Bookmark>,
    include_charts: bool,
}

impl<'w> ChunkPager<'w> {
    /// Start with no saved boundary.
    pub fn new(workbook: &'w Workbook) -> Self {
        Self::new_with_options(workbook, ExtractOptions::default())
    }

    /// Bind continuations to the chart option used to extract the workbook.
    pub fn new_with_options(workbook: &'w Workbook, options: ExtractOptions) -> Self {
        Self {
            workbook,
            sheets: Some(SheetQueryCache::default()),
            context: None,
            bookmark: None,
            include_charts: options.include_charts,
        }
    }

    fn uncached(workbook: &'w Workbook) -> Self {
        Self {
            workbook,
            sheets: None,
            context: None,
            bookmark: None,
            include_charts: false,
        }
    }

    /// Return the same page as [`page_json`] and retain a position for its continuation.
    pub fn page(
        &mut self,
        selection: ChunkSelection<'_>,
        request: ChunkPageRequest<'_>,
        limits: &Limits,
    ) -> Result<ChunkPage, ChunkPageError> {
        self.page_with_options(selection, request, limits, ChunkOptions::default())
    }

    /// Return the same page as [`page_json_with_pictures`] and remember record boundaries.
    pub fn page_with_pictures(
        &mut self,
        selection: ChunkSelection<'_>,
        request: ChunkPageRequest<'_>,
        limits: &Limits,
    ) -> Result<ChunkPage, ChunkPageError> {
        self.page_with_options(
            selection,
            request,
            limits,
            ChunkOptions {
                include_pictures: true,
                ..ChunkOptions::default()
            },
        )
    }

    /// Return a page with the specified optional fields and records.
    pub fn page_with_options(
        &mut self,
        selection: ChunkSelection<'_>,
        request: ChunkPageRequest<'_>,
        limits: &Limits,
        options: ChunkOptions,
    ) -> Result<ChunkPage, ChunkPageError> {
        Limits::check(
            "chunk page size",
            request.page_size.get(),
            limits.max_response_items,
        )
        .map_err(ChunkPageError::PageSizeLimit)?;
        let mut output = Output::for_page(
            self.workbook,
            selection,
            request,
            limits,
            options,
            self.include_charts,
        )?;
        validate_selection(self.workbook, selection)?;
        let resume = output.resume_at(self.bookmark.as_ref());
        let result = emit(
            self.workbook,
            selection,
            resume,
            &mut output,
            options,
            &mut ChunkCache {
                sheets: self
                    .sheets
                    .as_mut()
                    .map_or(SheetAccess::Once, SheetAccess::Pager),
                context: &mut self.context,
            },
        );
        let (page, bookmark) = output.finish_page(result)?;
        self.bookmark = bookmark;
        Ok(page)
    }
}

#[derive(Clone, Copy)]
struct SheetStart {
    sheet_index: usize,
    section: SheetSection,
}

#[derive(Clone, Copy)]
enum SheetSection {
    Values(Option<ValueStart>),
    Annotations(annotations::Start),
}

#[derive(Clone, Copy)]
struct ValueStart {
    index: usize,
    row: u32,
    label_index: Option<usize>,
    byte: usize,
}

/// Index stored cells in row and column order, then comments and drawing paragraphs on each sheet.
///
/// `sheet_id` is an already resolved stable ID. `range` selects exact stored cells
/// and intersecting annotation anchors. Unanchored annotations require a whole-sheet selection.
/// `chunk_bytes` counts decoded UTF-8 bytes of each `text` field.
/// `limits.max_output_bytes` counts the entire serialized stream, including newlines.
/// An error yields no stream.
pub fn jsonl(
    workbook: &Workbook,
    sheet_id: Option<&str>,
    range: Option<CellRange>,
    include_hidden: bool,
    chunk_bytes: u64,
    limits: &Limits,
) -> Result<Vec<u8>, ChunkError> {
    jsonl_with_options(
        workbook,
        ChunkSelection {
            sheet_id,
            range,
            include_hidden,
            chunk_bytes,
        },
        limits,
        ChunkOptions::default(),
    )
}

/// Like [`jsonl`], with saved picture names and alternative text after each sheet's annotations.
///
/// Picture citations identify the saved field, picture ID, drawing part and anchor when available.
/// Each field is emitted separately, with identical names and descriptions emitted once.
pub fn jsonl_with_pictures(
    workbook: &Workbook,
    sheet_id: Option<&str>,
    range: Option<CellRange>,
    include_hidden: bool,
    chunk_bytes: u64,
    limits: &Limits,
) -> Result<Vec<u8>, ChunkError> {
    jsonl_with_options(
        workbook,
        ChunkSelection {
            sheet_id,
            range,
            include_hidden,
            chunk_bytes,
        },
        limits,
        ChunkOptions {
            include_pictures: true,
            ..ChunkOptions::default()
        },
    )
}

/// Serialize JSON Lines with the specified optional fields and records.
pub fn jsonl_with_options(
    workbook: &Workbook,
    selection: ChunkSelection<'_>,
    limits: &Limits,
    options: ChunkOptions,
) -> Result<Vec<u8>, ChunkError> {
    validate_selection(workbook, selection)?;
    let mut output = Output::new(limits);
    emit(
        workbook,
        selection,
        None,
        &mut output,
        options,
        &mut ChunkCache {
            sheets: SheetAccess::Once,
            context: &mut None,
        },
    )
    .map_err(EmitError::into_chunk_error)?;
    Ok(output.into_bytes())
}

/// Return a page of the same records as [`jsonl`], starting at the continuation if supplied.
///
/// Both the record count and the full serialized page (including its trailing newline) are bounded.
/// Each call replays the selection against the same immutable workbook. The page size and output
/// byte limit may change between calls. An error yields no page.
pub fn page_json(
    workbook: &Workbook,
    selection: ChunkSelection<'_>,
    request: ChunkPageRequest<'_>,
    limits: &Limits,
) -> Result<ChunkPage, ChunkPageError> {
    ChunkPager::uncached(workbook).page(selection, request, limits)
}

/// Like [`page_json`], for the stream from [`jsonl_with_pictures`].
pub fn page_json_with_pictures(
    workbook: &Workbook,
    selection: ChunkSelection<'_>,
    request: ChunkPageRequest<'_>,
    limits: &Limits,
) -> Result<ChunkPage, ChunkPageError> {
    ChunkPager::uncached(workbook).page_with_pictures(selection, request, limits)
}

fn validate_selection(
    workbook: &Workbook,
    selection: ChunkSelection<'_>,
) -> Result<(), ChunkError> {
    if selection.chunk_bytes < MIN_CHUNK_BYTES {
        return Err(ChunkError::ChunkTooSmall);
    }
    if selection.range.is_some() && selection.sheet_id.is_none() {
        return Err(ChunkError::RangeRequiresSheet);
    }
    if let Some(id) = selection.sheet_id
        && workbook.sheet_by_id(id).is_none()
    {
        return Err(ChunkError::UnknownSheet(id.into()));
    }

    Ok(())
}

fn emit<'w>(
    workbook: &'w Workbook,
    selection: ChunkSelection<'_>,
    resume: Option<SheetStart>,
    output: &mut Output<'_>,
    options: ChunkOptions,
    cache: &mut ChunkCache<'_, 'w>,
) -> Result<(), EmitError> {
    for (sheet_index, sheet) in ordered_sheets(workbook)
        .into_iter()
        .filter(|sheet| selection.sheet_id.is_none_or(|id| id == sheet.id))
        .filter(|sheet| selection.include_hidden || sheet.visibility == SheetVisibility::Visible)
        .enumerate()
        .skip(resume.map_or(0, |start| start.sheet_index))
    {
        output.check_time()?;
        let start = resume
            .filter(|start| start.sheet_index == sheet_index)
            .unwrap_or(SheetStart {
                sheet_index,
                section: SheetSection::Values(None),
            });
        write_sheet(workbook, sheet, selection, start, output, options, cache)?;
    }
    output.check_time()?;
    Ok(())
}

fn write_sheet<'w>(
    workbook: &'w Workbook,
    sheet: &'w Sheet,
    selection: ChunkSelection<'_>,
    start: SheetStart,
    output: &mut Output<'_>,
    options: ChunkOptions,
    cache: &mut ChunkCache<'_, 'w>,
) -> Result<(), EmitError> {
    let ChunkSelection {
        range,
        include_hidden,
        chunk_bytes,
        ..
    } = selection;
    let chunk_bytes = usize::try_from(chunk_bytes).unwrap_or(usize::MAX);
    let uncached_cells;
    let uncached_visibility;
    let (stored, visibility) = match &mut cache.sheets {
        SheetAccess::Pager(cache) => {
            cache.ordered_with_visibility(sheet, || output.check_time())?
        }
        SheetAccess::Once => {
            uncached_visibility = VisibilityIndex::from_sheet(sheet, || output.check_time())?;
            uncached_cells = OrderedCells::new(&sheet.cells);
            (&uncached_cells, &uncached_visibility)
        }
        SheetAccess::Snapshot(slot) => {
            let visibility = match slot {
                Some((index, visibility)) if *index == start.sheet_index => &*visibility,
                other => {
                    let visibility = VisibilityIndex::from_sheet(sheet, || output.check_time())?;
                    &other.insert((start.sheet_index, visibility)).1
                }
            };
            // Compact snapshots guarantee row order for binary-search range reads.
            uncached_cells = OrderedCells::Stored(&sheet.cells);
            (&uncached_cells, visibility)
        }
    };
    let selection = AnnotationSelection {
        visibility,
        range,
        include_hidden,
    };
    let annotation_rows = range.map(|bounds| bounds.start().row()..=bounds.end().row());
    let source = SheetSource::new(workbook, sheet, options.with_context);
    if let SheetSection::Values(resume) = start.section {
        let context = options
            .with_context
            .then(|| CachedContext::for_sheet(cache.context, workbook, sheet, &selection, stored));
        output.check_time()?;
        let mut chunk = SheetChunks {
            context,
            source,
            sheet_index: start.sheet_index,
            chunk_bytes,
            text: String::new(),
            cells: Vec::new(),
            text_len: 0,
            last_address: None,
            output,
        };
        let cells = || stored.iter(annotation_rows.clone());
        let resumed_label = resume
            .and_then(|position| position.label_index)
            .and_then(|index| {
                let cell = cells().nth(index)?;
                SavedValue::new(index, cell, selection.cell(cell.address)?, workbook)
            });
        let mut row = Vec::new();
        let mut row_number = None;
        for (index, cell) in cells()
            .enumerate()
            .skip(resume.map_or(0, |position| position.index))
        {
            chunk.output.check_time()?;
            let Some(hidden) = selection.cell(cell.address) else {
                continue;
            };
            if let Some(position) = resume.filter(|position| position.row == cell.address.row()) {
                if let Some(value) = SavedValue::new(index, cell, hidden, workbook) {
                    let byte = if index == position.index {
                        position.byte
                    } else {
                        0
                    };
                    chunk.write_value(&value, resumed_label.as_ref(), byte)?;
                }
                continue;
            }
            if row_number != Some(cell.address.row()) {
                chunk.write_row(&row)?;
                row.clear();
                row_number = Some(cell.address.row());
            }
            if let Some(value) = SavedValue::new(index, cell, hidden, workbook) {
                row.push(value);
            }
        }
        chunk.write_row(&row)?;
        chunk.flush()?;
    }
    annotations::Writer {
        source,
        start,
        chunk_bytes,
        output,
    }
    .write(
        sheet,
        stored.iter(annotation_rows),
        &selection,
        options.include_pictures,
    )
}

#[derive(Serialize)]
struct Fragment {
    start_byte: usize,
    end_byte: usize,
    total_bytes: usize,
}

impl Fragment {
    fn new(window: Range<usize>, total_bytes: usize) -> Option<Self> {
        (window.len() != total_bytes).then_some(Self {
            start_byte: window.start,
            end_byte: window.end,
            total_bytes,
        })
    }
}

fn fragment_end(text: &str, start: usize, max_bytes: usize) -> usize {
    start + text[start..].floor_char_boundary(max_bytes)
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Clone, Copy, Serialize)]
struct SheetSource<'a> {
    #[serde(skip)]
    with_context: bool,
    #[serde(skip)]
    format: crate::model::DetectedFormat,
    schema_version: u32,
    file_hash: &'a FileHash,
    sheet_id: &'a str,
    sheet_name: &'a str,
    sheet_visibility: SheetVisibility,
    extraction_status: ExtractionStatus,
}

impl<'a> SheetSource<'a> {
    fn new(workbook: &'a Workbook, sheet: &'a Sheet, with_context: bool) -> Self {
        Self {
            with_context,
            format: workbook.format,
            schema_version: 1,
            file_hash: &workbook.source.sha256,
            sheet_id: &sheet.id,
            sheet_name: &sheet.name,
            sheet_visibility: sheet.visibility,
            extraction_status: workbook.extraction_status,
        }
    }
}

#[derive(Serialize)]
struct Record<'a> {
    #[serde(flatten)]
    source: SheetSource<'a>,
    text: &'a str,
    cells: &'a [Span<'a>],
    #[serde(skip_serializing_if = "Option::is_none")]
    context_text: Option<String>,
}

struct SheetChunks<'a, 'o, 'l> {
    source: SheetSource<'a>,
    sheet_index: usize,
    chunk_bytes: usize,
    text: String,
    cells: Vec<Span<'a>>,
    context: Option<&'o context::SheetContext>,
    text_len: usize,
    last_address: Option<CellAddress>,
    output: &'o mut Output<'l>,
}

impl<'a> SheetChunks<'a, '_, '_> {
    fn write_row(&mut self, row: &[SavedValue<'a>]) -> Result<(), EmitError> {
        let Some(first) = row.first() else {
            return Ok(());
        };
        let row_bytes = row
            .iter()
            .map(|value| value.text.len())
            .fold(row.len() - 1, usize::saturating_add);
        if row_bytes > self.remaining(first.address) {
            self.flush()?;
        }
        let label = first.is_label(self.chunk_bytes / 4).then_some(first);
        for value in row {
            self.write_value(value, label, 0)?;
        }
        Ok(())
    }

    fn write_value(
        &mut self,
        value: &SavedValue<'a>,
        label: Option<&SavedValue<'a>>,
        mut start: usize,
    ) -> Result<(), EmitError> {
        let minimum = if value.text.len() <= self.chunk_bytes {
            value.text.len()
        } else {
            value.text.chars().next().map_or(0, char::len_utf8)
        };
        if minimum > self.remaining(value.address) {
            self.flush()?;
        }
        loop {
            self.output.check_time()?;
            let rest = &value.text[start..];
            if self.last_address.is_none() {
                self.output.mark_start(SheetStart {
                    sheet_index: self.sheet_index,
                    section: SheetSection::Values(Some(ValueStart {
                        index: value.index,
                        row: value.address.row(),
                        label_index: label.map(|value| value.index),
                        byte: start,
                    })),
                });
            }
            if self.last_address.is_none()
                && let Some(label) = label
                && label.index != value.index
            {
                let available = self.chunk_bytes - label.text.len() - 1;
                if rest.len() <= available || rest.len() > self.chunk_bytes && available >= 4 {
                    self.push(label, 0..label.text.len(), true)?;
                }
            }
            let end = fragment_end(&value.text, start, self.remaining(value.address));
            self.push(value, start..end, false)?;
            if end == value.text.len() {
                return Ok(());
            }
            self.flush()?;
            start = end;
        }
    }

    fn separator(&self, address: CellAddress) -> &'static str {
        match self.last_address {
            None => "",
            Some(previous) if previous.row() == address.row() => "\t",
            Some(_) => "\n",
        }
    }

    fn remaining(&self, address: CellAddress) -> usize {
        self.chunk_bytes
            .saturating_sub(self.text_len.saturating_add(self.separator(address).len()))
    }

    fn push(
        &mut self,
        value: &SavedValue<'a>,
        window: Range<usize>,
        context: bool,
    ) -> Result<(), EmitError> {
        if self.last_address.is_none() {
            self.output.begin_record()?;
        }
        let separator = self.separator(value.address);
        let start = self.text_len + separator.len();
        let end = start + window.len();
        if !self.output.skipping() {
            const MIN_SERIALIZED_SPAN_BYTES: usize = 32;
            self.output.check_record_bytes(end.saturating_add(
                (self.cells.len() + 1).saturating_mul(MIN_SERIALIZED_SPAN_BYTES),
            ))?;
            self.text.push_str(separator);
            self.text.push_str(&value.text[window.clone()]);
            self.cells.push(value.span(start, window, context));
        }
        self.text_len = end;
        self.last_address = Some(value.address);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), EmitError> {
        if self.last_address.is_none() {
            return Ok(());
        }
        self.output.line(&Record {
            source: self.source,
            text: &self.text,
            cells: &self.cells,
            context_text: self
                .context
                .filter(|_| !self.cells.is_empty())
                .map(|ctx| ctx.render(self.source, &self.cells, &self.text)),
        })?;
        self.text.clear();
        self.cells.clear();
        self.text_len = 0;
        self.last_address = None;
        Ok(())
    }
}
