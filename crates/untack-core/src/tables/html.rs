use super::{
    FormulaView, HtmlCoveredCell, HtmlMerge, HtmlTable, MAX_HTML_COLUMN_SPAN, MAX_HTML_ROW_SPAN,
    MarkdownLimits, RenderedCell, SAVED_VALUES_NOTE, TableError, TablePresentation,
    extraction_scope_text, markdown_json_size, render_cell, sheet_visibility_text,
    verified_table_range,
};
use crate::address::{CellAddress, CellRange};
use crate::model::{Cell, CellValue, RawValue, SourceRef, Workbook};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Render an explicit original range as a standalone HTML document. Merges
/// must be completely contained, non-overlapping, and keep their original
/// anchor. Formula text and saved caches are evidence, never calculations.
/// The limits also bound the encoded JSON response, including its newline.
pub fn read_table_html(
    workbook: &Workbook,
    sheet_id: &str,
    range: CellRange,
    limits: &MarkdownLimits,
) -> Result<HtmlTable, TableError> {
    read_table_html_with_formula_view(workbook, sheet_id, range, limits, FormulaView::Evidence)
}

/// Render a range with an explicit formula view. Saved-values mode retains full
/// original formula records in collapsed details at their original cells.
pub fn read_table_html_with_formula_view(
    workbook: &Workbook,
    sheet_id: &str,
    range: CellRange,
    limits: &MarkdownLimits,
    formula_view: FormulaView,
) -> Result<HtmlTable, TableError> {
    render_html(workbook, sheet_id, range, limits, formula_view, true)
}

pub(super) fn render_html(
    workbook: &Workbook,
    sheet_id: &str,
    range: CellRange,
    limits: &MarkdownLimits,
    formula_view: FormulaView,
    envelope: bool,
) -> Result<HtmlTable, TableError> {
    let (sheet, source) = verified_table_range(workbook, sheet_id, range)?;
    check_html(
        "rows",
        range.height() as usize,
        limits.max_rows as usize,
        &source,
    )?;
    check_html(
        "columns",
        range.width() as usize,
        limits.max_columns as usize,
        &source,
    )?;
    let mut metadata_bytes = 0;
    if envelope {
        // Every coordinate needs a full SourceRef in the response. A1 is a
        // shortest possible coordinate, so this is a safe encoded-size lower bound
        // before allocating merge occupancy, even with large dimension overrides.
        let shortest_source =
            workbook.source_ref(sheet_id, CellRange::single(CellAddress::new(1, 1).unwrap()));
        let minimum_source_bytes = html_json_size(
            &shortest_source,
            limits.max_output_bytes,
            "source bytes",
            &source,
        )?;
        let minimum_cell_sources_bytes = usize::try_from(range.cell_count())
            .unwrap_or(usize::MAX)
            .saturating_mul(minimum_source_bytes.saturating_add(1))
            .saturating_sub(1);
        check_html(
            "cell source bytes",
            minimum_cell_sources_bytes,
            limits.max_output_bytes,
            &source,
        )?;
        metadata_bytes = html_json_size(&source, limits.max_output_bytes, "source bytes", &source)?;
    }
    let mut merges: Vec<HtmlMerge> = Vec::new();
    let mut owners = BTreeMap::<CellAddress, usize>::new();
    for merge in sheet
        .merges
        .iter()
        .filter(|merge| merge.range.intersects(range))
    {
        let merge_source = workbook.source_ref(sheet_id, merge.range);
        if !range.contains_range(merge.range) {
            return Err(TableError::PartialMerge {
                requested: source,
                merge: merge_source,
            });
        }
        let anchor = workbook.source_ref(sheet_id, CellRange::single(merge.anchor));
        if merge.anchor != merge.range.start() {
            return Err(TableError::InvalidMergeAnchor {
                merge: merge_source,
                anchor,
            });
        }
        if merge.range.width() > MAX_HTML_COLUMN_SPAN || merge.range.height() > MAX_HTML_ROW_SPAN {
            return Err(TableError::UnsupportedHtmlSpan {
                merge: merge_source,
            });
        }
        let rendered = HtmlMerge {
            range: merge_source,
            anchor,
            rowspan: merge.range.height(),
            colspan: merge.range.width(),
        };
        if envelope {
            add_html_metadata(&mut metadata_bytes, &rendered, limits, &source)?;
        }
        let owner = merges.len();
        // Only validated, contained merges are expanded. Distinct merges cannot
        // allocate more coordinates than the bounded requested rectangle.
        if envelope {
            for row in merge.range.start().row()..=merge.range.end().row() {
                for column in merge.range.start().column()..=merge.range.end().column() {
                    let address = CellAddress::new(row, column).unwrap();
                    if let Some(previous) = owners.insert(address, owner) {
                        return Err(TableError::OverlappingMerges {
                            first: merges[previous].range.clone(),
                            second: rendered.range,
                        });
                    }
                }
            }
        }
        if !envelope {
            // Each merge requires at least one rendered td, even for an empty anchor.
            check_html(
                "output bytes",
                (merges.len() + 1).saturating_mul(128),
                limits.max_output_bytes,
                &source,
            )?;
        }
        merges.push(rendered);
    }
    let mut merge_rows = if envelope {
        None
    } else {
        Some(MergeRows::new(&merges)?)
    };
    let mut presentation = TablePresentation::default();
    let mut html = String::new();
    let escaped_name = escape_html(&sheet.name, limits, &source)?;
    let source_attributes = html_source_attributes(&source, limits)?;
    let visibility = sheet_visibility_text(sheet.visibility);
    let view_note = if formula_view == FormulaView::SavedValues {
        format!("<p>{SAVED_VALUES_NOTE}</p>\n")
    } else {
        String::new()
    };
    append_html(
        &mut html,
        &format!(
            "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{escaped_name} — {range}</title></head><body>\n<h1>{escaped_name}: {range}</h1>\n<p {source_attributes}>Source: {}</p>\n<p>{}</p>\n<p>Sheet visibility: {visibility}. Hidden sheets, rows, and columns are included and labeled. Values retain original coordinates. Formula expressions and saved results are shown separately; no formulas are evaluated.</p>\n{view_note}<table {source_attributes} data-sheet-name=\"{escaped_name}\"><caption>{escaped_name}: {range}</caption><thead><tr><th scope=\"col\">Row</th>",
            escape_html(&source.citation(), limits, &source)?,
            extraction_scope_text(workbook.extraction_status),
        ),
        limits,
        &source,
    )?;
    let mut hidden_columns = BTreeSet::new();
    for column in range.start().column()..=range.end().column() {
        let address = CellAddress::new(range.start().row(), column)
            .unwrap()
            .to_string();
        let label = address.trim_end_matches(|character: char| character.is_ascii_digit());
        let hidden = sheet.is_column_hidden(column);
        if hidden {
            hidden_columns.insert(column);
        }
        append_html(
            &mut html,
            &format!(
                "<th scope=\"col\" data-column=\"{label}\" data-hidden=\"{hidden}\">{label}{}</th>",
                if hidden { " (hidden column)" } else { "" }
            ),
            limits,
            &source,
        )?;
    }
    append_html(&mut html, "</tr></thead><tbody>\n", limits, &source)?;
    let mut cell_sources = Vec::new();
    let mut covered_cells = Vec::new();
    let mut covered_document_bytes = 0usize;
    if let Some(index) = &mut merge_rows {
        // Read stored covered records sparsely; a large merge need not allocate
        // or visit a source reference for every absent coordinate.
        for cell in sheet
            .cells
            .iter()
            .filter(|cell| range.contains(cell.address))
        {
            index.advance(cell.address.row(), &merges)?;
            let Some(merge) = index
                .find(cell.address.column(), &merges)
                .filter(|merge| merge.anchor.range.start() != cell.address)
            else {
                continue;
            };
            let evidence = workbook.source_ref(sheet_id, CellRange::single(cell.address));
            let original_bytes =
                html_json_size(cell, limits.max_cell_bytes, "covered cell bytes", &evidence)?;
            presentation.covered_stored_cells += 1;
            presentation.original_formula_records += usize::from(cell.formula.is_some());
            if !covered_needs_display(cell) {
                continue;
            }
            covered_document_bytes = covered_document_bytes.saturating_add(original_bytes);
            check_html(
                "output bytes",
                covered_document_bytes,
                limits.max_output_bytes,
                &evidence,
            )?;
            covered_cells.push(HtmlCoveredCell {
                source: evidence,
                anchor: merge.anchor.clone(),
                cell: cell.clone(),
                row_hidden: sheet.is_row_hidden(cell.address.row()),
                column_hidden: sheet.is_column_hidden(cell.address.column()),
            });
        }
        index.reset();
    }
    for row in range.start().row()..=range.end().row() {
        if let Some(index) = &mut merge_rows {
            index.advance(row, &merges)?;
        }
        let row_hidden = sheet.is_row_hidden(row);
        append_html(
            &mut html,
            &format!(
                "<tr data-row=\"{row}\" data-hidden=\"{row_hidden}\"><th scope=\"row\">{row}{}</th>",
                if row_hidden { " (hidden row)" } else { "" }
            ),
            limits,
            &source,
        )?;
        let mut column = range.start().column();
        while column <= range.end().column() {
            let address = CellAddress::new(row, column).unwrap();
            let current_column = column;
            column += 1;
            let merge = if let Some(index) = &merge_rows {
                let merge = index.find(current_column, &merges);
                if let Some(merge) = merge.filter(|merge| merge.anchor.range.start() != address) {
                    column = merge.range.range.end().column() + 1;
                    continue;
                }
                merge
            } else {
                owners.get(&address).map(|index| &merges[*index])
            };
            let column = current_column;
            let evidence = workbook.source_ref(sheet_id, CellRange::single(address));
            let column_hidden = hidden_columns.contains(&column);
            if envelope {
                add_html_metadata(&mut metadata_bytes, &evidence, limits, &source)?;
                cell_sources.push(evidence.clone());
            }
            let cell = sheet.cell(address);
            if let Some(merge) = merge.filter(|merge| merge.anchor.range.start() != address) {
                if let Some(cell) = cell {
                    presentation.covered_stored_cells += 1;
                    presentation.original_formula_records += usize::from(cell.formula.is_some());
                    // Bound all original fields, including comments/attributes,
                    // before cloning them into the evidence envelope.
                    html_json_size(cell, limits.max_cell_bytes, "covered cell bytes", &evidence)?;
                    let covered = HtmlCoveredCell {
                        source: evidence,
                        anchor: merge.anchor.clone(),
                        cell: cell.clone(),
                        row_hidden,
                        column_hidden,
                    };
                    add_html_metadata(&mut metadata_bytes, &covered, limits, &source)?;
                    covered_cells.push(covered);
                }
                continue;
            }
            let RenderedCell {
                text,
                formula_json,
                date_details,
            } = match cell {
                Some(cell) => render_cell(cell, workbook, limits, &evidence, formula_view)
                    .map_err(markdown_to_html_error)?,
                None => RenderedCell::absent(),
            };
            presentation.normalized_date_cells += usize::from(date_details.is_some());
            presentation.original_formula_records +=
                usize::from(cell.is_some_and(|cell| cell.formula.is_some()));
            let date_details = match date_details {
                Some(details) => format!(
                    "<details class=\"date-evidence\"><summary>Date details</summary><pre>{}</pre></details>",
                    escape_html(&details, limits, &evidence)?
                ),
                None => String::new(),
            };
            let formula_details = if let Some(original) = formula_json {
                format!(
                    "<details class=\"formula-evidence\"><summary>Formula details</summary><pre>{}</pre></details>",
                    escape_html(&original, limits, &evidence)?,
                )
            } else {
                String::new()
            };
            let span = match merge {
                Some(merge) => format!(
                    " colspan=\"{}\" rowspan=\"{}\" data-merge-range=\"{}\"",
                    merge.colspan, merge.rowspan, merge.range.range
                ),
                None => String::new(),
            };
            // A nested span prevents HTML's leading-newline stripping on pre.
            // Whitespace is source content; preserving it needs no stylesheet.
            append_html(
                &mut html,
                &format!(
                    "<td {} data-address=\"{address}\" data-row-hidden=\"{row_hidden}\" data-column-hidden=\"{column_hidden}\"{span}><pre><span class=\"value\">{}</span></pre><small class=\"address\">[{address}]</small>{date_details}{formula_details}</td>",
                    html_source_attributes(&evidence, limits)?,
                    escape_html(&text, limits, &evidence)?
                ),
                limits,
                &source,
            )?;
        }
        append_html(&mut html, "</tr>\n", limits, &source)?;
    }
    append_html(&mut html, "</tbody></table>\n", limits, &source)?;
    let mut supplemental_started = false;
    for covered in covered_cells
        .iter()
        .filter(|covered| covered_needs_display(&covered.cell))
    {
        if !supplemental_started {
            append_html(
                &mut html,
                "<section><h2>Stored evidence in covered cells</h2><p>These original records are covered by a merge and are retained here at their original coordinates.</p>\n",
                limits,
                &source,
            )?;
            supplemental_started = true;
        }
        let original = serde_json::to_string(&covered.cell)?;
        append_html(
            &mut html,
            &format!(
                "<details open {} data-address=\"{}\" data-anchor=\"{}\" data-row-hidden=\"{}\" data-column-hidden=\"{}\"><summary>Stored covered cell {} (anchor {}){}</summary><pre>{}</pre></details>\n",
                html_source_attributes(&covered.source, limits)?,
                covered.cell.address,
                covered.anchor.range.start(),
                covered.row_hidden,
                covered.column_hidden,
                covered.cell.address,
                covered.anchor.range.start(),
                if covered.row_hidden || covered.column_hidden {
                    " (hidden coordinate)"
                } else {
                    ""
                },
                escape_html(&original, limits, &covered.source)?
            ),
            limits,
            &source,
        )?;
    }
    if supplemental_started {
        append_html(&mut html, "</section>\n", limits, &source)?;
    }
    for drawing in &sheet.drawing_text {
        if drawing
            .anchor
            .is_some_and(|anchor| !anchor.intersects(range))
        {
            continue;
        }
        append_html(
            &mut html,
            "<section class=\"drawing-text\">\n",
            limits,
            &source,
        )?;
        for paragraph in &drawing.paragraphs {
            if paragraph.is_empty() {
                continue;
            }
            append_html(
                &mut html,
                &format!(
                    "<pre><span>{}</span></pre>\n",
                    escape_html(paragraph, limits, &source)?
                ),
                limits,
                &source,
            )?;
        }
        append_html(&mut html, "</section>\n", limits, &source)?;
    }
    append_html(&mut html, "</body></html>\n", limits, &source)?;
    presentation.rendered_merges = merges.len();
    let response = HtmlTable {
        presentation,
        source,
        sheet_name: sheet.name.clone(),
        sheet_visibility: sheet.visibility,
        extraction_status: workbook.extraction_status,
        includes_hidden_sheets_rows_columns: true,
        cell_sources,
        merges,
        covered_cells,
        html,
        complete_for_requested_range: true,
        formula_view,
    };
    if envelope {
        let bytes = html_json_size(
            &response,
            limits.max_output_bytes,
            "serialized response bytes",
            &response.source,
        )?;
        check_html(
            "serialized response bytes",
            bytes.saturating_add(1),
            limits.max_output_bytes,
            &response.source,
        )?;
    }
    Ok(response)
}

// Sparse row sweep: memory depends on merge count, never on covered area.
// Active column intervals are disjoint, so predecessor lookup is sufficient.
struct MergeRows {
    events: Vec<(u32, bool, usize)>,
    next: usize,
    active: BTreeMap<u32, usize>,
}

impl MergeRows {
    fn new(merges: &[HtmlMerge]) -> Result<Self, TableError> {
        let mut events = Vec::new();
        for (index, merge) in merges.iter().enumerate() {
            events.push((merge.range.range.start().row(), true, index));
            events.push((merge.range.range.end().row() + 1, false, index));
        }
        events.sort_unstable(); // End events precede starts at the same row.
        let mut result = Self {
            events,
            next: 0,
            active: BTreeMap::new(),
        };
        result.advance(u32::MAX, merges)?;
        result.reset();
        Ok(result)
    }

    fn reset(&mut self) {
        self.next = 0;
        self.active.clear();
    }

    fn advance(&mut self, row: u32, merges: &[HtmlMerge]) -> Result<(), TableError> {
        while let Some(&(event_row, start, index)) = self.events.get(self.next) {
            if event_row > row {
                break;
            }
            let range = merges[index].range.range;
            if start {
                if let Some((_, &previous)) = self.active.range(..=range.end().column()).next_back()
                {
                    if merges[previous].range.range.end().column() >= range.start().column() {
                        return Err(TableError::OverlappingMerges {
                            first: merges[previous].range.clone(),
                            second: merges[index].range.clone(),
                        });
                    }
                }
                self.active.insert(range.start().column(), index);
            } else {
                self.active.remove(&range.start().column());
            }
            self.next += 1;
        }
        Ok(())
    }

    fn find<'a>(&self, column: u32, merges: &'a [HtmlMerge]) -> Option<&'a HtmlMerge> {
        let (_, &index) = self.active.range(..=column).next_back()?;
        let merge = &merges[index];
        (column <= merge.range.range.end().column()).then_some(merge)
    }
}

fn covered_needs_display(cell: &Cell) -> bool {
    cell.formula.is_some()
        || !cell.comments.is_empty()
        || !cell.derived.is_empty()
        || matches!(&cell.stored.raw_value, RawValue::Text(_))
        || cell
            .stored
            .source_text
            .as_ref()
            .is_some_and(|text| !text.is_empty())
        || !matches!(cell.stored.value, None | Some(CellValue::Blank))
}

fn markdown_to_html_error(error: TableError) -> TableError {
    match error {
        TableError::MarkdownBudget {
            resource,
            limit,
            actual,
            evidence,
        } => TableError::HtmlBudget {
            resource,
            limit,
            actual,
            evidence,
        },
        other => other,
    }
}

fn html_source_attributes(
    source: &SourceRef,
    limits: &MarkdownLimits,
) -> Result<String, TableError> {
    Ok(format!(
        "data-source=\"{}\" data-file-hash=\"{}\" data-sheet-id=\"{}\" data-range=\"{}\"",
        escape_html(&source.citation(), limits, source)?,
        source.file_hash,
        escape_html(&source.sheet_id, limits, source)?,
        source.range
    ))
}

fn escape_html(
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
            '"' => "&quot;",
            '\'' => "&#39;",
            '\r' => "&#13;",
            '\0' => "&#0;",
            _ => {
                check_html(
                    "escaped cell bytes",
                    output.len().saturating_add(character.len_utf8()),
                    limits.max_output_bytes,
                    evidence,
                )?;
                output.push(character);
                continue;
            }
        };
        check_html(
            "escaped cell bytes",
            output.len().saturating_add(replacement.len()),
            limits.max_output_bytes,
            evidence,
        )?;
        output.push_str(replacement);
    }
    Ok(output)
}

fn append_html(
    output: &mut String,
    text: &str,
    limits: &MarkdownLimits,
    evidence: &SourceRef,
) -> Result<(), TableError> {
    check_html(
        "output bytes",
        output.len().saturating_add(text.len()),
        limits.max_output_bytes,
        evidence,
    )?;
    output.push_str(text);
    Ok(())
}

fn check_html(
    resource: &'static str,
    actual: usize,
    limit: usize,
    evidence: &SourceRef,
) -> Result<(), TableError> {
    if actual > limit {
        Err(TableError::HtmlBudget {
            resource,
            limit,
            actual,
            evidence: evidence.clone(),
        })
    } else {
        Ok(())
    }
}

fn add_html_metadata<T: Serialize>(
    total: &mut usize,
    value: &T,
    limits: &MarkdownLimits,
    evidence: &SourceRef,
) -> Result<(), TableError> {
    *total = total.saturating_add(html_json_size(
        value,
        limits.max_output_bytes,
        "metadata bytes",
        evidence,
    )?);
    check_html("metadata bytes", *total, limits.max_output_bytes, evidence)
}

/// Count encoded JSON without allocating a second response or serializing past
/// the configured budget. This also bounds original covered-cell evidence.
fn html_json_size<T: Serialize>(
    value: &T,
    limit: usize,
    resource: &'static str,
    evidence: &SourceRef,
) -> Result<usize, TableError> {
    markdown_json_size(value, limit, resource, evidence).map_err(markdown_to_html_error)
}
