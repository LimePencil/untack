use super::{Budget, DelimitedFormat, StyledBlankRetention, extract_path_with_format};
use crate::{
    address::{AddressError, CellRange},
    limits::Limits,
    model::Workbook,
    package::PackageError,
    query::{self, QueryError, QueryOptions, QueryResponse, ReadRequest, SheetSelector},
};
use std::{collections::BTreeMap, path::Path, time::Instant};

/// Validated workbook state for a read of one fixed range.
pub struct RangeReadSnapshot {
    workbook: Workbook,
    range: Result<CellRange, AddressError>,
    cells_only: bool,
    omitted: BTreeMap<u32, u64>,
    repeated_rows: BTreeMap<usize, Vec<u64>>,
}

/// Snapshot returned by the cells-only extraction entry point.
pub type CellsReadSnapshot = RangeReadSnapshot;

impl RangeReadSnapshot {
    /// Read a page in the range chosen at extraction time.
    pub fn read(
        &self,
        selector: SheetSelector<'_>,
        options: QueryOptions,
        limits: &Limits,
    ) -> Result<QueryResponse, QueryError> {
        let range = self.range.map_err(|error| QueryError {
            code: "invalid_range".into(),
            message: error.to_string(),
        })?;
        let sheet = match selector {
            SheetSelector::NameOrId(sheet) | SheetSelector::Id(sheet) => sheet.to_owned(),
        };
        let request = ReadRequest {
            options,
            sheet,
            range,
            cells_only: self.cells_only,
        };
        query::read_range_snapshot(
            &self.workbook,
            &request,
            limits,
            selector,
            &self.omitted,
            &self.repeated_rows,
        )
    }
}

/// Validate a supported unencrypted spreadsheet for a cells-only range read.
/// Range errors are returned by [`CellsReadSnapshot::read`] after extraction.
pub fn extract_cells_read_path(
    path: impl AsRef<Path>,
    range: &str,
    limits: &Limits,
) -> Result<CellsReadSnapshot, PackageError> {
    extract_range_read_path(path, range, true, limits)
}

/// Validate a supported unencrypted spreadsheet for a fixed range read.
/// Accepts A1 endpoints and whole-row or whole-column selections.
/// Range errors are returned by [`RangeReadSnapshot::read`] after extraction.
pub fn extract_range_read_path(
    path: impl AsRef<Path>,
    range: &str,
    cells_only: bool,
    limits: &Limits,
) -> Result<RangeReadSnapshot, PackageError> {
    extract_range_read_path_with_format(path, range, cells_only, limits, None)
}

/// Validate a fixed range read for an explicit text format or auto-detect a workbook with `None`.
/// As with [`extract_range_read_path`], validation covers the entire input.
pub fn extract_range_read_path_with_format(
    path: impl AsRef<Path>,
    range: &str,
    cells_only: bool,
    limits: &Limits,
    format: Option<DelimitedFormat>,
) -> Result<RangeReadSnapshot, PackageError> {
    let started = Instant::now();
    limits.validate()?;
    let mut budget = Budget::new(limits, started);
    let range = CellRange::parse_selection(range);
    if let Ok(range) = range {
        budget.styled_blanks = if cells_only {
            StyledBlankRetention::Range(range)
        } else {
            StyledBlankRetention::RangeWithCounts {
                range,
                omitted: BTreeMap::new(),
                repeated_rows: BTreeMap::new(),
            }
        };
    } else if format.is_some() {
        // The file must validate before the range error, but no cells can be returned.
        budget.styled_blanks = StyledBlankRetention::Inventory(BTreeMap::new());
    }
    let workbook = extract_path_with_format(path.as_ref(), &mut budget, format)?;
    let (omitted, repeated_rows) = match budget.styled_blanks {
        StyledBlankRetention::RangeWithCounts {
            omitted,
            repeated_rows,
            ..
        } => (omitted, repeated_rows),
        _ => Default::default(),
    };
    Ok(RangeReadSnapshot {
        workbook,
        range,
        cells_only,
        omitted,
        repeated_rows,
    })
}
