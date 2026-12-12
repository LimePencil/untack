//! A second, human-readable projection. Never modify the cited text or its offsets.
use super::{
    AnnotationSelection, CellRange, ExtractionStatus, Fragment, Sheet, SheetSource,
    SheetVisibility, Span, Workbook,
};
use crate::model::CellValue;
use crate::tables::{TableCandidate, TableOptions, suggest_chunk_tables};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

pub(super) struct SheetContext {
    tables: Option<Vec<Table>>,
    limited: bool,
}

struct Table {
    bounds: CellRange,
    labels: Vec<Label>,
    conflicting_units: bool,
    ambiguous_columns: bool,
    header_rows: BTreeSet<u32>,
    repeats: Vec<(CellRange, CellRange)>,
}

struct Label {
    role: &'static str,
    range: CellRange,
    text: String,
}

impl SheetContext {
    pub(super) fn new(
        workbook: &Workbook,
        sheet: &Sheet,
        selection: &AnnotationSelection<'_>,
        stored: &super::OrderedCells<'_>,
    ) -> Self {
        let options = TableOptions {
            sheet_id: Some(sheet.id.clone()),
            ..TableOptions::default()
        };
        // Discovery has independent scan and payload limits. Even if it cannot
        // finish, the original records and their coordinates are still useful.
        let limited = sheet.cells.len() > options.max_scanned_cells;
        let tables = suggest_chunk_tables(workbook, &options, stored)
            .ok()
            .map(|response| {
                let panels: Vec<_> = response.candidates.iter().map(|t| t.source.range).collect();
                let mut tables: Vec<_> = response
                    .candidates
                    .into_iter()
                    .filter_map(|candidate| Table::selected(candidate, selection, &panels))
                    .collect();
                if !limited {
                    add_vertical_merges(sheet, selection, &mut tables, &options);
                }
                tables
            });
        Self { tables, limited }
    }

    pub(super) fn render(&self, source: SheetSource<'_>, cells: &[Span<'_>], text: &str) -> String {
        let mut out = heading(source);
        if let Some(tables) = &self.tables {
            if self.limited {
                out.push_str(" [table hints limited to A1:DX128]");
            }
            // Bound repeated hints independently of source values. Never
            // truncate an individual label or a cell to fit this allowance.
            let present: BTreeSet<_> = cells
                .iter()
                .map(|c| (c.address.row(), c.address.column()))
                .collect();
            let limit = out.len() + text.len().clamp(1024, 4096);
            for table in tables {
                if !table.write_labels(&mut out, cells, &present, limit) {
                    out.push_str(" [more labels omitted]");
                    break;
                }
            }
        } else {
            out.push_str(" [table hints unavailable]");
        }
        // A gap, including an excluded hidden column, starts a new run.
        for run in cells.chunk_by(|a, b| {
            a.address.row() == b.address.row() && a.address.column() + 1 == b.address.column()
        }) {
            // A repeated heading such as "H2" under two years is not
            // enough to identify the right value by counting tabs.
            let needs_addresses = || {
                self.tables.iter().flatten().any(|table| {
                    (table.ambiguous_columns
                        && run.iter().any(|c| table.bounds.contains(c.address)))
                        || (run.len() >= 5
                            && table.bounds.contains(run[0].address)
                            && table.header_rows.contains(&run[0].address.row()))
                })
            };
            if run.len() > 1 && (Span::needs_addresses(run, text) || needs_addresses()) {
                for (index, cell) in run.iter().enumerate() {
                    let sep = if index == 0 { '\n' } else { '\t' };
                    write!(out, "{sep}{}=", cell.address).unwrap();
                    cell.write_context(&mut out, text);
                }
                continue;
            }
            write!(out, "\n{}", run[0].address).unwrap();
            if run.len() > 1 {
                write!(out, ":{}", run[run.len() - 1].address).unwrap();
            }
            for cell in run {
                out.push('\t');
                cell.write_context(&mut out, text);
            }
        }
        out
    }
}

// Keep a vertical category with later rows of its table. Only cite observed
// geometry, never fill covered cells or infer a label from the previous row.
fn add_vertical_merges(
    sheet: &Sheet,
    selection: &AnnotationSelection<'_>,
    tables: &mut [Table],
    options: &TableOptions,
) {
    if tables.is_empty() {
        return;
    }
    let ranges: BTreeMap<_, _> = sheet
        .merges
        .iter()
        .filter_map(|merge| {
            let start = merge.anchor;
            let end = merge.range.end();
            if start.column() != end.column() || start.row() >= end.row() {
                return None;
            }
            let hidden = selection.cell(start)?;
            if hidden.row || hidden.column {
                return None;
            }
            let range = match selection.range {
                Some(r) => r.intersection(merge.range)?,
                None => merge.range,
            };
            (!range.is_single()).then_some((start, range))
        })
        .collect();
    if ranges.is_empty() {
        return;
    }
    let mut remaining = options.max_output_bytes;
    let labeled: BTreeSet<_> = tables
        .iter()
        .flat_map(|t| t.labels.iter().map(|l| l.range.start()))
        .collect();
    for cell in &sheet.cells {
        let Some(&range) = ranges.get(&cell.address) else {
            continue;
        };
        let Some(CellValue::String(text)) = &cell.stored.value else {
            continue;
        };
        if cell.formula.is_some()
            || text.len() > options.max_label_bytes
            || text.trim().is_empty()
            || labeled.contains(&cell.address)
        {
            continue;
        }
        if let Some(table) = tables
            .iter_mut()
            .find(|t| t.bounds.contains(range.start()) && t.bounds.contains(range.end()))
        {
            // Bound the additional owned strings independently of discovery.
            let Some(left) = remaining.checked_sub(text.len()) else {
                break;
            };
            remaining = left;
            table.labels.push(Label {
                role: "merge",
                range,
                text: text.clone(),
            });
        }
    }
}

impl Table {
    fn selected(
        table: TableCandidate,
        selection: &AnnotationSelection<'_>,
        panels: &[CellRange],
    ) -> Option<Self> {
        let full = table.source.range;
        let bounds = match selection.range {
            Some(range) => full.intersection(range)?,
            None => full,
        };
        let header_cells: BTreeSet<_> = table
            .headers
            .iter()
            .chain(&table.repeated_headers)
            .map(|h| h.sources[0].range.start())
            .collect();
        // Only use repetitions within this panel. An equal header in a
        // separate table does not establish the same unit or meaning.
        let repeats = table
            .repeated_headers
            .iter()
            .filter_map(|item| {
                let repeat = item.sources.first()?.range;
                let original = item.sources.get(1)?.range;
                let hidden = selection.cell(repeat.start())?;
                (bounds.contains(repeat.start())
                    && bounds.contains(original.start())
                    && !hidden.row
                    && !hidden.column)
                    .then_some((original, repeat))
            })
            .collect();
        let mut labels = Vec::new();
        let mut visible_units = 0;
        for (role, items) in [
            ("title", table.titles),
            ("unit", table.units),
            ("header", table.headers),
            ("note", table.notes),
        ] {
            for item in items {
                // Only the first source is the literal label. Other sources
                // support the inference and must not supply replacement text.
                let anchor = item.sources[0].range.start();
                let Some(hidden) = selection.cell(anchor) else {
                    continue;
                };
                if hidden.row || hidden.column {
                    continue;
                }
                if role == "unit" {
                    visible_units += 1;
                }
                // Repeated headers can link units from a different panel.
                // Allow nearby titles/notes in a spacer, but never borrow a
                // label belonging to a different table.
                if !full.contains(anchor) && panels.iter().any(|p| p.contains(anchor)) {
                    continue;
                }
                // A column heading such as "금액(원)" already carries its unit.
                if role == "unit" && header_cells.contains(&anchor) {
                    continue;
                }
                let range = table
                    .merged_headers
                    .iter()
                    .find(|m| m.anchor.range.start() == anchor)
                    .and_then(|m| match selection.range {
                        Some(r) => r.intersection(m.range.range),
                        None => Some(m.range.range),
                    })
                    .unwrap_or_else(|| CellRange::single(anchor));
                labels.push(Label {
                    role,
                    range,
                    text: item.text,
                });
            }
        }
        let mut seen = BTreeSet::new();
        let ambiguous_columns = labels
            .iter()
            .filter(|l| l.role == "header")
            .any(|l| !seen.insert((l.range.start().row(), l.text.trim())));
        Some(Self {
            bounds,
            ambiguous_columns,
            header_rows: labels
                .iter()
                .filter(|l| l.role == "header")
                .map(|l| l.range.start().row())
                .collect(),
            labels,
            repeats,
            conflicting_units: table.conflicting_units && visible_units > 1,
        })
    }

    fn write_labels(
        &self,
        out: &mut String,
        cells: &[Span<'_>],
        present: &BTreeSet<(u32, u32)>,
        limit: usize,
    ) -> bool {
        let mut columns = BTreeSet::new();
        let mut rows = BTreeSet::new();
        for cell in cells
            .iter()
            .filter(|cell| self.bounds.contains(cell.address))
        {
            columns.insert(cell.address.column());
            rows.insert(cell.address.row());
        }
        if columns.is_empty() {
            return true;
        }
        let repeated: BTreeSet<_> = self
            .repeats
            .iter()
            .filter_map(|(original, repeat)| {
                let at = repeat.start();
                present
                    .contains(&(at.row(), at.column()))
                    .then_some(original.start())
            })
            .collect();
        let mut started = false;
        let mut previous = "";
        for label in &self.labels {
            let start = label.range.start();
            if label.role == "merge"
                && rows
                    .range(start.row()..=label.range.end().row())
                    .next()
                    .is_none()
            {
                continue;
            }
            if label.role == "header"
                && columns
                    .range(start.column()..=label.range.end().column())
                    .next()
                    .is_none()
            {
                continue;
            }
            if label.role == "header" && label.range.is_single() && repeated.contains(&start) {
                continue;
            }
            // An in-record label needs no second copy (including fragments).
            let local = present.contains(&(start.row(), start.column()));
            if local && label.range.is_single() && !self.conflicting_units {
                continue;
            }
            let before = out.len();
            if !started {
                write!(out, "\ntable? {}", self.bounds).unwrap();
                if self.conflicting_units {
                    out.push_str(" [conflicting units]");
                }
                started = true;
            }
            if previous != label.role {
                write!(out, " {}", label.role).unwrap();
                previous = label.role;
            }
            write!(out, " {}", label.range).unwrap();
            if !local {
                write!(out, "={:?}", label.text).unwrap();
            }
            if out.len() > limit {
                out.truncate(before);
                return false;
            }
        }
        true
    }
}

fn heading(source: SheetSource<'_>) -> String {
    let mut out = format!("sheet {:?}", source.sheet_name);
    match source.extraction_status {
        ExtractionStatus::CompleteForSupportedScope => (),
        ExtractionStatus::Partial => out.push_str(" [partial extraction]"),
        ExtractionStatus::Unsupported => out.push_str(" [unsupported]"),
        ExtractionStatus::Failed => out.push_str(" [failed extraction]"),
    }
    if source.sheet_visibility != SheetVisibility::Visible {
        out.push_str(" [hidden]");
    }
    out
}

pub(super) fn write_fragment(out: &mut String, fragment: &Option<Fragment>) {
    if let Some(f) = fragment {
        write!(
            out,
            "[bytes {}..{}/{}]",
            f.start_byte, f.end_byte, f.total_bytes
        )
        .unwrap();
    }
}

pub(super) fn annotation(
    source: SheetSource<'_>,
    kind: &str,
    range: Option<CellRange>,
    hidden: bool,
    text: &str,
    fragment: &Option<Fragment>,
) -> String {
    let mut out = heading(source);
    write!(out, "\n{kind}").unwrap();
    if let Some(range) = range {
        write!(out, " {range}").unwrap();
    }
    if hidden {
        out.push_str(" [hidden]");
    }
    write_fragment(&mut out, fragment);
    write!(out, "\t{text:?}").unwrap();
    out
}
