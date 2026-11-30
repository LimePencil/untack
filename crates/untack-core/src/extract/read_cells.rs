use super::{Budget, StyledBlankRetention, extract_path_with_budget};
use crate::{
    address::{AddressError, CellRange},
    limits::Limits,
    model::Workbook,
    package::PackageError,
    query::{self, QueryError, QueryOptions, QueryResponse, ReadRequest, SheetSelector},
};
use std::{path::Path, time::Instant};

/// Validated workbook state for a cells-only read of one fixed range.
pub struct CellsReadSnapshot {
    workbook: Workbook,
    range: Result<CellRange, AddressError>,
}

impl CellsReadSnapshot {
    /// Read cells in the range chosen at extraction time.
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
            cells_only: true,
        };
        match selector {
            SheetSelector::NameOrId(_) => query::read(&self.workbook, &request, limits),
            SheetSelector::Id(_) => query::read_by_sheet_id(&self.workbook, &request, limits),
        }
    }
}

/// Validate a supported unencrypted spreadsheet for a cells-only range read.
/// Range errors are returned by [`CellsReadSnapshot::read`] after extraction.
pub fn extract_cells_read_path(
    path: impl AsRef<Path>,
    range: &str,
    limits: &Limits,
) -> Result<CellsReadSnapshot, PackageError> {
    let started = Instant::now();
    limits.validate()?;
    let mut budget = Budget::new(limits, started);
    let range = range.parse();
    if let Ok(range) = range {
        budget.styled_blanks = StyledBlankRetention::Range(range);
    }
    let workbook = extract_path_with_budget(path.as_ref(), &mut budget)?;
    Ok(CellsReadSnapshot { workbook, range })
}
