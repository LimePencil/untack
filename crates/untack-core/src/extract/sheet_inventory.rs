use super::{Budget, DelimitedFormat, StyledBlankRetention, extract_path_with_format};
use crate::{
    address::CellRange,
    limits::Limits,
    model::{CoverageStatus, ExtractionStatus, FileHash, Sheet, SheetVisibility, Workbook},
    package::PackageError,
};
use serde::Serialize;
use std::{collections::BTreeMap, path::Path, time::Instant};

/// Parsed state for an exact sheet inventory.
pub struct SheetInventorySnapshot {
    workbook: Workbook,
    omitted_counts: BTreeMap<u32, u64>,
    merge_counts: BTreeMap<u32, usize>,
}

impl SheetInventorySnapshot {
    /// Return workbook identity, coverage and exact sheet counts.
    pub fn summary(&self) -> SheetInventory {
        let mut inventory = SheetInventory::from(&self.workbook);
        for sheet in &mut inventory.sheets {
            if let Some(&omitted) = self.omitted_counts.get(&sheet.order) {
                sheet.stored_cell_count += omitted;
            }
            if let Some(&count) = self.merge_counts.get(&sheet.order) {
                sheet.merged_range_count = count;
            }
        }
        inventory
    }
}

/// Read the exact sheet inventory of a supported unencrypted spreadsheet.
pub fn extract_sheet_inventory_path(
    path: impl AsRef<Path>,
    limits: &Limits,
) -> Result<SheetInventorySnapshot, PackageError> {
    extract_sheet_inventory_path_with_format(path, limits, None)
}

/// Read an exact inventory for an explicit text format or auto-detect a workbook with `None`.
pub fn extract_sheet_inventory_path_with_format(
    path: impl AsRef<Path>,
    limits: &Limits,
    format: Option<DelimitedFormat>,
) -> Result<SheetInventorySnapshot, PackageError> {
    let started = Instant::now();
    limits.validate()?;
    let mut budget = Budget::new(limits, started);
    budget.styled_blanks = StyledBlankRetention::Inventory(BTreeMap::new());
    budget.merge_counts = Some(BTreeMap::new());
    let workbook = extract_path_with_format(path.as_ref(), &mut budget, format)?;
    let StyledBlankRetention::Inventory(omitted_counts) = budget.styled_blanks else {
        unreachable!("sheet inventory retention was configured")
    };
    Ok(SheetInventorySnapshot {
        workbook,
        omitted_counts,
        merge_counts: budget
            .merge_counts
            .expect("sheet inventory retention was configured"),
    })
}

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_raw: Option<String>,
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
            name_raw: sheet.name_raw.clone(),
            order: sheet.order,
            visibility: sheet.visibility,
            declared_bounds: sheet.declared_bounds,
            observed_bounds: sheet.observed_bounds,
            stored_cell_count: sheet.cells.len() as u64,
            merged_range_count: sheet.merges.len(),
        }
    }
}
