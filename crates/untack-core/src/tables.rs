//! Sparse table discovery and evidence-preserving range rendering.
//!
//! Discovery bounds are tentative. Rendering uses the range supplied by the caller.

use crate::address::{CellAddress, CellRange};
use crate::model::{
    CacheFreshness, Cell, CellValue, CoverageStatus, DateSystem, ExtractionStatus, FileHash,
    Formula, FormulaKind, RawValue, Sheet, SheetVisibility, SourceRef, Workbook,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

mod html;
mod inference;

pub use html::{read_table_html, read_table_html_with_formula_view};
pub use inference::suggest_tables;
pub(crate) use inference::{HeaderLayout, suggest_chunk_tables};

pub(crate) const MAX_HTML_COLUMN_SPAN: u32 = 1000;
pub(crate) const MAX_HTML_ROW_SPAN: u32 = 65_534;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TableOptions {
    /// Stable sheet identifier; None includes all sheets, including hidden ones.
    pub sheet_id: Option<String>,
    pub max_scanned_cells: usize,
    pub max_candidates: usize,
    pub max_label_bytes: usize,
    pub max_output_bytes: usize,
    pub nearby_rows: u32,
}

impl Default for TableOptions {
    fn default() -> Self {
        Self {
            sheet_id: None,
            max_scanned_cells: 100_000,
            max_candidates: 100,
            max_label_bytes: 4096,
            max_output_bytes: 256 * 1024,
            nearby_rows: 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionKind {
    Header,
    RepeatedHeader,
    Title,
    Unit,
    Total,
    Note,
}

/// Literal evidence with an explicitly uncertain semantic role.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub kind: SuggestionKind,
    pub text: String,
    pub sources: Vec<SourceRef>,
    pub uncertainty: Vec<String>,
}

/// Observed merge metadata linked to a suggested header/title, without filling
/// any of the covered cells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergedHeaderRelationship {
    pub range: SourceRef,
    pub anchor: SourceRef,
    pub uncertainty: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableCandidate {
    pub source: SourceRef,
    /// Merge-complete envelope of nonempty saved values, for a bounded first read.
    /// The full source remains authoritative, including empty-cache formulas.
    #[serde(default)]
    pub preview_range: Option<SourceRef>,
    #[serde(default)]
    pub preview_omitted_stored_cells: usize,
    #[serde(default)]
    pub preview_omitted_formulas: usize,
    pub sheet_name: String,
    pub sheet_visibility: SheetVisibility,
    pub uncertainty: Vec<String>,
    pub headers: Vec<Suggestion>,
    pub repeated_headers: Vec<Suggestion>,
    pub titles: Vec<Suggestion>,
    pub units: Vec<Suggestion>,
    pub totals: Vec<Suggestion>,
    pub notes: Vec<Suggestion>,
    pub merged_headers: Vec<MergedHeaderRelationship>,
    /// True when distinct literal unit tokens need inspection. No
    /// interpretation chooses which label applies to which values.
    pub conflicting_units: bool,
    pub contains_hidden_rows: bool,
    pub contains_hidden_columns: bool,
    pub stored_cell_count: usize,
}

/// Discovery fallback over stored evidence, independent of table heuristics.
/// Bounds are envelopes, not assertions that their contents form a table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetContext {
    pub sheet_id: String,
    pub sheet_name: String,
    pub sheet_visibility: SheetVisibility,
    /// All stored cells (including blanks) and merge extents. None means no
    /// such evidence was extracted, not that the original sheet was empty.
    pub inspection_range: Option<SourceRef>,
    /// Envelope of stored cells and merges not fully contained in any one
    /// candidate. The envelope may include gaps and overlap candidates.
    pub unclassified_bounds: Option<SourceRef>,
    pub stored_cell_count: usize,
    pub merged_range_count: usize,
    pub unclassified_cell_count: usize,
    pub unclassified_merge_count: usize,
    pub guidance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableResponse {
    pub file_hash: FileHash,
    pub extraction_status: ExtractionStatus,
    pub method: String,
    pub includes_hidden_sheets_rows_columns: bool,
    pub limitations: Vec<String>,
    /// This response is complete for the requested inference pass. Any budget
    /// failure returns an error, rather than partial unmarked suggestions.
    pub candidates: Vec<TableCandidate>,
    /// Full observed-sheet fallback, including sheets with no candidates.
    #[serde(default)]
    pub sheet_contexts: Vec<SheetContext>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarkdownLimits {
    pub max_rows: u32,
    pub max_columns: u32,
    pub max_cell_bytes: usize,
    pub max_output_bytes: usize,
}

impl Default for MarkdownLimits {
    fn default() -> Self {
        Self {
            max_rows: 100,
            max_columns: 32,
            max_cell_bytes: 4096,
            max_output_bytes: 128 * 1024,
        }
    }
}

/// Choose whether formula cells emphasize their original evidence or saved
/// results. Neither view evaluates formulas or changes cache freshness.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormulaView {
    #[default]
    Evidence,
    SavedValues,
}

impl FormulaView {
    fn is_evidence(&self) -> bool {
        *self == Self::Evidence
    }
}

const SAVED_VALUES_NOTE: &str = "Formula view: saved values. Formula cells show stored saved results; freshness is unknown unless independently verified. No formulas are evaluated. Original formula evidence and recorded freshness remain available in this document.";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateDisplay {
    #[default]
    NormalizedCalendarWhereSupported,
}

/// What this particular rendering actually displayed, separate from raw storage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TablePresentation {
    pub date_display: DateDisplay,
    pub normalized_date_cells: usize,
    pub rendered_merges: usize,
    pub covered_stored_cells: usize,
    pub original_formula_records: usize,
    pub formulas_evaluated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkdownTable {
    #[serde(default)]
    pub presentation: TablePresentation,
    pub source: SourceRef,
    pub extraction_status: ExtractionStatus,
    pub includes_hidden_sheets_rows_columns: bool,
    /// Every rendered coordinate has a citation, including explicitly absent
    /// coordinates. Cite the structured sources rather than a worksheet name.
    pub cell_sources: Vec<SourceRef>,
    pub markdown: String,
    pub complete_for_requested_range: bool,
    #[serde(default, skip_serializing_if = "FormulaView::is_evidence")]
    pub formula_view: FormulaView,
}

/// An original merge, rendered only at its original top-left anchor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HtmlMerge {
    pub range: SourceRef,
    pub anchor: SourceRef,
    pub rowspan: u32,
    pub colspan: u32,
}

/// Original stored evidence at a coordinate covered by a merge. It is never
/// substituted for the anchor or silently discarded by the HTML projection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HtmlCoveredCell {
    pub source: SourceRef,
    pub anchor: SourceRef,
    pub cell: Cell,
    pub row_hidden: bool,
    pub column_hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HtmlTable {
    #[serde(default)]
    pub presentation: TablePresentation,
    pub source: SourceRef,
    pub sheet_name: String,
    pub sheet_visibility: SheetVisibility,
    pub extraction_status: ExtractionStatus,
    pub includes_hidden_sheets_rows_columns: bool,
    /// Every requested coordinate, including absent and merge-covered cells.
    pub cell_sources: Vec<SourceRef>,
    pub merges: Vec<HtmlMerge>,
    pub covered_cells: Vec<HtmlCoveredCell>,
    /// A standalone UTF-8 document, without scripts or external assets.
    pub html: String,
    pub complete_for_requested_range: bool,
    #[serde(default, skip_serializing_if = "FormulaView::is_evidence")]
    pub formula_view: FormulaView,
}

#[derive(Debug, Error)]
pub enum TableError {
    #[error("unknown sheet identity: {0}")]
    UnknownSheet(String),
    #[error(
        "cell extraction is not verified for {evidence:?}; inspect coverage and use read for stored evidence instead of treating unextracted coordinates as absent"
    )]
    UnverifiedCells { evidence: SourceRef },
    #[error(
        "table suggestion budget exceeded for {resource}: {actual} > {limit}; recover original cells using inspect/find/read"
    )]
    InferenceBudget {
        resource: &'static str,
        limit: usize,
        actual: usize,
    },
    #[error(
        "Markdown exceeds the limit for {resource} ({actual} > {limit}). Use `read --cells-only` for {}.",
        .evidence.citation()
    )]
    MarkdownBudget {
        resource: &'static str,
        limit: usize,
        actual: usize,
        evidence: SourceRef,
    },
    #[error(
        "HTML exceeds the limit for {resource} ({actual} > {limit}). Use `read --cells-only` for {}.",
        .evidence.citation()
    )]
    HtmlBudget {
        resource: &'static str,
        limit: usize,
        actual: usize,
        evidence: SourceRef,
    },
    #[error(
        "HTML range {requested:?} intersects merge {merge:?} without containing it; request the full merge to preserve its original anchor"
    )]
    PartialMerge {
        requested: SourceRef,
        merge: SourceRef,
    },
    #[error("cannot render overlapping HTML merges {first:?} and {second:?}")]
    OverlappingMerges { first: SourceRef, second: SourceRef },
    #[error("merge {merge:?} has anchor {anchor:?} instead of its original top-left coordinate")]
    InvalidMergeAnchor { merge: SourceRef, anchor: SourceRef },
    #[error("merge {merge:?} exceeds HTML span limits (1000 columns or 65534 rows)")]
    UnsupportedHtmlSpan { merge: SourceRef },
    #[error("cannot serialize table suggestions: {0}")]
    Serialization(#[from] serde_json::Error),
}

fn extraction_scope_text(status: ExtractionStatus) -> &'static str {
    match status {
        ExtractionStatus::CompleteForSupportedScope => {
            "Extraction status: complete for supported scope. This table is an evidence view; native styling and exact display layout are outside its scope."
        }
        ExtractionStatus::Partial => {
            "Extraction status: partial. Some workbook content or features were not fully extracted; inspect workbook coverage and diagnostics for omissions. This table is an evidence view; native styling and exact display layout are outside its scope."
        }
        ExtractionStatus::Unsupported => {
            "Extraction status: unsupported. Workbook extraction is unsupported; inspect workbook coverage and diagnostics before relying on this view. Native styling and exact display layout are outside its scope."
        }
        ExtractionStatus::Failed => {
            "Extraction status: failed. Workbook extraction failed; inspect workbook coverage and diagnostics before relying on this view. Native styling and exact display layout are outside its scope."
        }
    }
}

fn sheet_visibility_text(visibility: SheetVisibility) -> &'static str {
    match visibility {
        SheetVisibility::Visible => "visible",
        SheetVisibility::Hidden => "hidden",
        SheetVisibility::VeryHidden => "very hidden",
    }
}

/// A directly exported document. `max_output_bytes` bounds its UTF-8 bytes;
/// callers must separately bound any receipt they serialize.
#[derive(Debug)]
pub struct TableDocument {
    pub presentation: TablePresentation,
    pub source: SourceRef,
    pub extraction_status: ExtractionStatus,
    pub complete_for_requested_range: bool,
    pub document: String,
}

/// Render Markdown for direct export without budgeting an unused JSON envelope.
pub fn export_table_document(
    workbook: &Workbook,
    sheet_id: &str,
    range: CellRange,
    limits: &MarkdownLimits,
    formula_view: FormulaView,
) -> Result<TableDocument, TableError> {
    let table = render_markdown(workbook, sheet_id, range, limits, formula_view, false)?;
    Ok(TableDocument {
        presentation: table.presentation,
        source: table.source,
        extraction_status: table.extraction_status,
        complete_for_requested_range: table.complete_for_requested_range,
        document: table.markdown,
    })
}

/// Render HTML for direct export without budgeting an unused JSON envelope.
pub fn export_table_html_document(
    workbook: &Workbook,
    sheet_id: &str,
    range: CellRange,
    limits: &MarkdownLimits,
    formula_view: FormulaView,
) -> Result<TableDocument, TableError> {
    let table = html::render_html(workbook, sheet_id, range, limits, formula_view, false)?;
    Ok(TableDocument {
        presentation: table.presentation,
        source: table.source,
        extraction_status: table.extraction_status,
        complete_for_requested_range: table.complete_for_requested_range,
        document: table.html,
    })
}

/// Render an explicit original range. Success is complete; budget errors carry
/// the evidence source so the caller can recover with the standard `read` API.
/// Formula text and cache state are shown separately; no calculation occurs.
pub fn read_table(
    workbook: &Workbook,
    sheet_id: &str,
    range: CellRange,
    limits: &MarkdownLimits,
) -> Result<MarkdownTable, TableError> {
    read_table_with_formula_view(workbook, sheet_id, range, limits, FormulaView::Evidence)
}

/// Render a range with an explicit formula view. Saved-values mode retains full
/// original formula records in cited notes and never evaluates an expression.
pub fn read_table_with_formula_view(
    workbook: &Workbook,
    sheet_id: &str,
    range: CellRange,
    limits: &MarkdownLimits,
    formula_view: FormulaView,
) -> Result<MarkdownTable, TableError> {
    render_markdown(workbook, sheet_id, range, limits, formula_view, true)
}

fn verified_table_range<'a>(
    workbook: &'a Workbook,
    sheet_id: &str,
    range: CellRange,
) -> Result<(&'a Sheet, SourceRef), TableError> {
    let sheet = workbook
        .sheet_by_id(sheet_id)
        .ok_or_else(|| TableError::UnknownSheet(sheet_id.into()))?;
    let source = workbook.source_ref(sheet_id, range);
    let unsupported = sheet
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == "unsupported_sheet_type");
    let extracted = workbook.coverage.iter().any(|coverage| {
        coverage.feature == "cells"
            && coverage.status == CoverageStatus::Extracted
            && ((coverage.parts.is_empty() && coverage.sheet_ids.is_empty())
                || coverage.parts.contains(&sheet.part)
                || coverage.sheet_ids.contains(&sheet.id))
    });
    if unsupported || !extracted {
        return Err(TableError::UnverifiedCells { evidence: source });
    }
    Ok((sheet, source))
}

fn render_markdown(
    workbook: &Workbook,
    sheet_id: &str,
    range: CellRange,
    limits: &MarkdownLimits,
    formula_view: FormulaView,
    envelope: bool,
) -> Result<MarkdownTable, TableError> {
    let (sheet, source) = verified_table_range(workbook, sheet_id, range)?;
    check_markdown(
        "rows",
        range.height() as usize,
        limits.max_rows as usize,
        &source,
    )?;
    check_markdown(
        "columns",
        range.width() as usize,
        limits.max_columns as usize,
        &source,
    )?;
    let mut presentation = TablePresentation::default();
    let mut markdown = String::new();
    let view_note = if formula_view == FormulaView::SavedValues {
        format!("\n\n{SAVED_VALUES_NOTE}")
    } else {
        String::new()
    };
    let escaped_source = escape_markdown(&source.citation(), limits, &source)?;
    append_markdown(
        &mut markdown,
        &format!(
            "Source: {escaped_source}\n\n{}\n\nSheet visibility: {}. Hidden sheets, rows, and columns are included. Values are original evidence; saved formula results have their recorded freshness.{view_note}\n\n| Row |",
            extraction_scope_text(workbook.extraction_status),
            sheet_visibility_text(sheet.visibility),
        ),
        limits,
        &source,
    )?;
    for column in range.start().column()..=range.end().column() {
        let address = CellAddress::new(range.start().row(), column).unwrap();
        let text = address.to_string();
        let label = text.trim_end_matches(|character: char| character.is_ascii_digit());
        append_markdown(&mut markdown, &format!(" {label} |"), limits, &source)?;
    }
    append_markdown(&mut markdown, "\n| --- |", limits, &source)?;
    for _ in range.start().column()..=range.end().column() {
        append_markdown(&mut markdown, " --- |", limits, &source)?;
    }
    append_markdown(&mut markdown, "\n", limits, &source)?;
    let mut cell_sources = Vec::new();
    let mut formula_notes = String::new();
    for row in range.start().row()..=range.end().row() {
        let hidden = if sheet.is_row_hidden(row) {
            " (hidden)"
        } else {
            ""
        };
        append_markdown(
            &mut markdown,
            &format!("| {row}{hidden} |"),
            limits,
            &source,
        )?;
        for column in range.start().column()..=range.end().column() {
            let address = CellAddress::new(row, column).unwrap();
            let evidence = workbook.source_ref(sheet_id, CellRange::single(address));
            let cell = sheet.cell(address);
            let RenderedCell {
                text,
                formula_json,
                date_details,
            } = match cell {
                Some(cell) => render_cell(cell, workbook, limits, &evidence, formula_view)?,
                None => RenderedCell::absent(),
            };
            presentation.normalized_date_cells += usize::from(date_details.is_some());
            presentation.original_formula_records +=
                usize::from(cell.is_some_and(|cell| cell.formula.is_some()));
            let text = match date_details {
                Some(details) => format!("{text} [{details}]"),
                None => text,
            };
            let escaped = escape_markdown(&text, limits, &evidence)?;
            let hidden = if sheet.is_column_hidden(column) {
                " (hidden column)"
            } else {
                ""
            };
            append_markdown(
                &mut markdown,
                &format!(" {escaped} [{address}]{hidden} |"),
                limits,
                &source,
            )?;
            if let Some(original) = formula_json {
                if formula_notes.is_empty() {
                    let heading =
                        if cell
                            .and_then(|cell| cell.formula.as_ref())
                            .is_some_and(|formula| {
                                formula.type_attribute.as_deref() == Some("binary_postfix")
                            })
                        {
                            "\n## Binary formula evidence\n"
                        } else {
                            "\n## Original formula evidence\n"
                        };
                    append_markdown(&mut formula_notes, heading, limits, &source)?;
                }
                append_markdown(
                    &mut formula_notes,
                    &format!(
                        "\nFormula [{address}] — Source: {}\n\n{}\n",
                        escape_markdown(&evidence.citation(), limits, &evidence)?,
                        escape_markdown(&original, limits, &evidence)?,
                    ),
                    limits,
                    &evidence,
                )?;
                check_markdown(
                    "output bytes",
                    markdown.len().saturating_add(formula_notes.len()),
                    limits.max_output_bytes,
                    &evidence,
                )?;
            }
            if envelope {
                cell_sources.push(evidence);
            }
        }
        append_markdown(&mut markdown, "\n", limits, &source)?;
    }
    append_markdown(&mut markdown, &formula_notes, limits, &source)?;
    let response = MarkdownTable {
        presentation,
        source,
        extraction_status: workbook.extraction_status,
        includes_hidden_sheets_rows_columns: true,
        cell_sources,
        markdown,
        complete_for_requested_range: true,
        formula_view,
    };
    if envelope {
        let (bytes, encoded) = count_json_bytes(&response, usize::MAX);
        encoded?;
        check_markdown(
            "serialized response bytes",
            bytes.saturating_add(1),
            limits.max_output_bytes,
            &response.source,
        )?;
    }
    Ok(response)
}

fn saved_formula_result_text(
    formula: &Formula,
    date: Option<&str>,
    limits: &MarkdownLimits,
    evidence: &SourceRef,
) -> Result<String, TableError> {
    let presence = match (&formula.cache.raw, date) {
        (RawValue::Missing, _) => return Ok("[missing saved result]".into()),
        (RawValue::Empty, _) => "[present-empty saved result] ",
        (RawValue::Text(_), Some(date)) => return Ok(date.to_owned()),
        (RawValue::Text(_), None) => "",
    };
    let error = if matches!(formula.cache.value, Some(CellValue::Error(_))) {
        "[saved error] "
    } else {
        ""
    };
    let value = value_text(
        formula.cache.value.as_ref(),
        &formula.cache.raw,
        limits,
        evidence,
    )?;
    if presence.is_empty() && error.is_empty() {
        Ok(value)
    } else {
        Ok(format!("{presence}{error}{value}"))
    }
}

struct RenderedCell {
    text: String,
    formula_json: Option<String>,
    date_details: Option<String>,
}

impl RenderedCell {
    fn absent() -> Self {
        Self {
            text: "[absent]".into(),
            formula_json: None,
            date_details: None,
        }
    }
}

/// The per-cell budget covers both the displayed result and the complete
/// original formula record retained alongside it, before markup escaping.
fn render_cell(
    cell: &Cell,
    workbook: &Workbook,
    limits: &MarkdownLimits,
    evidence: &SourceRef,
    formula_view: FormulaView,
) -> Result<RenderedCell, TableError> {
    let (value, raw) = match &cell.formula {
        Some(formula) => (formula.cache.value.as_ref(), &formula.cache.raw),
        None => (cell.stored.value.as_ref(), &cell.stored.raw_value),
    };
    let date = if let (Some(CellValue::Number(number)), RawValue::Text(serial), Some(style)) =
        (value, raw, cell.style.as_ref())
    {
        check_markdown("cell bytes", serial.len(), limits.max_cell_bytes, evidence)?;
        crate::date_display::cell_calendar_date(*number, style, workbook)
            .map(|date| {
                let system = match workbook.date_system {
                    DateSystem::Excel1900 => "Excel 1900",
                    DateSystem::Excel1904 => "Excel 1904",
                    DateSystem::Gregorian1900 => "Gregorian 1900",
                    DateSystem::Unknown => "unknown date system",
                };
                (
                    date,
                    format!("serial: {serial}; {system}; normalized calendar display; no timezone; date-time rounded to milliseconds; date-only formats omit fractional time"),
                )
            })
    } else {
        None
    };
    let (date, date_details) = match date {
        Some((date, details)) => (Some(date), Some(details)),
        None => (None, None),
    };
    let detail_bytes = date_details.as_ref().map_or(0, |details| details.len() + 3);
    let Some(formula) = cell
        .formula
        .as_ref()
        .filter(|_| formula_view == FormulaView::SavedValues)
    else {
        let text = cell_evidence_text(cell, date.as_deref(), limits, evidence)?;
        // A visible reconstruction carries its original record and provenance,
        // including the shared master/follower citations for OOXML formulas.
        let reconstructed_formula = cell.formula.as_ref().filter(|formula| {
            formula.type_attribute.as_deref() == Some("binary_postfix")
                || formula.derived_expression.is_some()
        });
        let formula_bytes = reconstructed_formula
            .map(|formula| {
                markdown_json_size(formula, limits.max_cell_bytes, "formula bytes", evidence)
            })
            .transpose()?
            .unwrap_or(0);
        check_markdown(
            "cell bytes",
            text.len()
                .saturating_add(detail_bytes)
                .saturating_add(formula_bytes),
            limits.max_cell_bytes,
            evidence,
        )?;
        let formula_json = reconstructed_formula
            .map(serde_json::to_string)
            .transpose()?;
        return Ok(RenderedCell {
            text,
            formula_json,
            date_details,
        });
    };
    let text = saved_formula_result_text(formula, date.as_deref(), limits, evidence)?;
    let original_bytes =
        markdown_json_size(formula, limits.max_cell_bytes, "formula bytes", evidence)?;
    check_markdown(
        "cell bytes",
        text.len()
            .saturating_add(original_bytes)
            .saturating_add(detail_bytes),
        limits.max_cell_bytes,
        evidence,
    )?;
    Ok(RenderedCell {
        text,
        formula_json: Some(serde_json::to_string(formula)?),
        date_details,
    })
}

fn cell_evidence_text(
    cell: &Cell,
    date: Option<&str>,
    limits: &MarkdownLimits,
    evidence: &SourceRef,
) -> Result<String, TableError> {
    let value = if let Some(formula) = &cell.formula {
        check_markdown(
            "cell bytes",
            formula.text.len(),
            limits.max_cell_bytes,
            evidence,
        )?;
        let cached = saved_formula_result_text(formula, date, limits, evidence)?;
        let freshness = match formula.cache.freshness {
            CacheFreshness::Unknown => "unknown",
            CacheFreshness::IndependentlyVerified => "independently verified",
        };
        let mut metadata = String::new();
        if formula.kind != FormulaKind::Normal {
            let kind = match formula.kind {
                FormulaKind::Normal => unreachable!(),
                FormulaKind::Shared => "shared",
                FormulaKind::Array => "array",
                FormulaKind::DataTable => "data table",
                FormulaKind::Unknown => "unknown",
            };
            metadata.push_str(&format!("; kind: {kind}"));
            if let Some(index) = formula.shared_index {
                metadata.push_str(&format!("; shared index: {index}"));
            } else if formula.kind == FormulaKind::Shared {
                metadata.push_str("; shared index: [missing]");
            }
            if let Some(reference) = &formula.reference {
                check_markdown(
                    "cell bytes",
                    reference.len(),
                    limits.max_cell_bytes,
                    evidence,
                )?;
                metadata.push_str(&format!(
                    "; reference: {}",
                    serde_json::to_string(reference)?
                ));
            }
        }
        let expression = if let Some(derived) = formula.derived_expression_text() {
            check_markdown("cell bytes", derived.len(), limits.max_cell_bytes, evidence)?;
            format!(
                "{}: {derived}",
                if formula.type_attribute.as_deref() == Some("binary_postfix") {
                    "derived binary formula"
                } else {
                    "derived formula"
                }
            )
        } else if formula.text.is_empty() {
            if formula.type_attribute.as_deref() == Some("binary_postfix") {
                "binary formula: [expression unavailable]".into()
            } else {
                "formula: ".into()
            }
        } else {
            format!("formula: {}", formula.text)
        };
        format!("{expression}{metadata}; saved: {cached}; freshness: {freshness}")
    } else if let Some(date) = date {
        date.to_owned()
    } else {
        value_text(
            cell.stored.value.as_ref(),
            &cell.stored.raw_value,
            limits,
            evidence,
        )?
    };
    check_markdown("cell bytes", value.len(), limits.max_cell_bytes, evidence)?;
    Ok(value)
}

fn value_text(
    value: Option<&CellValue>,
    raw: &RawValue,
    limits: &MarkdownLimits,
    evidence: &SourceRef,
) -> Result<String, TableError> {
    if let Some(CellValue::String(text) | CellValue::Date(text) | CellValue::Error(text)) = value {
        let leading = text.trim_start();
        // Reserve our state/formula markers and this literal-text prefix too.
        // Quoting must remain unambiguous even when the original itself looks
        // like a previously quoted value. The stored evidence is unchanged.
        if leading.starts_with('[')
            || leading.starts_with("formula:")
            || leading.starts_with("derived formula:")
            || leading.starts_with("derived binary formula:")
            || leading.starts_with("binary formula:")
            || leading.starts_with("text:")
            // HTML numeric references cannot preserve NUL, and other C0
            // controls have no dependable visible representation. JSON quoting
            // exposes their exact spelling while preserving the stored value.
            || text.chars().any(|ch| ch < ' ' && !matches!(ch, '\t' | '\n' | '\r'))
        {
            check_markdown("cell bytes", text.len(), limits.max_cell_bytes, evidence)?;
            let quoted = format!("text: {}", serde_json::to_string(text)?);
            check_markdown("cell bytes", quoted.len(), limits.max_cell_bytes, evidence)?;
            return Ok(quoted);
        }
    }
    if let Some(CellValue::Unsupported {
        raw: Some(text), ..
    }) = value
    {
        check_markdown("cell bytes", text.len(), limits.max_cell_bytes, evidence)?;
        return Ok(format!("[unsupported scalar] {text}"));
    }
    if value.is_none() {
        if let RawValue::Text(text) = raw {
            check_markdown("cell bytes", text.len(), limits.max_cell_bytes, evidence)?;
            return Ok(format!("[uninterpreted scalar] {text}"));
        }
    }
    let text = match value {
        Some(CellValue::Blank) => "[explicit blank]",
        Some(CellValue::String(text)) if text.is_empty() => "[empty string]",
        Some(CellValue::String(text) | CellValue::Date(text) | CellValue::Error(text)) => {
            text.as_str()
        }
        Some(CellValue::Number(_)) => match raw {
            RawValue::Text(text) => text.as_str(),
            _ => "[number; original lexical value unavailable]",
        },
        Some(CellValue::Boolean(true)) => "true",
        Some(CellValue::Boolean(false)) => "false",
        Some(CellValue::Unsupported {
            raw: Some(text), ..
        }) => text.as_str(),
        Some(CellValue::Unsupported { raw: None, .. }) => "[unsupported value]",
        None => match raw {
            RawValue::Missing => "[no scalar value]",
            RawValue::Empty => "[present-empty scalar]",
            RawValue::Text(text) => text.as_str(),
        },
    };
    check_markdown("cell bytes", text.len(), limits.max_cell_bytes, evidence)?;
    Ok(text.into())
}

fn escape_markdown(
    text: &str,
    limits: &MarkdownLimits,
    evidence: &SourceRef,
) -> Result<String, TableError> {
    let mut output = String::new();
    for character in text.chars() {
        let replacement = match character {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '|' => "&#124;",
            '\n' => "<br>",
            '\r' => "&#13;",
            '\\' => "&#92;",
            '`' => "&#96;",
            '*' => "&#42;",
            '_' => "&#95;",
            '~' => "&#126;",
            '$' => "&#36;",
            '[' => "&#91;",
            ']' => "&#93;",
            _ => {
                output.push(character);
                check_markdown(
                    "escaped cell bytes",
                    output.len(),
                    limits.max_output_bytes,
                    evidence,
                )?;
                continue;
            }
        };
        let actual = output.len().saturating_add(replacement.len());
        check_markdown(
            "escaped cell bytes",
            actual,
            limits.max_output_bytes,
            evidence,
        )?;
        output.push_str(replacement);
    }
    Ok(output)
}

fn append_markdown(
    output: &mut String,
    text: &str,
    limits: &MarkdownLimits,
    evidence: &SourceRef,
) -> Result<(), TableError> {
    check_markdown(
        "output bytes",
        output.len().saturating_add(text.len()),
        limits.max_output_bytes,
        evidence,
    )?;
    output.push_str(text);
    Ok(())
}

fn check_markdown(
    resource: &'static str,
    actual: usize,
    limit: usize,
    evidence: &SourceRef,
) -> Result<(), TableError> {
    if actual > limit {
        Err(TableError::MarkdownBudget {
            resource,
            actual,
            limit,
            evidence: evidence.clone(),
        })
    } else {
        Ok(())
    }
}

fn markdown_json_size<T: Serialize>(
    value: &T,
    limit: usize,
    resource: &'static str,
    evidence: &SourceRef,
) -> Result<usize, TableError> {
    let (bytes, encoded) = count_json_bytes(value, limit);
    check_markdown(resource, bytes, limit, evidence)?;
    encoded?;
    Ok(bytes)
}

fn count_json_bytes(
    value: &impl Serialize,
    limit: usize,
) -> (usize, Result<(), serde_json::Error>) {
    struct Counter {
        bytes: usize,
        limit: usize,
    }
    impl std::io::Write for Counter {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.bytes = self.bytes.saturating_add(buffer.len());
            if self.bytes > self.limit {
                return Err(std::io::Error::other("table JSON byte budget exceeded"));
            }
            Ok(buffer.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter { bytes: 0, limit };
    let encoded = serde_json::to_writer(&mut counter, value);
    (counter.bytes, encoded)
}
