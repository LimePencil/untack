use crate::{
    address::CellRange,
    model::{CoverageStatus, ExtractionStatus, FileHash, Sheet, SheetVisibility, Workbook},
};
use serde::Serialize;

/// Workbook identity, coverage and exact sheet counts without cell contents.
#[derive(Debug, PartialEq, Eq)]
pub struct SheetInventory {
    pub file_hash: FileHash,
    pub extraction_status: ExtractionStatus,
    pub coverage: Vec<CoverageStatus>,
    pub sheets: Vec<SheetSummary>,
}

/// Stored worksheet facts before user-facing visibility filtering.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SheetSummary {
    pub id: String,
    pub name: String,
    pub order: u32,
    pub visibility: SheetVisibility,
    pub declared_bounds: Option<CellRange>,
    pub observed_bounds: Option<CellRange>,
    pub stored_cell_count: u64,
    pub merged_range_count: usize,
}

impl From<&Workbook> for SheetInventory {
    fn from(workbook: &Workbook) -> Self {
        Self {
            file_hash: workbook.source.sha256.clone(),
            extraction_status: workbook.extraction_status,
            coverage: workbook.coverage.iter().map(|item| item.status).collect(),
            sheets: workbook.sheets.iter().map(SheetSummary::from).collect(),
        }
    }
}

impl From<&Sheet> for SheetSummary {
    fn from(sheet: &Sheet) -> Self {
        Self {
            id: sheet.id.clone(),
            name: sheet.name.clone(),
            order: sheet.order,
            visibility: sheet.visibility,
            declared_bounds: sheet.declared_bounds,
            observed_bounds: sheet.observed_bounds,
            stored_cell_count: sheet.cells.len() as u64,
            merged_range_count: sheet.merges.len(),
        }
    }
}
