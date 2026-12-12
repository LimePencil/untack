//! A second, human-readable projection. Never modify the cited text or its offsets.
use super::{
    AnnotationSelection, CellRange, ExtractionStatus, Fragment, Sheet, SheetSource,
    SheetVisibility, Span, Workbook,
};
use crate::tables::{TableCandidate, TableOptions, suggest_tables};
use std::{collections::BTreeSet, fmt::Write};

pub(super) struct SheetContext {
    tables: Option<Vec<Table>>,
}

struct Table {
    bounds: CellRange,
    labels: Vec<Label>,
    conflicting_units: bool,
    ambiguous_columns: bool,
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
    ) -> Self {
        let options = TableOptions {
            sheet_id: Some(sheet.id.clone()),
            ..TableOptions::default()
        };
        // Discovery has independent scan and payload limits. Even if it cannot
        // finish, the original records and their coordinates are still useful.
        let tables = suggest_tables(workbook, &options).ok().map(|response| {
            let panels: Vec<_> = response.candidates.iter().map(|t| t.source.range).collect();
            response
                .candidates
                .into_iter()
                .filter_map(|candidate| Table::selected(candidate, selection, &panels))
                .collect()
        });
        Self { tables }
    }

    pub(super) fn render(&self, source: SheetSource<'_>, cells: &[Span<'_>], text: &str) -> String {
        let mut out = heading(source);
        if let Some(tables) = &self.tables {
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
                    table.ambiguous_columns && run.iter().any(|c| table.bounds.contains(c.address))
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
        for cell in cells
            .iter()
            .filter(|cell| self.bounds.contains(cell.address))
        {
            columns.insert(cell.address.column());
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
