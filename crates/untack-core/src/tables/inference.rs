use super::{
    MergedHeaderRelationship, SheetContext, Suggestion, SuggestionKind, TableCandidate, TableError,
    TableOptions, TableResponse, count_json_bytes,
};
use crate::address::{CellAddress, CellRange};
use crate::model::{Cell, CellValue, RowVisibility, Sheet, SourceRef, Workbook};
use crate::query::OrderedCells;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

const METHOD: &str = "sparse_header_panels_v4";
const BOUNDARY_UNCERTAINTY: &str = "Empty rows or columns may be spacers within one table. Proposed boundaries are tentative; inspect the original range and surrounding cells.";

struct SheetCells<'a> {
    cells: &'a [Cell],
    row_ordered: bool,
    window: Vec<&'a Cell>,
}

impl<'a> SheetCells<'a> {
    fn new(cells: &'a [Cell]) -> Self {
        Self {
            cells,
            window: Vec::new(),
            row_ordered: cells.is_sorted_by_key(|cell| cell.address.row()),
        }
    }

    // For oversized sheets the chunk caller already has a row index. A wide
    // styled row must not consume the entire hint budget before the data rows.
    fn leading_window(stored: &OrderedCells<'a>, budget: usize) -> Self {
        const SIDE: u32 = 128;
        let window = (1..=SIDE)
            .flat_map(|row| stored.iter(Some(row..=row)).take(SIDE as usize))
            .take(budget)
            .filter(|cell| cell.address.column() <= SIDE)
            .collect();
        Self {
            cells: &[],
            row_ordered: true,
            window,
        }
    }

    fn in_range(
        &self,
        rows: RangeInclusive<u32>,
        columns: RangeInclusive<u32>,
    ) -> impl Iterator<Item = &'a Cell> + Clone {
        let cells = if self.row_ordered {
            let cells = self.cells;
            let start = cells.partition_point(|cell| cell.address.row() < *rows.start());
            let end = cells.partition_point(|cell| cell.address.row() <= *rows.end());
            &cells[start..end]
        } else {
            self.cells
        };
        cells
            .iter()
            .chain(self.window.iter().copied())
            .filter(move |cell| {
                rows.contains(&cell.address.row()) && columns.contains(&cell.address.column())
            })
    }
}

/// Suggest regions with literal multi-column headers and evidence below them.
/// Empty separators, titles, units, totals and notes are never deletion rules.
pub fn suggest_tables(
    workbook: &Workbook,
    options: &TableOptions,
) -> Result<TableResponse, TableError> {
    suggest(workbook, options, None).map(|(response, _)| response)
}

pub(crate) struct HeaderLayout {
    pub(crate) paired_column: Option<u32>,
    primary_row: u32,
    panel_starts: BTreeMap<u32, u32>,
}

impl HeaderLayout {
    pub(crate) fn panel(&self, row: u32) -> u32 {
        self.panel_starts
            .range(..=row)
            .next_back()
            .map_or(self.primary_row, |(_, &header)| header)
    }
}

/// A neighbouring table may occupy a blank separator row. Resolve these
/// local breaks for chunk hints without changing public table candidates.
pub(crate) fn suggest_chunk_tables(
    workbook: &Workbook,
    options: &TableOptions,
    stored: &OrderedCells<'_>,
) -> Result<(TableResponse, Vec<HeaderLayout>), TableError> {
    suggest(workbook, options, Some(stored))
}

fn suggest(
    workbook: &Workbook,
    options: &TableOptions,
    chunk_index: Option<&OrderedCells<'_>>,
) -> Result<(TableResponse, Vec<HeaderLayout>), TableError> {
    let sheets: Vec<&Sheet> = match &options.sheet_id {
        Some(id) => vec![
            workbook
                .sheet_by_id(id)
                .ok_or_else(|| TableError::UnknownSheet(id.clone()))?,
        ],
        None => workbook.sheets.iter().collect(),
    };
    let scanned = sheets
        .iter()
        .try_fold(0usize, |count, sheet| count.checked_add(sheet.cells.len()))
        .unwrap_or(usize::MAX);
    let limited = chunk_index.filter(|_| scanned > options.max_scanned_cells && sheets.len() == 1);
    if limited.is_none() {
        check_inference("scanned cells", scanned, options.max_scanned_cells)?;
    }
    let scanned_merges = sheets.iter().fold(0usize, |count, sheet| {
        count.saturating_add(sheet.merges.len())
    });
    check_inference("scanned merges", scanned_merges, options.max_scanned_cells)?;
    let mut candidates = Vec::new();
    let mut layouts = Vec::new();
    let mut sheet_contexts = Vec::new();
    let mut context_bytes = 0usize;
    let mut label_budget = 0usize;
    for sheet in sheets {
        let first_candidate = candidates.len();
        let sheet_cells = match limited {
            Some(index) => SheetCells::leading_window(index, options.max_scanned_cells),
            None => SheetCells::new(&sheet.cells),
        };
        let row_visibility =
            RowVisibility::from_sheet(sheet, || Ok::<(), std::convert::Infallible>(())).unwrap();
        // Ordering and grouping concern existing records only. No dense range
        // between isolated or distant cells is allocated.
        let mut rows = BTreeMap::<u32, Vec<&Cell>>::new();
        for cell in sheet_cells
            .cells
            .iter()
            .chain(sheet_cells.window.iter().copied())
            .filter(|cell| is_meaningful(cell))
        {
            rows.entry(cell.address.row()).or_default().push(cell);
        }
        let row_groups = contiguous_groups(rows.keys().copied());
        for (first_row, last_row) in row_groups {
            if first_row == last_row {
                continue;
            }
            let band = rows
                .range(first_row..=last_row)
                .flat_map(|(_, cells)| cells.iter().copied());
            let columns: BTreeSet<_> = band.clone().map(|cell| cell.address.column()).collect();
            let mut blocks: Vec<_> = contiguous_groups(columns.into_iter())
                .into_iter()
                .filter(|(first, last)| first != last)
                .map(|(first, last)| (first..=last, Vec::new()))
                .collect();
            for cell in band {
                let column = cell.address.column();
                let index = blocks.partition_point(|(range, _)| *range.end() < column);
                if let Some((range, block)) = blocks.get_mut(index)
                    && range.contains(&column)
                {
                    block.push(cell);
                }
            }
            for block in blocks.iter().flat_map(|(_, block)| {
                // Cells were collected in row order. No scan across empty coordinates.
                block.chunk_by(|a, b| {
                    chunk_index.is_none() || b.address.row() <= a.address.row() + 1
                })
            }) {
                if block.len() < 4 {
                    continue;
                }
                if let Some((candidate, layout)) = infer_block(
                    workbook,
                    sheet,
                    &sheet_cells,
                    &row_visibility,
                    block,
                    options,
                    &mut label_budget,
                )? {
                    check_inference(
                        "candidates",
                        candidates.len().saturating_add(1),
                        options.max_candidates,
                    )?;
                    candidates.push(candidate);
                    layouts.push(layout);
                }
            }
        }
        // A sampled panel cannot describe the full sheet. Never walk all of
        // its stored cells to construct a sheet-wide envelope in this mode.
        if limited.is_some() {
            continue;
        }
        // Charge a lower bound before cloning dynamic strings, then count
        // exact serialized context bytes. Keep this separate from heuristic
        // label accounting so an exact final-response budget remains valid.
        check_inference(
            "sheet context bytes",
            context_bytes
                .saturating_add(sheet.name.len())
                .saturating_add(sheet.id.len()),
            options.max_output_bytes,
        )?;
        let context = sheet_context(workbook, sheet, &candidates[first_candidate..]);
        context_bytes =
            context_bytes.saturating_add(inference_json_size(&context, options.max_output_bytes)?);
        check_inference(
            "sheet context bytes",
            context_bytes,
            options.max_output_bytes,
        )?;
        sheet_contexts.push(context);
    }
    // A blank separator can split a continued table. Link matching headers
    // across candidates without merging boundaries or discarding either row.
    let mut first_headers =
        BTreeMap::<(String, Vec<(u32, String)>), (Vec<SourceRef>, Vec<Suggestion>)>::new();
    for candidate in &mut candidates {
        let primary_row = candidate.headers[0].sources[0].range.start().row();
        let signature: Vec<(u32, String)> = candidate
            .headers
            .iter()
            .filter(|item| item.sources[0].range.start().row() == primary_row)
            .map(|item| (item.sources[0].range.start().column(), item.text.clone()))
            .collect();
        let key = (candidate.source.sheet_id.clone(), signature);
        if let Some((originals, original_units)) = first_headers.get(&key) {
            for (item, original) in candidate
                .headers
                .iter()
                .filter(|item| item.sources[0].range.start().row() == primary_row)
                .zip(originals)
            {
                let why = "Literal headers match another proposed region. This may be a continued table or a separate table; both regions and rows are retained.";
                label_budget = label_budget
                    .saturating_add(item.text.len())
                    .saturating_add(why.len())
                    .saturating_add(384);
                check_inference(
                    "suggestion payload bytes",
                    label_budget,
                    options.max_output_bytes,
                )?;
                candidate.repeated_headers.push(Suggestion {
                    kind: SuggestionKind::RepeatedHeader,
                    text: item.text.clone(),
                    sources: vec![item.sources[0].clone(), original.clone()],
                    uncertainty: vec![why.into()],
                });
            }
            for unit in original_units {
                if candidate
                    .units
                    .iter()
                    .any(|item| item.sources == unit.sources)
                {
                    continue;
                }
                let why = "A region with matching literal headers has this unit label. It may be a continued table or a separate table; the unit's applicability across the blank separator is unverified.";
                label_budget = label_budget
                    .saturating_add(unit.text.len())
                    .saturating_add(why.len())
                    .saturating_add(384);
                check_inference(
                    "suggestion payload bytes",
                    label_budget,
                    options.max_output_bytes,
                )?;
                let mut linked_unit = unit.clone();
                linked_unit.uncertainty.push(why.into());
                candidate.units.push(linked_unit);
            }
            candidate.conflicting_units = distinct_unit_count(&candidate.units) > 1;
            if candidate.conflicting_units {
                candidate.uncertainty.push("Unit labels in regions with matching literal headers differ. The separator and label scopes are ambiguous; no effective unit is selected.".into());
            }
        } else {
            first_headers.insert(
                key,
                (
                    candidate
                        .headers
                        .iter()
                        .filter(|item| item.sources[0].range.start().row() == primary_row)
                        .map(|item| item.sources[0].clone())
                        .collect(),
                    candidate.units.clone(),
                ),
            );
        }
    }
    let response = TableResponse {
        file_hash: workbook.source.sha256.clone(),
        extraction_status: workbook.extraction_status,
        method: METHOD.into(),
        includes_hidden_sheets_rows_columns: true,
        limitations: vec!["Headers can use stored formulas or typed saved values (numbers, booleans, dates, or errors) below literal labels. A formula can support a suggestion with an empty or missing saved result. Vertical label/value pairs and merged headers above aligned text rows can also qualify. Alternating panels need populated saved values in aligned cells in both adjacent data rows. Roles remain tentative. No candidates does not establish absence of tables. Inspect/find/read remain available for all original evidence.".into()],
        candidates,
        sheet_contexts,
    };
    let (bytes, encoded) = count_json_bytes(&response, usize::MAX);
    encoded?;
    check_inference(
        "output bytes",
        bytes.saturating_add(1),
        options.max_output_bytes,
    )?;
    Ok((response, layouts))
}

fn inference_json_size(value: &impl Serialize, limit: usize) -> Result<usize, TableError> {
    let (bytes, encoded) = count_json_bytes(value, limit);
    check_inference("sheet context bytes", bytes, limit)?;
    encoded?;
    Ok(bytes)
}

fn sheet_context(
    workbook: &Workbook,
    sheet: &Sheet,
    candidates: &[TableCandidate],
) -> SheetContext {
    let mut observed = None;
    let mut unclassified = None;
    let mut unclassified_cell_count = 0;
    let mut unclassified_merge_count = 0;
    let outside_candidates = |range: CellRange| {
        !candidates
            .iter()
            .any(|candidate| candidate.source.range.contains_range(range))
    };
    for cell in &sheet.cells {
        let range = CellRange::single(cell.address);
        extend_bounds(&mut observed, range);
        if outside_candidates(range) {
            extend_bounds(&mut unclassified, range);
            unclassified_cell_count += 1;
        }
    }
    for merge in &sheet.merges {
        extend_bounds(&mut observed, merge.range);
        if outside_candidates(merge.range) {
            extend_bounds(&mut unclassified, merge.range);
            unclassified_merge_count += 1;
        }
    }
    SheetContext {
        sheet_id: sheet.id.clone(),
        sheet_name: sheet.name.clone(),
        sheet_visibility: sheet.visibility,
        inspection_range: observed.map(|range| workbook.source_ref(&sheet.id, range)),
        unclassified_bounds: unclassified.map(|range| workbook.source_ref(&sheet.id, range)),
        stored_cell_count: sheet.cells.len(),
        merged_range_count: sheet.merges.len(),
        unclassified_cell_count,
        unclassified_merge_count,
        guidance: "Bounds are envelopes of extracted stored cells and merge extents, not confirmed tables. Unclassified bounds may include gaps and overlap candidates. Inspect/read inspection_range as a full observed-sheet fallback that includes complete merge extents (use it when unclassified bounds clip merges), using smaller ranges for large sheets; context such as dates may be outside candidates. Missing bounds do not establish an empty original sheet; consult extraction coverage.".into(),
    }
}

fn extend_bounds(bounds: &mut Option<CellRange>, range: CellRange) {
    *bounds = Some(bounds.map_or(range, |previous| previous.envelope(range)));
}

struct Headers<'a> {
    row: u32,
    cells: Vec<&'a Cell>,
    reason: &'static str,
    paired_column: Option<u32>,
}

// Extra layouts need structural evidence; arbitrary all-text lists stay unclassified.
fn structural_headers<'a>(
    sheet: &Sheet,
    rows: &BTreeMap<u32, Vec<&'a Cell>>,
) -> Option<Headers<'a>> {
    let (&first, top) = rows.first_key_value()?;
    let is_label = |cell: &&Cell| literal_text(cell).is_some_and(|s| !is_context_marker(s));
    // A horizontal merged header, with at least two aligned text record rows,
    // distinguishes this case from an unstructured list of text labels.
    let horizontal_anchors: BTreeSet<_> = sheet
        .merges
        .iter()
        .filter(|m| m.range.end().column() > m.anchor.column())
        .map(|m| m.anchor)
        .collect();
    for (&row, cells) in rows {
        if cells.len() >= 2
            && cells.iter().all(is_label)
            && cells
                .iter()
                .any(|c| horizontal_anchors.contains(&c.address))
            && (1..=2).all(|offset| {
                rows.get(&(row + offset)).is_some_and(|below| {
                    cells.iter().all(|label| {
                        below
                            .binary_search_by_key(&label.address.column(), |c| c.address.column())
                            .ok()
                            .is_some_and(|i| literal_text(below[i]).is_some())
                    })
                })
            })
        {
            return Some(Headers {
                row,
                cells: cells.clone(),
                reason: "A merged header above aligned text records suggests a text-table header; the role remains tentative.",
                paired_column: None,
            });
        }
    }
    let mut pairs = Vec::new();
    let mut column = None;
    let mut previous_row = None;
    for (&row, cells) in rows {
        let pair = cells.windows(2).find(|pair| {
            is_label(&pair[0])
                && pair[1].address.column() == pair[0].address.column() + 1
                && is_data_evidence(pair[1])
        });
        let pair = pair?;
        if column.is_some_and(|c| c != pair[0].address.column())
            || previous_row.is_some_and(|r| row != r + 1)
        {
            return None;
        }
        column = Some(pair[0].address.column());
        previous_row = Some(row);
        pairs.push(pair[0]);
    }
    if pairs.len() < 3 {
        return None;
    }
    // A label above a merged literal value in the preceding column is part of
    // the same panel (for example Country / rank / metric-value rows).
    for cell in top {
        if is_label(cell)
            && !pairs.iter().any(|p| p.address == cell.address)
            && sheet.merges.iter().any(|m| {
                m.anchor.row() == first + 1
                    && m.anchor.column() == cell.address.column()
                    && rows.get(&(first + 1)).is_some_and(|r| {
                        r.iter()
                            .any(|c| c.address == m.anchor && literal_text(c).is_some())
                    })
            })
        {
            pairs.push(*cell);
        }
    }
    pairs.sort_by_key(|c| c.address);
    Some(Headers {
        row: first,
        cells: pairs,
        reason: "Successive literal labels beside aligned stored formulas or typed saved values suggest a vertical form panel. Roles and boundaries remain tentative.",
        paired_column: column,
    })
}

fn infer_block(
    workbook: &Workbook,
    sheet: &Sheet,
    sheet_cells: &SheetCells<'_>,
    row_visibility: &RowVisibility,
    block: &[&Cell],
    options: &TableOptions,
    label_budget: &mut usize,
) -> Result<Option<(TableCandidate, HeaderLayout)>, TableError> {
    let range = block
        .iter()
        .map(|cell| CellRange::single(cell.address))
        .reduce(CellRange::envelope)
        .expect("nonempty block");
    let (min_row, min_col) = (range.start().row(), range.start().column());
    let (max_row, max_col) = (range.end().row(), range.end().column());
    let source = workbook.source_ref(&sheet.id, range);
    let mut row_cells = BTreeMap::<u32, Vec<&Cell>>::new();
    for cell in block {
        row_cells.entry(cell.address.row()).or_default().push(cell);
    }
    for cells in row_cells.values_mut() {
        cells.sort_by_key(|cell| cell.address.column());
    }
    // Prefer literal headers with numeric/boolean/date/error/formula evidence
    // below. Structural fallback rules still leave arbitrary text lists alone.
    let mut last_data_row = BTreeMap::<u32, u32>::new();
    let mut first_typed_row = u32::MAX;
    for cell in block.iter().copied().filter(|cell| is_data_evidence(cell)) {
        first_typed_row = first_typed_row.min(cell.address.row());
        last_data_row
            .entry(cell.address.column())
            .and_modify(|row| *row = (*row).max(cell.address.row()))
            .or_insert(cell.address.row());
    }
    let header = row_cells.iter().find(|(row, cells)| {
        if cells.len() < 2 {
            return false;
        }
        let mut has_total = false;
        let mut supported = 0;
        for cell in cells.iter() {
            let Some(text) = literal_text(cell) else {
                return false;
            };
            let label = text.trim().to_ascii_lowercase();
            if explicit_unit(&label).is_some() || is_note_marker(&label) {
                return false;
            }
            if is_total_marker(&label) {
                has_total = true;
            } else if last_data_row
                .get(&cell.address.column())
                .is_some_and(|last| *last > **row)
            {
                supported += 1;
            }
        }
        // "Total" can name a column. Only relax the marker rule above all
        // data, with two other independently supported header columns.
        if has_total {
            supported >= 2 && **row < first_typed_row
        } else {
            supported > 0
        }
    });
    let Headers {
        row: header_row,
        cells: header_cells,
        reason: header_reason,
        paired_column,
    } = if let Some((&row, cells)) = header {
        Headers {
            row,
            cells: cells.clone(),
            reason: "Literal labels above stored formulas or typed saved values suggest a tentative header.",
            paired_column: None,
        }
    } else if let Some(headers) = structural_headers(sheet, &row_cells) {
        headers
    } else {
        return Ok(None);
    };
    let signature: Vec<(u32, &str)> = header_cells
        .iter()
        .map(|cell| (cell.address.column(), literal_text(cell).unwrap()))
        .collect();
    *label_budget = label_budget
        .saturating_add(sheet.name.len())
        .saturating_add(sheet.id.len())
        .saturating_add(1024);
    check_inference(
        "suggestion payload bytes",
        *label_budget,
        options.max_output_bytes,
    )?;
    let candidate_cells = sheet_cells.in_range(min_row..=max_row, min_col..=max_col);
    let mut candidate = TableCandidate {
        source: source.clone(), preview_range: None, preview_omitted_stored_cells: 0, preview_omitted_formulas: 0,
        sheet_name: sheet.name.clone(), sheet_visibility: sheet.visibility,
        uncertainty: vec![BOUNDARY_UNCERTAINTY.into(), "Suggestions use extracted supported evidence only; consult extraction coverage before treating absent evidence as absent workbook content.".into()],
        headers: Vec::new(), repeated_headers: Vec::new(), titles: Vec::new(), units: Vec::new(),
        totals: Vec::new(), notes: Vec::new(), merged_headers: Vec::new(), conflicting_units: false,
        contains_hidden_rows: row_visibility.hidden_count(range) != 0,
        contains_hidden_columns: sheet.columns.iter().any(|column| column.hidden && column.first <= max_col && min_col <= column.last),
        stored_cell_count: candidate_cells.clone().count(),
    };
    let mut supporting_data = BTreeMap::<u32, CellAddress>::new();
    for cell in block
        .iter()
        .copied()
        .filter(|cell| cell.address.row() > header_row && is_data_evidence(cell))
    {
        supporting_data
            .entry(cell.address.column())
            .or_insert(cell.address);
    }
    for cell in &header_cells {
        let mut header = suggestion(
            workbook,
            sheet,
            cell,
            SuggestionKind::Header,
            header_reason,
            options,
            label_budget,
        )?;
        let support = if paired_column == Some(cell.address.column()) {
            row_cells[&cell.address.row()]
                .iter()
                .find(|other| other.address.column() == cell.address.column() + 1)
                .map(|other| other.address)
        } else {
            supporting_data
                .get(&cell.address.column())
                .or_else(|| supporting_data.values().next())
                .copied()
        };
        if let Some(address) = support {
            header
                .sources
                .push(workbook.source_ref(&sheet.id, CellRange::single(address)));
        }
        candidate.headers.push(header);
    }
    let first_data_row = supporting_data.values().map(|address| address.row()).min();
    // Union parent column intervals once; never scan every merge for each label.
    let primary_columns: BTreeSet<_> = signature.iter().map(|(column, _)| *column).collect();
    let mut parents: Vec<(u32, u32)> = sheet
        .merges
        .iter()
        .filter(|merge| {
            merge.anchor.row() == header_row && primary_columns.contains(&merge.anchor.column())
        })
        .map(|merge| (merge.range.start().column(), merge.range.end().column()))
        .collect();
    parents.sort_unstable();
    let mut parent_spans: Vec<(u32, u32)> = Vec::new();
    for (start, end) in parents {
        if let Some(previous) = parent_spans.last_mut().filter(|last| start <= last.1 + 1) {
            previous.1 = previous.1.max(end);
        } else {
            parent_spans.push((start, end));
        }
    }
    let mut panel_header_row = header_row;
    let mut panel_columns = primary_columns.clone();
    let mut layout = HeaderLayout {
        paired_column,
        primary_row: header_row,
        panel_starts: BTreeMap::new(),
    };
    for (&row, cells) in &row_cells {
        if row <= header_row {
            continue;
        }
        let repeats_header = cells.len() == signature.len()
            && cells.iter().zip(&signature).all(|(cell, &(column, text))| {
                cell.address.column() == column && literal_text(cell) == Some(text)
            });
        if repeats_header {
            for cell in cells {
                let mut repeated = suggestion(
                    workbook,
                    sheet,
                    cell,
                    SuggestionKind::RepeatedHeader,
                    "These literal labels repeat the suggested header. The original row is retained.",
                    options,
                    label_budget,
                )?;
                let original = CellAddress::new(header_row, cell.address.column()).unwrap();
                repeated
                    .sources
                    .push(workbook.source_ref(&sheet.id, CellRange::single(original)));
                candidate.repeated_headers.push(repeated);
            }
            panel_header_row = row;
            layout.panel_starts.insert(row, header_row);
            panel_columns = primary_columns.clone();
            continue;
        }
        let labels_only = cells.len() >= 2
            && cells
                .iter()
                .all(|cell| literal_text(cell).is_some_and(|text| !is_context_marker(text)));
        if !labels_only {
            continue;
        }
        // A second header tier is supported by an observed spanning parent,
        // before the first data row. No values are propagated through merges.
        let merged_tier = first_data_row.is_some_and(|first| row < first)
            && cells.iter().all(|cell| {
                let column = cell.address.column();
                let index = parent_spans.partition_point(|(start, _)| *start <= column);
                index > 0 && column <= parent_spans[index - 1].1
            });
        // Alternating label/value panels are a different layout from ordinary
        // rows of records. Require immediately adjacent, aligned saved data on
        // both sides and an already observed header/value pair.
        let follows_panel_data = row == panel_header_row.saturating_add(2)
            && row_cells.get(&(row - 1)).is_some_and(|previous| {
                previous.iter().any(|cell| {
                    is_data_evidence(cell)
                        && has_populated_saved_value(cell)
                        && panel_columns.contains(&cell.address.column())
                })
            });
        if !merged_tier && !follows_panel_data {
            continue;
        }
        let label_columns: BTreeSet<_> = cells.iter().map(|cell| cell.address.column()).collect();
        let aligned_next: BTreeMap<_, _> = row_cells
            .get(&row.saturating_add(1))
            .into_iter()
            .flatten()
            .filter(|data| {
                is_data_evidence(data)
                    && has_populated_saved_value(data)
                    && label_columns.contains(&data.address.column())
            })
            .map(|data| (data.address.column(), *data))
            .collect();
        let continues_records = row_cells.get(&(row + 2)).is_some_and(|following| {
            following.iter().any(|data| {
                aligned_next.contains_key(&data.address.column())
                    && is_data_evidence(data)
                    && has_populated_saved_value(data)
            })
        });
        let alternating_panel =
            follows_panel_data && !aligned_next.is_empty() && !continues_records;
        if !merged_tier && !alternating_panel {
            continue;
        }
        let why = if merged_tier {
            "Literal labels beneath a merged parent and above stored formulas or typed saved values suggest a tentative second header tier."
        } else {
            "Alternating literal-label and saved-data rows suggest another form header panel; all-text data rows can resemble labels, so the role is tentative."
        };
        for cell in cells {
            let mut item = suggestion(
                workbook,
                sheet,
                cell,
                SuggestionKind::Header,
                why,
                options,
                label_budget,
            )?;
            if let Some(data) = aligned_next
                .get(&cell.address.column())
                .or_else(|| aligned_next.values().next())
            {
                item.sources
                    .push(workbook.source_ref(&sheet.id, CellRange::single(data.address)));
            }
            candidate.headers.push(item);
        }
        if alternating_panel {
            panel_header_row = row;
            layout.panel_starts.insert(row, row);
            panel_columns = label_columns;
        }
    }
    // Context belongs to this column span, within the requested nearby rows.
    // A label may legitimately be suggested for multiple adjacent candidates;
    // this does not assert its effective scope.
    let context: Vec<&Cell> = sheet_cells
        .in_range(
            min_row.saturating_sub(options.nearby_rows)
                ..=max_row.saturating_add(options.nearby_rows),
            min_col..=max_col,
        )
        .filter(|cell| is_meaningful(cell))
        .collect();
    let mut context_row_counts = BTreeMap::<u32, usize>::new();
    for cell in &context {
        *context_row_counts.entry(cell.address.row()).or_default() += 1;
    }
    for cell in context {
        let Some(text) = literal_text(cell) else {
            continue;
        };
        let normalized = text.trim().to_ascii_lowercase();
        let (kind, why) = if is_unit_marker(&normalized) {
            (
                SuggestionKind::Unit,
                "Literal unit marker only; its scope and interpretation are unverified.",
            )
        } else if is_note_marker(&normalized) {
            (
                SuggestionKind::Note,
                "Literal note marker nearby; relevance and scope are unverified. Notes are retained.",
            )
        } else if range.contains(cell.address) && is_total_marker(&normalized) {
            (
                SuggestionKind::Total,
                "Literal total marker only; no arithmetic or row-exclusion rule is inferred. This row is retained.",
            )
        } else if cell.address.row() < header_row
            && context_row_counts.get(&cell.address.row()) == Some(&1)
        {
            (
                SuggestionKind::Title,
                "A solitary literal label above the suggested header may be a title; relevance is unverified.",
            )
        } else {
            continue;
        };
        let item = suggestion(workbook, sheet, cell, kind, why, options, label_budget)?;
        match kind {
            SuggestionKind::Title => candidate.titles.push(item),
            SuggestionKind::Unit => candidate.units.push(item),
            SuggestionKind::Total => candidate.totals.push(item),
            SuggestionKind::Note => candidate.notes.push(item),
            _ => unreachable!(),
        }
    }
    candidate.conflicting_units = distinct_unit_count(&candidate.units) > 1;
    if candidate.conflicting_units {
        candidate.uncertainty.push("Multiple distinct literal unit labels were found. Their scopes may differ; no effective unit is selected.".into());
    }
    let suggested_cells: BTreeSet<CellAddress> = candidate
        .headers
        .iter()
        .chain(candidate.titles.iter())
        .filter_map(|item| item.sources.first().map(|source| source.range.start()))
        .collect();
    for merge in &sheet.merges {
        if suggested_cells.contains(&merge.anchor) {
            candidate.merged_headers.push(MergedHeaderRelationship {
                range: workbook.source_ref(&sheet.id, merge.range),
                anchor: workbook.source_ref(&sheet.id, CellRange::single(merge.anchor)),
                uncertainty: vec!["Merge membership is observed metadata; the anchor's header/title role is tentative. Covered cells are not populated.".into()],
            });
        }
    }
    set_candidate_preview(workbook, sheet, candidate_cells, &mut candidate, options)?;
    Ok(Some((candidate, layout)))
}

fn has_populated_saved_value(cell: &Cell) -> bool {
    let value = cell
        .formula
        .as_ref()
        .map_or(cell.stored.value.as_ref(), |formula| {
            formula.cache.value.as_ref()
        });
    match value {
        None | Some(CellValue::Blank) => false,
        Some(CellValue::String(text)) => !text.trim().is_empty(),
        _ => true,
    }
}

fn set_candidate_preview<'a>(
    workbook: &Workbook,
    sheet: &Sheet,
    cells: impl Iterator<Item = &'a Cell> + Clone,
    candidate: &mut TableCandidate,
    options: &TableOptions,
) -> Result<(), TableError> {
    let mut bounds = None;
    for cell in cells.clone() {
        if has_populated_saved_value(cell) {
            extend_bounds(&mut bounds, CellRange::single(cell.address));
        }
    }
    // Close intersecting merge geometry, with a work cap for pathological chains.
    // No dense worksheet rectangle is allocated or enumerated.
    let mut visits = 0usize;
    loop {
        let previous = bounds;
        for merge in &sheet.merges {
            visits = visits.saturating_add(1);
            check_inference("preview merge visits", visits, options.max_scanned_cells)?;
            if bounds.is_some_and(|range| range.intersects(merge.range)) {
                extend_bounds(&mut bounds, merge.range);
            }
        }
        if previous == bounds {
            break;
        }
    }
    for cell in cells {
        if !bounds.is_some_and(|range| range.contains(cell.address)) {
            candidate.preview_omitted_stored_cells += 1;
            candidate.preview_omitted_formulas += usize::from(cell.formula.is_some());
        }
    }
    candidate.preview_range = bounds.map(|range| workbook.source_ref(&sheet.id, range));
    if candidate.preview_omitted_stored_cells != 0 {
        candidate.uncertainty.push("The preview encloses nonempty saved values and complete merges. Stored records outside it, including empty or missing formula caches, remain available through the full source range.".into());
    }
    Ok(())
}

fn suggestion(
    workbook: &Workbook,
    sheet: &Sheet,
    cell: &Cell,
    kind: SuggestionKind,
    why: &str,
    options: &TableOptions,
    label_budget: &mut usize,
) -> Result<Suggestion, TableError> {
    let text = literal_text(cell).unwrap();
    check_inference("label bytes", text.len(), options.max_label_bytes)?;
    // Include source and uncertainty overhead before cloning labels. This
    // bounds intermediate allocation; exact serialized bytes are checked last.
    *label_budget = label_budget
        .saturating_add(text.len())
        .saturating_add(sheet.id.len())
        .saturating_add(why.len())
        .saturating_add(192);
    check_inference(
        "suggestion payload bytes",
        *label_budget,
        options.max_output_bytes,
    )?;
    Ok(Suggestion {
        kind,
        text: text.into(),
        sources: vec![workbook.source_ref(&sheet.id, CellRange::single(cell.address))],
        uncertainty: vec![why.into()],
    })
}

fn literal_text(cell: &Cell) -> Option<&str> {
    if cell.formula.is_some() {
        return None;
    }
    match &cell.stored.value {
        Some(CellValue::String(text)) if !text.trim().is_empty() => Some(text),
        _ => None,
    }
}

fn is_meaningful(cell: &Cell) -> bool {
    cell.formula.is_some()
        || match &cell.stored.value {
            None | Some(CellValue::Blank) => false,
            Some(CellValue::String(text)) => !text.trim().is_empty(),
            _ => true,
        }
}

fn is_data_evidence(cell: &Cell) -> bool {
    cell.formula.is_some()
        || matches!(
            cell.stored.value,
            Some(
                CellValue::Number(_)
                    | CellValue::Boolean(_)
                    | CellValue::Date(_)
                    | CellValue::Error(_)
            )
        )
}

fn explicit_unit(text: &str) -> Option<&str> {
    let text = text.trim();
    [
        "단위:",
        "단위 :",
        "금액 단위:",
        "금액 단위 :",
        "unit:",
        "unit :",
        "(단위:",
        "(단위 :",
    ]
    .iter()
    .find_map(|prefix| {
        text.get(..prefix.len())
            .filter(|start| start.eq_ignore_ascii_case(prefix))
            .map(|_| &text[prefix.len()..])
    })
    .map(|unit| unit.trim().trim_end_matches(')').trim())
    .filter(|unit| !unit.is_empty())
}

fn literal_unit(text: &str) -> Option<&str> {
    if let Some(unit) = explicit_unit(text) {
        return Some(unit);
    }
    let (_, unit) = text.trim().strip_suffix(')')?.rsplit_once('(')?;
    ["원", "천원", "백만원", "%"]
        .contains(&unit)
        .then_some(unit)
}

fn is_unit_marker(text: &str) -> bool {
    literal_unit(text).is_some()
}

fn distinct_unit_count(units: &[Suggestion]) -> usize {
    units
        .iter()
        .filter_map(|unit| literal_unit(&unit.text))
        .collect::<BTreeSet<_>>()
        .len()
}

fn is_note_marker(text: &str) -> bool {
    [
        "주:", "주 :", "비고:", "비고 :", "참고:", "참고 :", "note:", "note :",
    ]
    .iter()
    .any(|prefix| text.starts_with(prefix))
}
fn is_total_marker(text: &str) -> bool {
    [
        "합계",
        "소계",
        "총계",
        "총합",
        "total",
        "subtotal",
        "grand total",
    ]
    .contains(&text)
}
fn is_context_marker(text: &str) -> bool {
    let normalized = text.trim().to_ascii_lowercase();
    explicit_unit(&normalized).is_some()
        || is_note_marker(&normalized)
        || is_total_marker(&normalized)
}

fn contiguous_groups(values: impl Iterator<Item = u32>) -> Vec<(u32, u32)> {
    let mut groups: Vec<(u32, u32)> = Vec::new();
    for value in values {
        match groups.last_mut() {
            Some((_, last)) if last.saturating_add(1) == value => *last = value,
            _ => groups.push((value, value)),
        }
    }
    groups
}

fn check_inference(resource: &'static str, actual: usize, limit: usize) -> Result<(), TableError> {
    if actual > limit {
        Err(TableError::InferenceBudget {
            resource,
            actual,
            limit,
        })
    } else {
        Ok(())
    }
}
