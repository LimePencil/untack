//! Content-only Markdown for retrieval and agent reading. Evidence APIs remain separate.
mod merges;

use crate::{
    address::{CellAddress, CellRange, MAX_COLUMNS},
    date_display::cell_date_or_time,
    limits::{LimitError, Limits},
    model::{
        Cell, CellFormat, CellStorageType, CellStyle, CellValue, Comment, DateSystem, ImageFormat,
        ImageSource, RawValue, Sheet, SheetImage, SheetVisibility, ThreadedComment, Workbook,
    },
    query::VisibilityIndex,
    tables::{MAX_HTML_COLUMN_SPAN, MAX_HTML_ROW_SPAN},
};
use merges::MergeIndex;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    time::Instant,
};

const OUTPUT_BYTES: &str = "export output bytes";

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error("unknown sheet: {0}")]
    UnknownSheet(String),
    #[error("overlapping merged cells in sheet {0}")]
    OverlappingMerges(String),
}

impl ExportError {
    /// Whether the rendered Markdown exceeded the configured output byte limit.
    pub fn is_output_limit(&self) -> bool {
        matches!(self, Self::Limit(error) if error.resource == OUTPUT_BYTES)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum VisibleExportError {
    #[error("selected sheet is hidden. Remove --exclude-hidden to export it")]
    HiddenSheet,
    #[error(transparent)]
    Export(#[from] ExportError),
}

/// Errors from recovery-mode Markdown rendering.
#[derive(Debug, thiserror::Error)]
pub enum MarkdownRecoveryError {
    #[error(transparent)]
    Export(#[from] ExportError),
    #[error("no readable sheet is available for Markdown export")]
    NoReadableSheets,
    #[error("selected sheet is hidden. Remove --exclude-hidden to export it")]
    HiddenSheet,
}

struct Budget<'a> {
    limits: &'a Limits,
    start: Instant,
}
impl Budget<'_> {
    fn time(&self) -> Result<(), ExportError> {
        Limits::check(
            "export processing milliseconds",
            if self.limits.max_processing_millis == 0 {
                1
            } else {
                self.start.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
            },
            self.limits.max_processing_millis,
        )?;
        Ok(())
    }
    fn bytes(&self, count: usize) -> Result<(), ExportError> {
        Limits::check(OUTPUT_BYTES, count as u64, self.limits.max_output_bytes)?;
        Ok(())
    }
    fn push(&self, output: &mut String, text: &str) -> Result<(), ExportError> {
        self.bytes(output.len().saturating_add(text.len()))?;
        output.push_str(text);
        Ok(())
    }

    fn push_literal(&self, output: &mut String, text: &str) -> Result<(), ExportError> {
        if output.len().saturating_add(text.len()) as u64 > self.limits.max_output_bytes {
            // Preserve the per-character writer's limit diagnostic: report the
            // first complete UTF-8 character that would exceed the byte limit.
            let remaining = self
                .limits
                .max_output_bytes
                .saturating_sub(output.len() as u64);
            for (index, ch) in text.char_indices() {
                let end = index + ch.len_utf8();
                if end as u64 > remaining {
                    self.bytes(output.len().saturating_add(end))?;
                }
            }
        }
        self.push(output, text)
    }
}

/// Export every selected sheet in workbook order, including hidden content.
/// Only saved formula results are used. Missing results and empty scalars with
/// no typed value are shown as unavailable.
/// Empty source rows can separate blocks with different retained columns.
/// Empty axes are removed within each block. Only row groups requiring spans use HTML;
/// isolated full-width merged rows become paragraphs.
/// This is a content projection, not a canonical workbook serialization.
pub fn markdown(
    workbook: &Workbook,
    sheet_id: Option<&str>,
    limits: &Limits,
) -> Result<String, ExportError> {
    let (document, _) = render_markdown(workbook, sheet_id, limits, true, false)?;
    Ok(document)
}

/// Export Markdown from visible sheets and cells using the saved visibility settings.
/// Cell annotations stay at their saved anchor. Unanchored content and visible
/// drawings or pictures with at least one visible anchor coordinate are retained.
pub fn markdown_visible(
    workbook: &Workbook,
    sheet_id: Option<&str>,
    limits: &Limits,
) -> Result<String, VisibleExportError> {
    if selected_sheet_hidden(workbook, sheet_id) {
        return Err(VisibleExportError::HiddenSheet);
    }
    let (document, _) = render_markdown(workbook, sheet_id, limits, false, false)?;
    Ok(document)
}

/// Render Markdown with a diagnostic beneath each unavailable sheet's heading.
/// The workbook must contain at least one readable sheet.
pub fn markdown_with_sheet_diagnostics(
    workbook: &Workbook,
    sheet_id: Option<&str>,
    limits: &Limits,
) -> Result<String, MarkdownRecoveryError> {
    render_recovered_markdown(workbook, sheet_id, limits, true)
}

/// Render readable visible content and mark unavailable visible sheets.
pub fn markdown_visible_with_sheet_diagnostics(
    workbook: &Workbook,
    sheet_id: Option<&str>,
    limits: &Limits,
) -> Result<String, MarkdownRecoveryError> {
    if selected_sheet_hidden(workbook, sheet_id) {
        return Err(MarkdownRecoveryError::HiddenSheet);
    }
    render_recovered_markdown(workbook, sheet_id, limits, false)
}

fn selected_sheet_hidden(workbook: &Workbook, sheet_id: Option<&str>) -> bool {
    sheet_id
        .and_then(|id| workbook.sheet_by_id(id))
        .is_some_and(|sheet| sheet.visibility != SheetVisibility::Visible)
}

fn render_recovered_markdown(
    workbook: &Workbook,
    sheet_id: Option<&str>,
    limits: &Limits,
    include_hidden: bool,
) -> Result<String, MarkdownRecoveryError> {
    let (document, has_readable_sheet) =
        render_markdown(workbook, sheet_id, limits, include_hidden, true)?;
    if !has_readable_sheet {
        return Err(MarkdownRecoveryError::NoReadableSheets);
    }
    Ok(document)
}

fn render_markdown(
    workbook: &Workbook,
    sheet_id: Option<&str>,
    limits: &Limits,
    include_hidden: bool,
    report_unavailable: bool,
) -> Result<(String, bool), ExportError> {
    let budget = Budget {
        limits,
        start: Instant::now(),
    };
    if let Some(id) = sheet_id {
        if workbook.sheet_by_id(id).is_none() {
            return Err(ExportError::UnknownSheet(id.into()));
        }
    }
    let mut output = String::new();
    let mut has_readable_sheet = false;
    for sheet in &workbook.sheets {
        budget.time()?;
        let unavailable = if report_unavailable {
            let code = unavailable_sheet_code(sheet, &budget)?;
            has_readable_sheet |= code.is_none();
            code
        } else {
            None
        };
        if sheet_id.is_some_and(|id| id != sheet.id)
            || (!include_hidden && sheet.visibility != SheetVisibility::Visible)
        {
            continue;
        }
        let visibility = (!include_hidden)
            .then(|| VisibilityIndex::from_sheet(sheet, || budget.time()))
            .transpose()?;
        let attachment_visible = |hidden, anchor: Option<CellRange>| {
            visibility.as_ref().is_none_or(|visibility| {
                hidden != Some(true)
                    && anchor.is_none_or(|range| visibility.range_has_visible_coordinate(range))
            })
        };
        budget.push(&mut output, "## ")?;
        escape(&sheet.name, false, &mut output, &budget)?;
        budget.push(&mut output, "\n\n")?;
        if let Some(code) = unavailable {
            budget.push(&mut output, "> Sheet unavailable (`")?;
            budget.push(&mut output, code)?;
            budget.push(&mut output, "`).\n\n")?;
        }
        render_sheet(sheet, workbook, visibility.as_ref(), &mut output, &budget)?;
        for comment in &sheet.threaded_comments {
            budget.time()?;
            if comment.range.is_none()
                && let Some(detail) = threaded_comment_detail(comment)
            {
                escape_paragraph(&detail, &mut output, &budget)?;
                budget.push(&mut output, "\n\n")?;
            }
        }
        for drawing in &sheet.drawing_text {
            if !include_hidden {
                budget.time()?;
                if !attachment_visible(drawing.hidden, drawing.anchor) {
                    continue;
                }
            }
            for paragraph in &drawing.paragraphs {
                budget.time()?;
                if paragraph.trim().is_empty() {
                    continue;
                }
                escape_paragraph(paragraph, &mut output, &budget)?;
                budget.push(&mut output, "\n\n")?;
            }
        }
        for image in &sheet.images {
            budget.time()?;
            if attachment_visible(image.hidden, image.anchor) {
                render_image(image, &mut output, &budget)?;
            }
        }
    }
    budget.time()?;
    Ok((output, has_readable_sheet))
}

fn unavailable_sheet_code<'a>(
    sheet: &'a Sheet,
    budget: &Budget<'_>,
) -> Result<Option<&'a str>, ExportError> {
    for diagnostic in &sheet.diagnostics {
        budget.time()?;
        let code = diagnostic.code.as_str();
        if matches!(
            code,
            "missing_worksheet_part"
                | "malformed_worksheet_part"
                | "missing_worksheet_binding"
                | "unavailable_chartsheet_part"
                | "unsupported_sheet_type"
        ) {
            return Ok(Some(code));
        }
    }
    Ok(None)
}

/// One placeholder line per picture, such as
/// `[Image image1 at B3:D5, PNG, 640x480 px: Logo: Company logo]`.
fn render_image(
    image: &SheetImage,
    output: &mut String,
    budget: &Budget<'_>,
) -> Result<(), ExportError> {
    let mut details = vec![match image.anchor {
        Some(anchor) => format!("{} at {anchor}", image.id),
        None => image.id.clone(),
    }];
    if image.format != ImageFormat::Unknown {
        details.push(format!("{:?}", image.format).to_uppercase());
    }
    if let (Some(width), Some(height)) = (image.width_px, image.height_px) {
        details.push(format!("{width}x{height} px"));
    }
    if image.hidden == Some(true) {
        details.push("hidden".into());
    }
    if let ImageSource::Linked { target } = &image.source {
        details.push(format!("linked to {target}"));
    }
    let label = [image.name.as_deref(), image.description.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(": ");
    let mut text = details.join(", ");
    if !label.is_empty() {
        text = format!("{text}: {label}");
    }
    let text = text.replace(['\n', '\r'], " ");
    budget.push(output, "[Image ")?;
    escape(&text, false, output, budget)?;
    budget.push(output, "]\n\n")
}

pub(crate) fn saved_scalar(cell: &Cell) -> (Option<&CellValue>, &RawValue) {
    cell.formula.as_ref().map_or(
        (cell.stored.value.as_ref(), &cell.stored.raw_value),
        |formula| (formula.cache.value.as_ref(), &formula.cache.raw),
    )
}

pub(crate) struct SavedValue<'a> {
    pub value: Option<&'a CellValue>,
    pub raw: &'a RawValue,
    pub source_text: Option<&'a str>,
    pub storage_type: CellStorageType,
    pub has_formula: bool,
    pub style: Option<&'a CellStyle>,
}

impl<'a> SavedValue<'a> {
    pub(crate) fn text(
        self,
        system: DateSystem,
        base_formats: &[CellFormat],
    ) -> Option<Cow<'a, str>> {
        let Self {
            value,
            raw,
            source_text,
            storage_type,
            has_formula,
            style,
        } = self;
        if value.is_none()
            && storage_type == CellStorageType::SharedString
            && matches!(raw, RawValue::Text(_))
        {
            return None;
        }
        if has_formula
            && matches!(
                (value, raw),
                (_, RawValue::Missing) | (None, RawValue::Empty)
            )
        {
            return None;
        }
        if let (Some(CellValue::Number(number)), Some(style)) = (value, style) {
            if let Some(date_or_time) = cell_date_or_time(*number, style, system, base_formats) {
                return Some(date_or_time.into());
            }
        }
        Some(match value {
            Some(CellValue::Blank) => "".into(),
            Some(CellValue::String(text) | CellValue::Date(text) | CellValue::Error(text)) => {
                text.as_str().into()
            }
            Some(CellValue::Number(number)) => raw
                .as_text()
                .map(Cow::Borrowed)
                .unwrap_or_else(|| number.to_string().into()),
            Some(CellValue::Boolean(true)) => "true".into(),
            Some(CellValue::Boolean(false)) => "false".into(),
            Some(CellValue::Unsupported {
                raw: Some(text), ..
            }) => text.as_str().into(),
            _ => raw.as_text().or(source_text).unwrap_or_default().into(),
        })
    }
}

fn cell_text(cell: &Cell, workbook: &Workbook) -> String {
    let (value, raw) = saved_scalar(cell);
    SavedValue {
        value,
        raw,
        source_text: cell.stored.source_text.as_deref(),
        storage_type: cell.stored.storage_type,
        has_formula: cell.formula.is_some(),
        style: cell.style.as_ref(),
    }
    .text(workbook.date_system, &workbook.styles.cell_style_formats)
    .map(Cow::into_owned)
    .unwrap_or_else(|| "[Result unavailable]".into())
}

fn append_detail(text: &mut String, detail: &str) {
    if detail.trim().is_empty() {
        return;
    }
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(detail);
}

fn append_comment(text: &mut String, comment: &Comment) {
    let detail = match comment
        .author
        .as_deref()
        .filter(|author| !author.is_empty())
    {
        Some(author) => format!("Comment ({author}): {}", comment.text),
        None => format!("Comment: {}", comment.text),
    };
    append_detail(text, &detail);
}

fn threaded_comment_detail(comment: &ThreadedComment) -> Option<String> {
    comment
        .text
        .as_deref()
        .filter(|text| !text.trim().is_empty())
        .map(|text| format!("Comment: {text}"))
}

fn render_sheet(
    sheet: &Sheet,
    workbook: &Workbook,
    visibility: Option<&VisibilityIndex>,
    output: &mut String,
    budget: &Budget<'_>,
) -> Result<(), ExportError> {
    let cell_visible = |address| visibility.is_none_or(|index| index.address_visible(address));
    let mut values = BTreeMap::<CellAddress, String>::new();
    let mut text_bytes = 0usize;
    for cell in &sheet.cells {
        budget.time()?;
        if !cell_visible(cell.address) {
            continue;
        }
        let mut text = cell_text(cell, workbook);
        for comment in &cell.comments {
            append_comment(&mut text, comment);
        }
        if text.trim().is_empty() {
            continue;
        }
        text_bytes = text_bytes.saturating_add(text.len());
        budget.bytes(text_bytes)?;
        values.insert(cell.address, text);
    }
    for item in &sheet.unattached_comments {
        budget.time()?;
        if !cell_visible(item.address) {
            continue;
        }
        let text = values.entry(item.address).or_default();
        let before = text.len();
        append_comment(text, &item.comment);
        text_bytes = text_bytes.saturating_add(text.len() - before);
        budget.bytes(text_bytes)?;
    }
    for comment in &sheet.threaded_comments {
        budget.time()?;
        if let Some(range) = comment.range
            && cell_visible(range.start())
            && let Some(detail) = threaded_comment_detail(comment)
        {
            let text = values.entry(range.start()).or_default();
            let before = text.len();
            append_detail(text, &detail);
            text_bytes = text_bytes.saturating_add(text.len() - before);
            budget.bytes(text_bytes)?;
        }
    }
    let mut link_details = BTreeMap::<CellAddress, BTreeSet<&str>>::new();
    for link in &sheet.hyperlinks {
        budget.time()?;
        let anchor = link.range.start();
        if !cell_visible(anchor) {
            continue;
        }
        let mut pending = String::new();
        let text = values.get_mut(&anchor).unwrap_or(&mut pending);
        let before = text.len();
        // Compare against the saved value independently of appended comments.
        // Borrow link details across records at this anchor so repeated links
        // neither duplicate text nor clone the growing combined cell string.
        // Most repeated records add nothing. Defer copying/formatting the
        // saved value until a new detail actually needs that comparison.
        let mut saved_value = None;
        let seen = link_details.entry(anchor).or_default();
        for detail in [&link.display, &link.target, &link.location, &link.tooltip]
            .into_iter()
            .flatten()
        {
            if seen.insert(detail.as_str())
                && &text[..before] != detail
                && saved_value
                    .get_or_insert_with(|| sheet.cell(anchor).map(|cell| cell_text(cell, workbook)))
                    .as_deref()
                    != Some(detail.as_str())
            {
                append_detail(text, detail);
            }
        }
        text_bytes = text_bytes.saturating_add(text.len() - before);
        budget.bytes(text_bytes)?;
        if !pending.is_empty() {
            values.insert(anchor, pending);
        }
    }
    if values.is_empty() {
        return Ok(());
    }
    let rows: Vec<_> = values
        .keys()
        .map(|a| a.row())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let columns: Vec<_> = values
        .keys()
        .map(|a| a.column())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut merges = Vec::new();
    for merge in &sheet.merges {
        budget.time()?;
        let top = rows.partition_point(|r| *r < merge.range.start().row());
        let bottom = rows.partition_point(|r| *r <= merge.range.end().row());
        let left = columns.partition_point(|c| *c < merge.range.start().column());
        let right = columns.partition_point(|c| *c <= merge.range.end().column());
        if top == bottom || left == right {
            continue;
        }
        Limits::check(
            "export merged ranges",
            merges.len() as u64 + 1,
            budget.limits.max_metadata_items,
        )?;
        merges.push((top, bottom, left, right));
    }
    let merges = MergeIndex::new(merges, &sheet.name, budget)?;
    // Empty source rows provide presentation breaks, unless a retained merge
    // spans the break. A sweep avoids testing every merge at every row gap.
    let mut blocks = Vec::new();
    let mut first = 0;
    let mut span_end = 0;
    let mut next_merge = 0;
    for row in 1..rows.len() {
        budget.time()?;
        while let Some(&id) = merges.by_top.get(next_merge) {
            budget.time()?;
            if merges.regions[id].0 >= row {
                break;
            }
            span_end = span_end.max(merges.regions[id].1);
            next_merge += 1;
        }
        if rows[row] > rows[row - 1] + 1 && row >= span_end {
            blocks.push(first..row);
            first = row;
        }
    }
    blocks.push(first..rows.len());
    if blocks.len() == 1 {
        return render_block(
            sheet, &values, &rows, &columns, &merges, true, output, budget,
        );
    }
    // Repeatedly spaced rows of the same table need no new empty headers.
    // Only different retained column sets warrant separate projections.
    let mut compacted: Vec<(std::ops::Range<usize>, Vec<u32>)> = Vec::new();
    for block in blocks {
        budget.time()?;
        let block_columns: Vec<_> = values
            .range(row_bounds(&rows[block.clone()]))
            .map(|(address, _)| address.column())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if let Some((previous, previous_columns)) = compacted.last_mut()
            && *previous_columns == block_columns
        {
            previous.end = block.end;
        } else {
            compacted.push((block, block_columns));
        }
    }
    if compacted.len() == 1 {
        return render_block(
            sheet, &values, &rows, &columns, &merges, true, output, budget,
        );
    }
    for (block, block_columns) in compacted {
        budget.time()?;
        let block_rows = &rows[block.clone()];
        let begin = merges
            .by_top
            .partition_point(|&id| merges.regions[id].0 < block.start);
        let end = merges
            .by_top
            .partition_point(|&id| merges.regions[id].0 < block.end);
        let mut regions = Vec::new();
        for &id in &merges.by_top[begin..end] {
            budget.time()?;
            let (top, bottom, left, right) = merges.regions[id];
            let local_left = block_columns.partition_point(|c| *c < columns[left]);
            let local_right = block_columns.partition_point(|c| *c <= columns[right - 1]);
            if local_left < local_right {
                regions.push((
                    top - block.start,
                    bottom - block.start,
                    local_left,
                    local_right,
                ));
            }
        }
        let block_merges = MergeIndex::new(regions, &sheet.name, budget)?;
        render_block(
            sheet,
            &values,
            block_rows,
            &block_columns,
            &block_merges,
            block.start == 0,
            output,
            budget,
        )?;
    }
    Ok(())
}

fn row_bounds(rows: &[u32]) -> std::ops::RangeInclusive<CellAddress> {
    CellAddress::new(rows[0], 1).unwrap()
        ..=CellAddress::new(*rows.last().unwrap(), MAX_COLUMNS).unwrap()
}

#[allow(clippy::too_many_arguments)]
fn render_block(
    sheet: &Sheet,
    values: &BTreeMap<CellAddress, String>,
    rows: &[u32],
    columns: &[u32],
    merges: &MergeIndex,
    first_block: bool,
    output: &mut String,
    budget: &Budget<'_>,
) -> Result<(), ExportError> {
    // A merge may require HTML for a few rows, not the whole sheet. Every
    // row touched by a vertical span stays in one HTML group. Overlap checks
    // above ensure an isolated full-width row cannot intersect another span.
    let mut layouts = vec![RowLayout::Markdown; rows.len()];
    // Fill the union of row intervals once. Filling each tall merge separately
    // would still perform row-count × merge-count work on column-spanning data.
    let mut interval = (0, 0);
    for &id in &merges.by_top {
        budget.time()?;
        let (top, bottom, left, right) = merges.regions[id];
        if bottom - top == 1 && right - left == 1 {
            continue;
        }
        if top > interval.1 {
            layouts[interval.0..interval.1].fill(RowLayout::Html);
            interval = (top, bottom);
        } else {
            interval.1 = interval.1.max(bottom);
        }
    }
    layouts[interval.0..interval.1].fill(RowLayout::Html);
    for &(top, bottom, left, right) in &merges.regions {
        budget.time()?;
        if bottom - top == 1 && left == 0 && right == columns.len() && right - left > 1 {
            layouts[top] = RowLayout::FullWidth;
        }
    }
    let mut merged_text = vec![Vec::new(); merges.regions.len()];
    if !merges.regions.is_empty() {
        let mut sweep = merges.sweep();
        for (address, text) in values.range(row_bounds(rows)) {
            budget.time()?;
            let r = rows.binary_search(&address.row()).unwrap();
            let c = columns.binary_search(&address.column()).unwrap();
            sweep.advance_to(r, budget)?;
            if let Some(id) = sweep.owner(c) {
                merged_text[id].push(text.as_str());
            }
        }
    }
    let mut sweep = merges.sweep();
    let mut start = 0;
    while start < rows.len() {
        budget.time()?;
        if layouts[start] == RowLayout::FullWidth {
            sweep.advance_to(start, budget)?;
            let id = sweep.owner(0).expect("full-width row has a merge");
            // Covered values share one paragraph, so tildes can pair across
            // the generated <br> separators even when each value has only one.
            let protect_tildes = merged_text[id].len() > 1
                && merged_text[id]
                    .iter()
                    .flat_map(|text| text.bytes())
                    .filter(|byte| *byte == b'~')
                    .take(2)
                    .count()
                    == 2;
            for (index, text) in merged_text[id].iter().enumerate() {
                if index != 0 {
                    budget.push(output, "<br>")?;
                }
                escape_paragraph_with_context(text, protect_tildes, output, budget)?;
            }
            budget.push(output, "\n\n")?;
            start += 1;
            continue;
        }
        let end = start
            + layouts[start..]
                .iter()
                .position(|layout| *layout != layouts[start])
                .unwrap_or(rows.len() - start);
        let html = layouts[start] == RowLayout::Html;
        // Only the first sheet row can supply a header. Later groups are
        // continuations; do not promote a text-only data row into a header.
        let has_text_headers = first_block && start == 0 && columns.iter().all(|column| {
            sheet.cell(CellAddress::new(rows[start], *column).unwrap()).is_some_and(|cell| {
                cell.formula.is_none() && matches!(&cell.stored.value, Some(CellValue::String(text)) if !text.trim().is_empty())
            })
        });
        if html {
            budget.push(output, "<table>\n")?;
        }
        // A one-column sheet is prose/list content, not a table with an invented header.
        let prose = !html && columns.len() == 1;
        let mut row_widths = Vec::new();
        if !html && !prose {
            let mut minimum = output.len();
            for (offset, row) in rows[start..end].iter().enumerate() {
                budget.time()?;
                let width = if has_text_headers && offset == 0 {
                    columns.len()
                } else {
                    // GFM pads missing trailing body cells to the header width.
                    // Locate the last value sparsely rather than scanning the
                    // omitted suffix or allocating a row-wide cell collection.
                    let last = values
                        .range(
                            CellAddress::new(*row, 1).unwrap()
                                ..=CellAddress::new(*row, MAX_COLUMNS).unwrap(),
                        )
                        .next_back()
                        .expect("content rows contain a value")
                        .0
                        .column();
                    columns.binary_search(&last).unwrap() + 1
                };
                minimum = minimum.saturating_add(width);
                row_widths.push(width);
            }
            // Count only emitted slots. Original grid width is no longer a
            // lower bound when a body row's empty suffix is implicit.
            budget.bytes(minimum)?;
        }
        if !html && !prose && !has_text_headers {
            // GFM requires a header. Leave it empty rather than assigning header
            // semantics to saved values, formulas, or a partially populated title.
            budget.push(output, "|")?;
            for _ in columns {
                budget.push(output, "|")?;
            }
            budget.push(output, "\n")?;
            render_separator(columns.len(), output, budget)?;
        }
        for (offset, row) in rows[start..end].iter().enumerate() {
            budget.time()?;
            let r = start + offset;
            let row_columns = if !html && !prose {
                row_widths[offset]
            } else {
                columns.len()
            };
            if html {
                budget.push(output, "<tr>")?;
            } else if !prose {
                let first = values.get(&CellAddress::new(*row, columns[0]).unwrap());
                // GFM permits optional boundary pipes. Empty first cells need
                // one; indentation also needs a boundary to prevent code blocks.
                // Control-containing strings are quoted before escaping, so
                // their source indentation will not begin the Markdown line.
                if row_columns == 1
                    || first.is_none_or(|text| {
                        text.is_empty()
                            || (text.starts_with([' ', '\t']) && !has_literal_controls(text))
                    })
                {
                    budget.push(output, "|")?;
                }
            }
            sweep.advance_to(r, budget)?;
            let mut anchors = sweep.starting_at(r).iter().peekable();
            let mut c = 0;
            while c < row_columns {
                if html {
                    if let Some(&&id) = anchors.peek()
                        && merges.regions[id].2 == c
                    {
                        anchors.next();
                        let (top, bottom, left, right) = merges.regions[id];
                        let row_span = bottom - top;
                        let column_span = right - left;
                        Limits::check(
                            "HTML column span",
                            column_span as u64,
                            MAX_HTML_COLUMN_SPAN.into(),
                        )?;
                        Limits::check("HTML row span", row_span as u64, MAX_HTML_ROW_SPAN.into())?;
                        budget.push(output, "<td")?;
                        // Generated decimal spans are safe unquoted HTML values.
                        if row_span > 1 {
                            budget.push(output, &format!(" rowspan={row_span}"))?;
                        }
                        if column_span > 1 {
                            budget.push(output, &format!(" colspan={column_span}"))?;
                        }
                        budget.push(output, ">")?;
                        for (index, text) in merged_text[id].iter().enumerate() {
                            if index != 0 {
                                budget.push(output, "<br>")?;
                            }
                            escape(text, true, output, budget)?;
                        }
                        // The next td/tr or closing table ends this cell.
                        // Omit row end tags together with formatting newlines:
                        // a newline here would become part of the last cell.
                        c = right;
                        continue;
                    }
                    let next_free = sweep.next_uncovered(c);
                    if next_free > c {
                        let next_anchor = anchors
                            .peek()
                            .map_or(columns.len(), |&&id| merges.regions[id].2);
                        c = next_free.min(next_anchor);
                        continue;
                    }
                    budget.push(output, "<td>")?;
                }
                let text = values.get(&CellAddress::new(*row, columns[c]).unwrap());
                if let Some(text) = text {
                    // Pipe delimiters separate cells without added padding.
                    // Preserve any whitespace belonging to the source value.
                    if prose {
                        escape_paragraph(text, output, budget)?;
                    } else {
                        // A pipe before later columns already prevents their
                        // text from starting a Markdown list. Keep the guard
                        // in the first column, which can begin the source line.
                        escape_with_context(text, html, c == 0, false, output, budget)?;
                    }
                }
                if !html && !prose {
                    // GFM's table splitter treats even an escaped terminal
                    // backslash as escaping the following pipe. A space keeps
                    // that delimiter separate from the literal source value.
                    if output.ends_with('\\') {
                        budget.push(output, " ")?;
                    }
                    // An empty last cell still needs both its separator and
                    // boundary. Nonempty final cells need no closing pipe.
                    if c + 1 < row_columns
                        || text.is_none_or(|text| text.trim_matches([' ', '\t']).is_empty())
                    {
                        budget.push(output, "|")?;
                    }
                }
                c += 1;
            }
            // HTML permits an implicit row end before the next tr or the
            // end of the table. Keep row starts, including fully covered rows.
            if !html {
                budget.push(output, if prose { "\n\n" } else { "\n" })?;
            }
            if !html && !prose && has_text_headers && offset == 0 {
                render_separator(columns.len(), output, budget)?;
            }
        }
        if html {
            budget.push(output, "</table>\n\n")?;
        } else if !prose {
            budget.push(output, "\n")?;
        }
        start = end;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowLayout {
    Markdown,
    Html,
    FullWidth,
}

fn render_separator(
    columns: usize,
    output: &mut String,
    budget: &Budget<'_>,
) -> Result<(), ExportError> {
    for column in 0..columns {
        if column != 0 {
            budget.push(output, "|")?;
        }
        // GFM accepts one hyphen per delimiter cell. Keep every column while
        // avoiding redundant bytes and tokens in wide table separators.
        budget.push(output, "-")?;
    }
    budget.push(output, "\n")
}

fn escape_paragraph(
    text: &str,
    output: &mut String,
    budget: &Budget<'_>,
) -> Result<(), ExportError> {
    escape_paragraph_with_context(text, false, output, budget)
}

fn escape_paragraph_with_context(
    text: &str,
    protect_tildes: bool,
    output: &mut String,
    budget: &Budget<'_>,
) -> Result<(), ExportError> {
    // Keep the complete original string inside the JSON spelling used for
    // literal controls; moving indentation outside those quotes changes it.
    if text.starts_with([' ', '\t']) && has_literal_controls(text) {
        return escape_with_context(text, false, true, protect_tildes, output, budget);
    }
    // A leading space/tab entity prevents an indented code block, where the
    // ordinary HTML/Markdown escapes would otherwise become visible text.
    if let Some(rest) = text.strip_prefix(' ') {
        budget.push(output, "&#32;")?;
        return escape_with_context(rest, false, true, protect_tildes, output, budget);
    }
    if let Some(rest) = text.strip_prefix('\t') {
        budget.push(output, "&#9;")?;
        return escape_with_context(rest, false, true, protect_tildes, output, budget);
    }
    // Stars and underscores are already escaped; a bare run of hyphens also
    // needs protection from CommonMark's thematic-break syntax.
    if text.starts_with("--")
        && text.chars().all(|ch| ch == '-' || ch.is_whitespace())
        && text.bytes().filter(|byte| *byte == b'-').count() >= 3
    {
        budget.push(output, "\\")?;
    }
    escape_with_context(text, false, true, protect_tildes, output, budget)
}

fn escape(
    text: &str,
    html: bool,
    output: &mut String,
    budget: &Budget<'_>,
) -> Result<(), ExportError> {
    escape_with_context(text, html, true, false, output, budget)
}

fn escape_with_context(
    text: &str,
    html: bool,
    protect_list_markers: bool,
    protect_tildes: bool,
    output: &mut String,
    budget: &Budget<'_>,
) -> Result<(), ExportError> {
    // Literal control characters cannot survive HTML parsing. Expose their exact
    // spelling instead of emitting references which turn NUL into U+FFFD.
    let quoted;
    let text = if has_literal_controls(text) {
        quoted = serde_json::to_string(text).expect("strings serialize");
        quoted.as_str()
    } else {
        text
    };
    let leading = text.trim_start_matches([' ', '\t']);
    let start = text.len() - leading.len();
    let digits = leading.bytes().take_while(u8::is_ascii_digit).count();
    let ordered_marker = (1..=9).contains(&digits)
        && matches!(leading.as_bytes().get(digits), Some(b'.' | b')'))
        && leading
            .as_bytes()
            .get(digits + 1)
            .is_none_or(u8::is_ascii_whitespace);
    let mut chars = text.char_indices().peekable();
    let mut literal_start = 0;
    let mut url_guard = (0, false);
    // One tilde cannot delimit strikethrough. Scan the suffix only when the
    // first tilde is encountered, keeping ordinary strings on the same path.
    let mut escape_tildes = protect_tildes.then_some(true);
    while let Some((index, ch)) = chars.next() {
        let mut end = index + ch.len_utf8();
        let replacement = match ch {
            '&' if ampersand_needs_escape(&text[end..], html) => "&amp;",
            // Markdown punctuation escapes are shorter than entities. Raw
            // HTML tables still need entities to keep literal markup inert.
            '<' if !html => "\\<",
            '>' if !html => "\\>",
            '<' => "&lt;",
            '>' => "&gt;",
            '\n' | '\r' => {
                if ch == '\r' && chars.peek().is_some_and(|(_, ch)| *ch == '\n') {
                    chars.next();
                    end += 1;
                }
                "<br>"
            }
            // GFM URL autolinks consume backslashes and entities as URL text,
            // bypassing the literal escaping below. When escaping is needed,
            // break the trigger to preserve the saved address as ordinary text.
            ':' if !html
                && text[end..].starts_with("//")
                && url_needs_literal_guard(text, index, &mut url_guard) =>
            {
                "\\:"
            }
            '.' if !html
                && text[..index]
                    .get(index.saturating_sub(3)..)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("www"))
                && url_needs_literal_guard(text, index, &mut url_guard) =>
            {
                "\\."
            }
            '.' | ')'
                if !html && protect_list_markers && ordered_marker && index == start + digits =>
            {
                if ch == '.' {
                    "\\."
                } else {
                    "\\)"
                }
            }
            '-' | '+'
                if !html
                    && protect_list_markers
                    && index == start
                    && chars.peek().is_none_or(|(_, ch)| ch.is_whitespace()) =>
            {
                if ch == '-' {
                    "\\-"
                } else {
                    "\\+"
                }
            }
            // A backslash before ordinary text is already literal. Newlines
            // become <br>, and an ending backslash precedes our own newline,
            // so those still need escaping along with ASCII punctuation.
            '\\' if !html
                && chars.peek().is_some_and(|(_, next)| {
                    !next.is_ascii_punctuation() && !matches!(next, '\n' | '\r')
                }) =>
            {
                continue;
            }
            // A single intraword underscore cannot open or close emphasis.
            // Restrict the shortcut to letters/digits on both sides so runs,
            // punctuation and word-edge delimiters remain protected.
            // After a letter/digit, a hash cannot start a heading or become
            // its optional closing sequence (including in sheet names).
            '_' | '#' if !html && literal_identifier_punctuation(text, index, ch) => {
                continue;
            }
            // Opening brackets are always escaped, so closing brackets cannot
            // close a link/image/reference and need no additional backslash.
            '|' if !html => "\\|",
            '\\' if !html => "\\\\",
            '`' if !html => "\\`",
            '*' if !html => "\\*",
            '_' if !html => "\\_",
            '[' if !html => "\\[",
            '#' if !html => "\\#",
            '~' if !html && *escape_tildes.get_or_insert_with(|| text[end..].contains('~')) => {
                "\\~"
            }
            _ => continue,
        };
        if literal_start < index {
            budget.push_literal(output, &text[literal_start..index])?;
        }
        if let Some(escaped) = replacement.strip_prefix('\\') {
            // These were two separate writes, including at a byte-limit edge.
            budget.push(output, "\\")?;
            budget.push(output, escaped)?;
        } else {
            budget.push(output, replacement)?;
        }
        literal_start = end;
    }
    if literal_start < text.len() {
        budget.push_literal(output, &text[literal_start..])?;
    }
    Ok(())
}

fn has_literal_controls(text: &str) -> bool {
    text.chars()
        .any(|ch| ch < ' ' && !matches!(ch, '\n' | '\r' | '\t'))
}

fn ampersand_needs_escape(rest: &str, html: bool) -> bool {
    let Some(first) = rest.as_bytes().first() else {
        return false;
    };
    // Keep numeric references protected in either context. HTML also accepts
    // some named references without a semicolon, unlike Markdown text.
    if *first == b'#' {
        return true;
    }
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    if html {
        return true;
    }
    // Guard every name-shaped reference, including unknown names. These
    // alphanumeric runs cannot overlap another ampersand's lookahead, so the
    // total scan stays linear without an entity registry or allocation.
    let name_len = rest.bytes().take_while(u8::is_ascii_alphanumeric).count();
    rest.as_bytes().get(name_len) == Some(&b';')
}

fn literal_identifier_punctuation(text: &str, index: usize, ch: char) -> bool {
    text[..index]
        .chars()
        .next_back()
        .is_some_and(char::is_alphanumeric)
        && (ch == '#'
            || text[index + 1..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric))
}

fn url_needs_literal_guard(text: &str, index: usize, cached: &mut (usize, bool)) -> bool {
    // Scan each whitespace-delimited run at most once, including adversarial
    // strings containing many URL triggers. Only ASCII whitespace ends a run;
    // treating additional Unicode spaces as content is conservative for GFM.
    if index >= cached.0 {
        *cached = (index, false);
        for (offset, ch) in text[index..].char_indices() {
            if ch.is_ascii_whitespace() {
                break;
            }
            let position = index + offset;
            cached.0 = position + ch.len_utf8();
            cached.1 |= match ch {
                '_' | '#' => !literal_identifier_punctuation(text, position, ch),
                '\\' | '&' | '<' | '>' | '*' | '[' | '`' | '~' | '|' => true,
                _ => false,
            };
        }
    }
    cached.1
}
