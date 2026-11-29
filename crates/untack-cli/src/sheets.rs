//! Complete sheet discovery without cell previews or unrelated workbook metadata.

use serde::Serialize;
use untack_core::{
    address::CellRange,
    model::{CoverageStatus, ExtractionStatus, FileHash, SheetVisibility, Workbook},
    query::{self, CoverageOverview, QueryError, ResponseStatus},
};

#[derive(Serialize)]
struct Inventory<'a> {
    schema_version: &'static str,
    operation: &'static str,
    file_hash: &'a FileHash,
    extraction_status: ExtractionStatus,
    coverage: CoverageOverview,
    include_hidden: bool,
    response_status: ResponseStatus,
    sheets: Vec<SheetSummary<'a>>,
}

#[derive(Serialize)]
struct SheetSummary<'a> {
    id: &'a str,
    name: &'a str,
    order: u32,
    visibility: SheetVisibility,
    declared_bounds: Option<CellRange>,
    observed_bounds: Option<CellRange>,
    stored_cell_count: usize,
    merged_range_count: usize,
}

pub fn inventory_json(
    workbook: &Workbook,
    include_hidden: bool,
    max_output_bytes: u64,
) -> Result<Vec<u8>, QueryError> {
    // Extraction limits bound the number of sheets. Borrow names and identities;
    // cell contents and metadata do not need cloning or per-cell inspection.
    let mut sheets: Vec<_> = workbook
        .sheets
        .iter()
        .filter(|sheet| include_hidden || sheet.visibility == SheetVisibility::Visible)
        .map(|sheet| SheetSummary {
            id: &sheet.id,
            name: &sheet.name,
            order: sheet.order,
            visibility: sheet.visibility,
            declared_bounds: sheet.declared_bounds,
            observed_bounds: sheet.observed_bounds,
            stored_cell_count: sheet.cells.len(),
            merged_range_count: sheet.merges.len(),
        })
        .collect();
    sheets.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(b.id)));
    let mut coverage = CoverageOverview {
        extracted: 0,
        present_but_unsupported: 0,
        not_present: 0,
        unverified: 0,
        details_operation: "inspect".into(),
    };
    for feature in &workbook.coverage {
        match feature.status {
            CoverageStatus::Extracted => coverage.extracted += 1,
            CoverageStatus::PresentButUnsupported => coverage.present_but_unsupported += 1,
            CoverageStatus::NotPresent => coverage.not_present += 1,
            CoverageStatus::Unverified => coverage.unverified += 1,
        }
    }
    query::bounded_json(
        &Inventory {
            schema_version: "untack.sheets.v1",
            operation: "sheets",
            file_hash: &workbook.source.sha256,
            extraction_status: workbook.extraction_status,
            coverage,
            include_hidden,
            response_status: ResponseStatus::Complete,
            sheets,
        },
        max_output_bytes,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::path::Path;
    use untack_core::{extract::extract_path, limits::Limits, model::Sheet};

    fn workbook() -> Workbook {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/synthetic/agent-report.cell");
        extract_path(path, &Limits::default()).unwrap()
    }

    #[test]
    fn long_names_are_complete_or_fail_at_the_exact_encoded_byte_budget() {
        let mut workbook = workbook();
        workbook.sheets[0].name = "한글😀\"\\\n".repeat(2000);
        let bytes = inventory_json(&workbook, true, 128 * 1024).unwrap();
        let inventory: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(inventory["sheets"][0]["name"], workbook.sheets[0].name);
        assert_eq!(bytes.last(), Some(&b'\n'));
        assert_eq!(
            inventory_json(&workbook, true, bytes.len() as u64).unwrap(),
            bytes
        );
        assert_eq!(
            inventory_json(&workbook, true, bytes.len() as u64 - 1)
                .unwrap_err()
                .code,
            "output_limit"
        );
        // Filtering happens before encoding: omitted sheet names consume no budget.
        workbook.sheets[0].visibility = SheetVisibility::Hidden;
        let filtered = inventory_json(&workbook, false, 1024).unwrap();
        let filtered: Value = serde_json::from_slice(&filtered).unwrap();
        assert_eq!(filtered["include_hidden"], false);
        assert_eq!(filtered["sheets"], serde_json::json!([]));
    }

    #[test]
    fn empty_and_sparse_sheets_keep_their_actual_bounds_and_counts() {
        let mut workbook = workbook();
        workbook.sheets = vec![Sheet::new("sheet:empty", "Empty", 0, "empty.xml")];
        let bytes = inventory_json(&workbook, true, 1024).unwrap();
        let inventory: Value = serde_json::from_slice(&bytes).unwrap();
        let sheet = &inventory["sheets"][0];
        assert!(sheet["declared_bounds"].is_null());
        assert!(sheet["observed_bounds"].is_null());
        assert_eq!(sheet["stored_cell_count"], 0);
        assert_eq!(sheet["merged_range_count"], 0);
        workbook.sheets[0].declared_bounds = Some("A1:XFD1048576".parse().unwrap());
        let bytes = inventory_json(&workbook, true, 1024).unwrap();
        let inventory: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(inventory["sheets"][0]["declared_bounds"], "A1:XFD1048576");
        assert!(inventory["sheets"][0]["observed_bounds"].is_null());
        assert_eq!(inventory["sheets"][0]["stored_cell_count"], 0);
    }

    #[test]
    fn inventory_returns_all_default_maximum_sheets_in_stable_order() {
        let mut workbook = workbook();
        workbook.sheets = (0..Limits::default().max_sheets as u32)
            .rev()
            .map(|order| Sheet::new(format!("sheet:{order}"), "Sheet", order, "sheet.xml"))
            .collect();
        let bytes = inventory_json(&workbook, true, 64 * 1024).unwrap();
        let inventory: Value = serde_json::from_slice(&bytes).unwrap();
        let sheets = inventory["sheets"].as_array().unwrap();
        assert_eq!(sheets.len(), 256);
        for (order, sheet) in sheets.iter().enumerate() {
            assert_eq!(sheet["order"], order);
            assert_eq!(sheet["id"], format!("sheet:{order}"));
        }
        assert_eq!(inventory["response_status"], "complete");
        assert!(inventory.get("continuation").is_none());
    }
}
