use super::*;
use crate::{
    address::{CellAddress, CellRange, MAX_COLUMNS, MAX_ROWS},
    limits::Limits,
    model::{
        Cell, FileHash, RowVisibility, RuleRanges, Sheet, SheetImage, SheetVisibility, SourceRef,
        Workbook,
    },
};
use std::{borrow::Borrow, collections::HashMap, ops::RangeInclusive, time::Instant};

#[derive(Clone, Copy)]
pub(super) struct QueryCitation<'a> {
    pub(super) file_hash: &'a FileHash,
    pub(super) sheet_id: Option<&'a str>,
    pub(super) range: Option<CellRange>,
}

impl QueryCitation<'_> {
    pub(super) fn into_owned(self) -> QuerySource {
        QuerySource {
            file_hash: self.file_hash.clone(),
            sheet_id: self.sheet_id.map(str::to_owned),
            range: self.range,
        }
    }
}

impl<'a> From<&'a SourceRef> for QueryCitation<'a> {
    fn from(source: &'a SourceRef) -> Self {
        Self {
            file_hash: &source.file_hash,
            sheet_id: Some(&source.sheet_id),
            range: Some(source.range),
        }
    }
}

pub(super) fn document_source(workbook: &Workbook) -> QueryCitation<'_> {
    QueryCitation {
        file_hash: &workbook.source.sha256,
        sheet_id: None,
        range: None,
    }
}

pub(super) fn sheet_source<'a>(
    workbook: &'a Workbook,
    sheet: &'a Sheet,
    range: Option<CellRange>,
) -> QueryCitation<'a> {
    QueryCitation {
        file_hash: &workbook.source.sha256,
        sheet_id: Some(&sheet.id),
        range,
    }
}

pub(super) fn cell_source<'a>(
    workbook: &'a Workbook,
    sheet: &'a Sheet,
    cell: &Cell,
) -> QueryCitation<'a> {
    sheet_source(workbook, sheet, Some(CellRange::single(cell.address)))
}

pub(crate) fn ordered_sheets(workbook: &Workbook) -> Vec<&Sheet> {
    let mut sheets: Vec<_> = workbook.sheets.iter().collect();
    sheets.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
    sheets
}

pub(crate) enum OrderedCells<'a> {
    Stored(&'a [Cell]),
    Reordered(Vec<&'a Cell>),
}

#[derive(Default)]
pub(crate) struct SheetQueryCache<'a> {
    sheets: HashMap<usize, CachedSheet<'a>>,
}

#[derive(Default)]
struct CachedSheet<'a> {
    cells: Option<OrderedCells<'a>>,
    visibility: Option<VisibilityIndex>,
}

impl<'a> SheetQueryCache<'a> {
    fn entry(&mut self, sheet: &'a Sheet) -> &mut CachedSheet<'a> {
        // Key by the borrowed sheet's identity, including for caller-edited models.
        self.sheets
            .entry(std::ptr::from_ref(sheet).addr())
            .or_default()
    }

    pub(crate) fn ordered(&mut self, sheet: &'a Sheet) -> &OrderedCells<'a> {
        self.entry(sheet)
            .cells
            .get_or_insert_with(|| OrderedCells::new(&sheet.cells))
    }

    pub(crate) fn ordered_with_visibility<E>(
        &mut self,
        sheet: &'a Sheet,
        mut check_time: impl FnMut() -> Result<(), E>,
    ) -> Result<(&OrderedCells<'a>, &VisibilityIndex), E> {
        let entry = self.entry(sheet);
        let visibility = match &mut entry.visibility {
            Some(visibility) => {
                check_time()?;
                visibility
            }
            missing @ None => missing.insert(VisibilityIndex::from_sheet(sheet, check_time)?),
        };
        let cells = entry
            .cells
            .get_or_insert_with(|| OrderedCells::new(&sheet.cells));
        Ok((cells, visibility))
    }
}

impl<'a> OrderedCells<'a> {
    pub(crate) fn new(cells: &'a [Cell]) -> Self {
        // Library callers can edit the normally row-ordered cell vector.
        if cells.is_sorted_by_key(|cell| cell.address) {
            return Self::Stored(cells);
        }
        let mut reordered: Vec<_> = cells.iter().collect();
        reordered.sort_by_key(|cell| cell.address);
        Self::Reordered(reordered)
    }

    pub(crate) fn iter(
        &self,
        rows: Option<RangeInclusive<u32>>,
    ) -> impl Iterator<Item = &'a Cell> + '_ {
        let (stored, reordered): (&'a [Cell], &[&'a Cell]) = match self {
            Self::Stored(cells) => (ordered_row_slice(cells, rows), &[]),
            Self::Reordered(cells) => (&[], ordered_row_slice(cells, rows)),
        };
        stored.iter().chain(reordered.iter().copied())
    }

    // A find neighborhood spans at most 21 rows. Seek directly to the
    // requested columns in each row, including equal-address records.
    pub(super) fn neighbors(
        &self,
        anchor: CellAddress,
        radius: u32,
    ) -> impl Iterator<Item = &'a Cell> + '_ {
        let first = anchor.row().saturating_sub(radius).max(1);
        let last = (anchor.row() + radius).min(MAX_ROWS);
        let left = anchor.column().saturating_sub(radius);
        let right = anchor.column() + radius;
        let rows = if radius == 0 { 0..0 } else { first..last + 1 };
        rows.flat_map(move |row| {
            let (stored, reordered): (&'a [Cell], &[&'a Cell]) = match self {
                Self::Stored(cells) => (row_segment(cells, row, left, right), &[]),
                Self::Reordered(cells) => (&[], row_segment(cells, row, left, right)),
            };
            stored.iter().chain(reordered.iter().copied())
        })
        .filter(move |cell| cell.address != anchor)
    }
}

fn row_segment<T: Borrow<Cell>>(cells: &[T], row: u32, left: u32, right: u32) -> &[T] {
    let key = |cell: &T| {
        let at = cell.borrow().address;
        (at.row(), at.column())
    };
    let start = cells.partition_point(|cell| key(cell) < (row, left));
    let end = cells.partition_point(|cell| key(cell) <= (row, right));
    &cells[start..end]
}

fn ordered_row_slice<T: Borrow<Cell>>(cells: &[T], rows: Option<RangeInclusive<u32>>) -> &[T] {
    let Some(rows) = rows else { return cells };
    let first = cells.partition_point(|cell| cell.borrow().address.row() < *rows.start());
    let after_last = cells.partition_point(|cell| cell.borrow().address.row() <= *rows.end());
    &cells[first..after_last]
}

/// Returns the unique sheet whose exact name or ID matches `selector`, regardless of visibility.
///
/// Returns `unknown_sheet` when there are no matches and `ambiguous_sheet` when
/// multiple sheets match.
pub fn resolve_sheet<'a>(workbook: &'a Workbook, selector: &str) -> Result<&'a Sheet, QueryError> {
    SheetSelector::NameOrId(selector).resolve(workbook)
}

/// Choose whether an exact sheet selector can match original names or only stable IDs.
#[derive(Clone, Copy, Debug)]
pub enum SheetSelector<'a> {
    NameOrId(&'a str),
    Id(&'a str),
}

impl SheetSelector<'_> {
    /// Resolve a unique sheet regardless of visibility.
    pub fn resolve(self, workbook: &Workbook) -> Result<&Sheet, QueryError> {
        let mut matching = workbook.sheets.iter().filter(|sheet| match self {
            Self::NameOrId(selector) => sheet.id == selector || sheet.name == selector,
            Self::Id(id) => sheet.id == id,
        });
        let sheet = matching.next().ok_or_else(|| {
            let message = match self {
                Self::NameOrId(selector) => format!("no sheet has exact name or ID {selector:?}"),
                Self::Id(id) => format!("no sheet has exact ID {id:?}"),
            };
            QueryError::new("unknown_sheet", message)
        })?;
        if matching.next().is_some() {
            let message = match self {
                Self::NameOrId(_) => {
                    "sheet selector matches multiple sheets; use an unambiguous stable ID"
                }
                Self::Id(_) => "stable sheet ID matches multiple sheets",
            };
            return Err(QueryError::new("ambiguous_sheet", message));
        }
        Ok(sheet)
    }
}

pub(super) fn sheet_visible(sheet: &Sheet, options: &QueryOptions) -> bool {
    options.include_hidden || sheet.visibility == SheetVisibility::Visible
}

/// Select pictures in stored workbook and drawing order, optionally on a resolved sheet ID.
/// Requested picture IDs are checked against the whole workbook before filtering.
pub fn select_images<'a>(
    workbook: &'a Workbook,
    sheet_id: Option<&str>,
    ids: &[String],
    include_hidden: bool,
    limits: &Limits,
) -> Result<Vec<(&'a Sheet, &'a SheetImage)>, QueryError> {
    let started = Instant::now();
    let check_deadline = || check_time(started, limits.max_processing_millis);
    'requested: for id in ids {
        for sheet in &workbook.sheets {
            check_deadline()?;
            for image in &sheet.images {
                check_deadline()?;
                if image.id == *id {
                    continue 'requested;
                }
            }
        }
        return Err(QueryError::new(
            "unknown_image",
            format!("no image has ID {id:?}"),
        ));
    }

    let mut selected = Vec::new();
    for sheet in &workbook.sheets {
        check_deadline()?;
        if sheet.images.is_empty()
            || sheet_id.is_some_and(|id| id != sheet.id)
            || (!include_hidden && sheet.visibility != SheetVisibility::Visible)
        {
            continue;
        }
        let visibility = VisibilityIndex::new(sheet, include_hidden, check_deadline)?;
        for image in &sheet.images {
            check_deadline()?;
            if (ids.is_empty() || ids.contains(&image.id))
                && image_selected(image, None, include_hidden, &visibility)
            {
                selected.push((sheet, image));
            }
        }
    }
    Ok(selected)
}

/// Query-local lookup avoids rescanning row/column definitions for every cell.
/// Metadata may be unsorted or overlap, and any
/// hidden definition wins over a visible definition for the same coordinate.
#[derive(Default)]
pub(crate) struct VisibilityIndex {
    rows: RowVisibility,
    pub(super) hidden_columns: Vec<(u32, u32)>,
}

impl VisibilityIndex {
    pub(super) fn new(
        sheet: &Sheet,
        include_hidden: bool,
        mut check_time: impl FnMut() -> Result<(), QueryError>,
    ) -> Result<Self, QueryError> {
        if include_hidden {
            check_time()?;
            return Ok(Self::default());
        }
        Self::from_sheet(sheet, check_time)
    }

    pub(crate) fn from_sheet<E>(
        sheet: &Sheet,
        mut check_time: impl FnMut() -> Result<(), E>,
    ) -> Result<Self, E> {
        check_time()?;
        let mut index = Self {
            rows: RowVisibility::from_sheet(sheet, &mut check_time)?,
            ..Self::default()
        };
        let mut columns = Vec::new();
        for column in &sheet.columns {
            check_time()?;
            if column.hidden && column.first <= column.last {
                columns.push((column.first, column.last));
            }
        }
        columns.sort_unstable();
        for (first, last) in columns {
            check_time()?;
            if let Some(previous) = index.hidden_columns.last_mut() {
                if first <= previous.1.saturating_add(1) {
                    previous.1 = previous.1.max(last);
                    continue;
                }
            }
            index.hidden_columns.push((first, last));
        }
        check_time()?;
        Ok(index)
    }

    pub(crate) fn address_visible(&self, address: CellAddress) -> bool {
        !self.row_hidden(address.row()) && !self.column_hidden(address.column())
    }

    pub(super) fn has_hidden_coordinates(&self) -> bool {
        self.rows.has_hidden_rows() || !self.hidden_columns.is_empty()
    }

    pub(crate) fn row_hidden(&self, row: u32) -> bool {
        self.rows.is_hidden(row)
    }

    pub(crate) fn column_hidden(&self, column: u32) -> bool {
        let next = self
            .hidden_columns
            .partition_point(|(first, _)| *first <= column);
        next > 0 && self.hidden_columns[next - 1].1 >= column
    }

    pub(crate) fn range_has_visible_coordinate(&self, range: CellRange) -> bool {
        !self.range_rows_hidden(range) && !self.range_columns_hidden(range)
    }

    pub(crate) fn range_rows_hidden(&self, range: CellRange) -> bool {
        self.rows.hidden_count(range) == range.height() as usize
    }

    pub(crate) fn range_columns_hidden(&self, range: CellRange) -> bool {
        let next = self
            .hidden_columns
            .partition_point(|(first, _)| *first <= range.start().column());
        next > 0 && self.hidden_columns[next - 1].1 >= range.end().column()
    }
}

pub(super) fn anchor_selected(
    anchor: Option<CellRange>,
    requested: Option<CellRange>,
    visibility: &VisibilityIndex,
) -> bool {
    // Missing markers stay unanchored. No worksheet coordinate is inferred
    // from absolute EMU positions, chart data formulas, or drawing transforms.
    anchor.is_none_or(|anchor| {
        requested
            .map_or(Some(anchor), |requested| anchor.intersection(requested))
            .is_some_and(|selected| visibility.range_has_visible_coordinate(selected))
    })
}

pub(super) fn image_selected(
    image: &SheetImage,
    requested: Option<CellRange>,
    include_hidden: bool,
    visibility: &VisibilityIndex,
) -> bool {
    (include_hidden || image.hidden != Some(true))
        && anchor_selected(image.anchor, requested, visibility)
}

pub(super) fn rule_ranges_selected(
    references: &RuleRanges,
    requested: Option<CellRange>,
    visibility: &VisibilityIndex,
) -> bool {
    references.ranges.is_empty()
        || references
            .ranges
            .iter()
            .any(|range| anchor_selected(Some(*range), requested, visibility))
}

pub(super) fn rule_source<'a>(
    workbook: &'a Workbook,
    sheet: &'a Sheet,
    references: &RuleRanges,
) -> QueryCitation<'a> {
    // A discontiguous sqref has no single rectangular citation. Its exact
    // ranges remain in data rather than citing the unstored gap between them.
    let range = (references.ranges.len() == 1).then(|| references.ranges[0]);
    sheet_source(workbook, sheet, range)
}

pub(super) fn row_range(row: u32) -> Result<CellRange, QueryError> {
    let start = CellAddress::new(row, 1)
        .map_err(|error| QueryError::new("invalid_model", error.to_string()))?;
    let end = CellAddress::new(row, MAX_COLUMNS)
        .map_err(|error| QueryError::new("invalid_model", error.to_string()))?;
    CellRange::new(start, end).map_err(|error| QueryError::new("invalid_model", error.to_string()))
}

pub(super) fn column_range(first: u32, last: u32) -> Result<CellRange, QueryError> {
    let start = CellAddress::new(1, first)
        .map_err(|error| QueryError::new("invalid_model", error.to_string()))?;
    let end = CellAddress::new(MAX_ROWS, last)
        .map_err(|error| QueryError::new("invalid_model", error.to_string()))?;
    CellRange::new(start, end).map_err(|error| QueryError::new("invalid_model", error.to_string()))
}
