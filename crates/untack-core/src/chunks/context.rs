//! A second, human-readable projection. Never modify the cited text or its offsets.
use super::{
    AnnotationSelection, CellAddress, CellRange, ExtractionStatus, Fragment, Sheet, SheetSource,
    SheetVisibility, Span, Workbook,
};
use crate::model::{CellValue, DetectedFormat};
use crate::tables::{HeaderLayout, TableCandidate, TableOptions, suggest_chunk_tables};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

pub(super) enum SheetContext {
    Tables { tables: Vec<Table>, limited: bool },
    FirstRow(BTreeMap<u32, (CellAddress, String)>),
    Unavailable,
}

pub(super) struct Table {
    bounds: CellRange,
    layout: HeaderLayout,
    labels: Vec<Label>,
    conflicting_units: bool,
    ambiguous_columns: bool,
    header_rows: BTreeSet<u32>,
    merge_anchors: BTreeSet<CellAddress>,
    single_headers: BTreeMap<u32, usize>,
    repeats: Vec<(CellRange, CellRange)>,
}

struct Label {
    role: &'static str,
    range: CellRange,
    spans_columns: bool,
    text: String,
}

impl SheetContext {
    pub(super) fn new(
        workbook: &Workbook,
        sheet: &Sheet,
        selection: &AnnotationSelection<'_>,
        stored: &super::OrderedCells<'_>,
    ) -> Self {
        if matches!(workbook.format, DetectedFormat::Csv | DetectedFormat::Tsv) {
            // Delimited fields have no types or merges to support table inference.
            let labels = sheet
                .cells
                .iter()
                .take_while(|c| c.address.row() == 1)
                .filter_map(|cell| {
                    let address = cell.address;
                    let hidden = selection.cell(address)?;
                    let Some(CellValue::String(value)) = &cell.stored.value else {
                        return None;
                    };
                    (!hidden.row
                        && !hidden.column
                        && value.len() <= 128
                        && value.trim_start().starts_with(char::is_alphabetic)
                        && !value.contains(char::is_control))
                    .then(|| (address.column(), (address, value.clone())))
                })
                .collect();
            return Self::FirstRow(labels);
        }
        let options = TableOptions {
            sheet_id: Some(sheet.id.clone()),
            ..TableOptions::default()
        };
        // Discovery has independent scan and payload limits. Even if it cannot
        // finish, the original records and their coordinates are still useful.
        let limited = sheet.cells.len() > options.max_scanned_cells;
        let tables =
            suggest_chunk_tables(workbook, &options, stored)
                .ok()
                .map(|(response, layouts)| {
                    let panels: Vec<_> =
                        response.candidates.iter().map(|t| t.source.range).collect();
                    let mut tables: Vec<_> = response
                        .candidates
                        .into_iter()
                        .zip(layouts)
                        .filter_map(|(candidate, layout)| {
                            Table::selected(candidate, layout, selection, &panels)
                        })
                        .collect();
                    if !limited {
                        add_vertical_merges(sheet, selection, &mut tables, &options);
                    }
                    tables
                });
        tables.map_or(Self::Unavailable, |tables| Self::Tables { tables, limited })
    }

    pub(super) fn render(&self, source: SheetSource<'_>, cells: &[Span<'_>], text: &str) -> String {
        let mut out = heading(source);
        Span::write_cache_status(cells, &mut out);
        if matches!(self, Self::Tables { limited: true, .. }) {
            out.push_str(" [table hints limited to A1:DX128]");
        }
        let mut merges = Vec::new();
        // Bound repeated hints independently of source values. Never
        // truncate an individual label or a cell to fit this allowance.
        let limit = out.len() + text.len().clamp(1024, 4096);
        let complete = match self {
            Self::Tables { tables, .. } => {
                let present = cells
                    .iter()
                    .map(|c| ((c.address.row(), c.address.column()), c))
                    .collect();
                tables
                    .iter()
                    .all(|t| t.write_labels(&mut out, &present, limit, &mut merges))
            }
            Self::FirstRow(labels) => write_first_row(&mut out, labels, cells, limit),
            Self::Unavailable => {
                out.push_str(" [table hints unavailable]");
                true
            }
        };
        let mut remaining = if complete {
            limit - out.len()
        } else {
            out.push_str(" [more labels omitted]");
            0
        };
        // A gap, including an excluded hidden column, starts a new run.
        let mut previous = None;
        for run in cells.chunk_by(|a, b| {
            a.address.row() == b.address.row() && a.address.column() + 1 == b.address.column()
        }) {
            let left = previous;
            previous = run.last().map(|c| c.address);
            // A repeated heading such as "H2" under two years is not
            // enough to identify the right value by counting tabs.
            let needs_addresses = || {
                self.tables().iter().any(|table| {
                    (table.ambiguous_columns
                        && run.iter().any(|c| table.bounds.contains(c.address)))
                        || (!table.merge_anchors.is_empty()
                            && run.iter().any(|c| table.merge_anchors.contains(&c.address)))
                        || (run.len() >= 5
                            && table.bounds.contains(run[0].address)
                            && table.header_rows.contains(&run[0].address.row()))
                })
            };
            // An isolated amount after a gap can be mistaken for its heading.
            if let [cell] = run
                && remaining > 0
                && cell.is_literal_number()
                && let Some(left) = left
                && let Some(header) = self.sparse_header(left, cell.address)
            {
                let before = out.len();
                header.write_reference(&mut out, cells);
                if let Some(rest) = remaining.checked_sub(out.len() - before) {
                    remaining = rest;
                    cell.write_context(&mut out, text);
                    write!(out, " (source cell {})", cell.address).unwrap();
                    continue;
                }
                out.truncate(before);
                out.push_str(" [more labels omitted]");
                remaining = 0;
            }
            let mixed_pair = Span::mixed_numeric_pair(run);
            let mut addressed = run.len() > 1
                && (mixed_pair || Span::needs_addresses(run, text) || needs_addresses());
            out.push('\n');
            if remaining > 0
                && !merges.is_empty()
                && run[0].can_link_merge(text)
                && let Some(anchor) = adjacent_anchor(&merges, run)
            {
                let before = out.len();
                write!(out, "[merged label {anchor}] ").unwrap();
                if let Some(rest) = remaining.checked_sub(out.len() - before) {
                    remaining = rest;
                    // Keep short runs explicit so the label's address is not
                    // mistaken for the address of the first data cell.
                    addressed |= run.len() <= 8;
                } else {
                    out.truncate(before);
                    out.push_str("[more labels omitted]\n");
                    remaining = 0;
                }
            }
            if addressed {
                for (index, cell) in run.iter().enumerate() {
                    if index > 0 {
                        out.push('\t');
                    }
                    write!(out, "{}=", cell.address).unwrap();
                    if mixed_pair && cell.is_literal_number() {
                        out.push_str("[literal number]");
                    }
                    cell.write_context(&mut out, text);
                }
                continue;
            }
            write!(out, "{}", run[0].address).unwrap();
            if run.len() > 1 {
                write!(out, ":{}", run[run.len() - 1].address).unwrap();
            }
            for cell in run {
                out.push('\t');
                cell.write_context(&mut out, text);
            }
        }
        Span::write_numeric_evidence(cells, text, &mut out);
        out
    }

    fn tables(&self) -> &[Table] {
        match self {
            Self::Tables { tables, .. } => tables,
            Self::FirstRow(_) | Self::Unavailable => &[],
        }
    }

    fn sparse_header(&self, left: CellAddress, at: CellAddress) -> Option<&Label> {
        if left.row() != at.row() {
            return None;
        }
        let table = self
            .tables()
            .iter()
            .find(|t| t.bounds.contains(left) && t.bounds.contains(at))?;
        let header = &table.labels[*table.single_headers.get(&at.column())?];
        let row = header.range.start().row();
        (row < at.row() && table.layout.panel(row) == table.layout.panel(at.row()))
            .then_some(header)
    }
}

// Only ranges actually cited in this chunk are eligible. Never expand a
// merge into a list of rows or link across a gap or an ambiguous overlap.
fn adjacent_anchor(merges: &[(CellRange, u32)], run: &[Span<'_>]) -> Option<CellAddress> {
    let at = run.first()?.address;
    let last = run.last()?.address.column();
    let mut hits = merges.iter().filter(|(range, table_end)| {
        last <= *table_end
            && range.start().column() + 1 == at.column()
            && range.start().row() < at.row()
            && at.row() <= range.end().row()
    });
    let first = hits.next()?.0.start();
    hits.next().is_none().then_some(first)
}

impl Label {
    fn write_merge_pair(&self, out: &mut String, header: &Label, limit: usize) -> bool {
        let before = out.len();
        write!(
            out,
            "\n[header?] {:?} (source cell {})\n[merged label] {:?} (source cell {}) through row {}",
            header.text,
            header.range.start(),
            self.text,
            self.range.start(),
            self.range.end().row()
        )
        .unwrap();
        if out.len() <= limit {
            return true;
        }
        // Fall back to the compact citation without a partial heading.
        out.truncate(before);
        false
    }

    // Keep each value next to its own citation. A fragmented header at
    // the beginning of a page must not reveal text from the previous page.
    fn write_reference(&self, out: &mut String, cells: &[Span<'_>]) {
        let at = self.range.start();
        out.push_str("\n[header?] ");
        if self.text.len() <= 32
            && !self.text.contains(['\n', '\r', '\t'])
            && !cells
                .first()
                .is_some_and(|c| c.address == at && c.is_fragment())
        {
            write!(out, "{:?} ", self.text).unwrap();
        }
        write!(out, "(source cell {at})\n[value] ").unwrap();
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
            table.merge_anchors.insert(range.start());
            table.labels.push(Label {
                role: "merge",
                range,
                spans_columns: false,
                text: text.clone(),
            });
        }
    }
}

fn write_first_row(
    out: &mut String,
    labels: &BTreeMap<u32, (CellAddress, String)>,
    cells: &[Span<'_>],
    limit: usize,
) -> bool {
    let mut columns: BTreeSet<_> = cells
        .iter()
        .filter(|c| c.address.row() != 1)
        .map(|c| c.address.column())
        .collect();
    for cell in cells.iter().take_while(|c| c.address.row() == 1) {
        if !cell.is_fragment() {
            columns.remove(&cell.address.column());
        }
    }
    for (index, (address, value)) in columns.iter().filter_map(|col| labels.get(col)).enumerate() {
        let before = out.len();
        if index == 0 {
            out.push_str("\nfirst row");
        }
        write!(out, " {address}={value:?}").unwrap();
        if out.len() > limit {
            out.truncate(before);
            return false;
        }
    }
    true
}

impl Table {
    fn selected(
        table: TableCandidate,
        layout: HeaderLayout,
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
        let repeats: Vec<_> = table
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
        for (role, mut items) in [
            ("title", table.titles),
            ("unit", table.units),
            ("header", table.headers),
            ("note", table.notes),
        ] {
            // Keep a merged column group next to its children. Each label
            // still cites its own source, even for a clipped selection.
            if role == "header" && !table.merged_headers.is_empty() {
                items.sort_by_key(|item| {
                    let at = item.sources[0].range.start();
                    (at.column(), at.row())
                });
            }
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
                let merged = table
                    .merged_headers
                    .iter()
                    .find(|m| m.anchor.range.start() == anchor)
                    .map(|m| m.range.range);
                let range = merged
                    .and_then(|full| match selection.range {
                        Some(r) => r.intersection(full),
                        None => Some(full),
                    })
                    .unwrap_or_else(|| CellRange::single(anchor));
                let role = if role == "header" && layout.paired_column == Some(anchor.column()) {
                    "row"
                } else {
                    role
                };
                labels.push(Label {
                    role,
                    range,
                    spans_columns: merged.is_some_and(|r| r.start().column() != r.end().column()),
                    text: item.text,
                });
            }
        }
        let mut seen = BTreeSet::new();
        let ambiguous_columns = labels
            .iter()
            .filter(|l| l.role == "header")
            .any(|l| !seen.insert((l.range.start().row(), l.text.trim())));
        // Only link a single header tier. A repeated or merged heading may
        // have a more local source or span multiple columns.
        let header_rows: BTreeSet<_> = labels
            .iter()
            .filter(|l| l.role == "header")
            .map(|l| l.range.start().row())
            .collect();
        let mut single_headers: BTreeMap<_, _> = labels
            .iter()
            .enumerate()
            .filter(|(_, l)| {
                header_rows.len() == 1
                    && repeats.is_empty()
                    && l.role == "header"
                    && l.range.is_single()
            })
            .map(|(index, l)| (l.range.start().column(), index))
            .collect();
        // Incomplete headings often describe a pivot group, not the
        // individual columns below it. Avoid promoting these to pairs.
        let width = bounds.end().column() - bounds.start().column() + 1;
        if ambiguous_columns || single_headers.len() != width as usize {
            single_headers.clear();
        }
        Some(Self {
            bounds,
            single_headers,
            merge_anchors: BTreeSet::new(),
            layout,
            ambiguous_columns,
            header_rows,
            labels,
            repeats,
            conflicting_units: table.conflicting_units && visible_units > 1,
        })
    }

    // On a continuation the covered column may have no stored cell at all.
    // Its header was therefore skipped by the ordinary column filter. Use
    // only one visible heading, never a parent spanning multiple columns
    // (even when the selection clipped it down to a single column).
    fn merge_header(&self, anchor: CellAddress) -> Option<&Label> {
        if !self.repeats.is_empty() {
            return None;
        }
        let mut candidates = self.labels.iter().filter(|l| {
            l.role == "header"
                && self.layout.panel(l.range.start().row()) == self.layout.panel(anchor.row())
                && l.range.start().column() <= anchor.column()
                && anchor.column() <= l.range.end().column()
        });
        let header = candidates.next()?;
        (!header.spans_columns
            && header.range.end().row() < anchor.row()
            && candidates.next().is_none())
        .then_some(header)
    }

    fn write_labels(
        &self,
        out: &mut String,
        present: &BTreeMap<(u32, u32), &Span<'_>>,
        limit: usize,
        merges: &mut Vec<(CellRange, u32)>,
    ) -> bool {
        let mut columns = BTreeSet::new();
        let mut rows = BTreeSet::new();
        for cell in present
            .values()
            .filter(|cell| self.bounds.contains(cell.address))
        {
            columns.insert((self.layout.panel(cell.address.row()), cell.address.column()));
            rows.insert(cell.address.row());
        }
        if columns.is_empty() {
            return true;
        }
        let complete_at = |address: CellAddress| {
            present
                .get(&(address.row(), address.column()))
                .is_some_and(|cell| !cell.is_fragment())
        };
        let repeated: BTreeSet<_> = self
            .repeats
            .iter()
            .filter_map(|(original, repeat)| {
                complete_at(repeat.start()).then_some(original.start())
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
            if label.role == "row" && !present.contains_key(&(start.row(), start.column() + 1)) {
                continue;
            }
            if label.role == "header" {
                let panel = self.layout.panel(start.row());
                let span = (panel, start.column())..=(panel, label.range.end().column());
                if columns.range(span).next().is_none()
                    || label.range.is_single() && repeated.contains(&start)
                {
                    continue;
                }
            }
            let at = present.get(&(start.row(), start.column()));
            let fragmented = at.is_some_and(|cell| cell.is_fragment());
            // Restore a split heading only when a value in this record
            // needs it. A fragment on its own retains its original bounds.
            let needs_heading = fragmented
                && (label.role == "row"
                    || label.role == "header"
                        && present.values().any(|cell| {
                            let at = cell.address;
                            self.bounds.contains(at)
                                && at.row() > label.range.end().row()
                                && start.column() <= at.column()
                                && at.column() <= label.range.end().column()
                                && self.layout.panel(at.row()) == self.layout.panel(start.row())
                        }));
            let local = at.is_some() && !needs_heading;
            let title_unit = (label.role == "title" && !fragmented)
                .then(|| title_unit(&label.text))
                .flatten();
            if local
                && label.range.is_single()
                && !self.conflicting_units
                && label.role != "unit"
                && title_unit.is_none()
            {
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
            if label.role == "merge"
                && !local
                && !columns.contains(&(self.layout.panel(start.row()), start.column()))
                && let Some(header) = self.merge_header(start)
                && label.write_merge_pair(out, header, limit)
            {
                previous = "";
            } else {
                if previous != label.role {
                    write!(out, " {}", label.role).unwrap();
                    previous = label.role;
                }
                if label.role == "merge" {
                    write!(out, " anchor {start}").unwrap();
                } else {
                    write!(out, " {}", label.range).unwrap();
                }
                if !local {
                    write!(out, "={:?}", label.text).unwrap();
                }
                if label.role == "merge" {
                    write!(out, " through row {}", label.range.end().row()).unwrap();
                }
                if let Some(unit) = title_unit {
                    write!(out, " [title unit {start}={unit:?}]").unwrap();
                }
            }
            if out.len() > limit {
                out.truncate(before);
                return false;
            }
            if label.role == "merge" && start.column() < self.bounds.end().column() && !fragmented {
                merges.push((label.range, self.bounds.end().column()));
            }
        }
        true
    }
}

// A unit in a title is evidence about that title, never a conversion or
// a claim that counts and percentages use the same scale.
fn title_unit(text: &str) -> Option<&str> {
    let (title, suffix) = text.trim().strip_suffix(')')?.rsplit_once('(')?;
    let (key, value) = suffix.split_once([':', '：'])?;
    let unit = value.trim();
    (!title.trim().is_empty()
        && (key.trim() == "단위" || key.trim().eq_ignore_ascii_case("unit"))
        && !unit.is_empty()
        && unit.len() <= 32
        && !unit.contains(['(', ')', '\n', '\r', '\t', ':', '：']))
    .then_some(unit)
}

fn heading(source: SheetSource<'_>) -> String {
    let mut out = format!("sheet {:?}", source.sheet_name);
    match source.format {
        DetectedFormat::OoxmlSpreadsheet => out.push_str(" [Office Open XML (OOXML)]"),
        DetectedFormat::XmlSpreadsheet2003 => out.push_str(" [Excel XML Spreadsheet 2003]"),
        DetectedFormat::HanCell2010Binary => out.push_str(" [HanCell Cell8]"),
        DetectedFormat::Biff8Spreadsheet => out.push_str(" [BIFF8 (Excel 97-2003)]"),
        DetectedFormat::BiffSpreadsheet => out.push_str(" [Excel BIFF]"),
        DetectedFormat::Csv
        | DetectedFormat::Tsv
        | DetectedFormat::OleCompound
        | DetectedFormat::ZipWithoutWorkbook
        | DetectedFormat::Unknown => (),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_pair_respects_exact_byte_limit_and_rolls_back_both_lines() {
        let header = Label {
            role: "header",
            range: "B5:B6".parse().unwrap(),
            spans_columns: false,
            text: "구분".into(),
        };
        let group = Label {
            role: "merge",
            range: "B14:B26".parse().unwrap(),
            spans_columns: false,
            text: "First\nSecond".into(),
        };
        let mut out = String::from("prefix");
        let expected = "prefix\n[header?] \"구분\" (source cell B5)\n[merged label] \"First\\nSecond\" (source cell B14) through row 26";
        assert!(!group.write_merge_pair(&mut out, &header, expected.len() - 1));
        assert_eq!(out, "prefix");
        assert!(group.write_merge_pair(&mut out, &header, expected.len()));
        assert_eq!(out, expected);
    }
}
