//! Exact, resumable sheet discovery without cell previews.

use super::{
    CoverageOverview, QueryError, ResponseStatus, bind_revision, bounded_json, decode_file_cursor,
    encode_file_cursor,
};
use crate::{
    extract::{SheetInventory, SheetSummary},
    model::{CoverageStatus, ExtractionStatus, FileHash, SheetVisibility},
};
use serde::Serialize;
use std::num::NonZeroU64;

const PAGE_SCHEMA: &str = "untack.sheets.page.v1";

/// Request up to `page_size` summaries, optionally continuing a prior page.
pub struct SheetInventoryPageRequest<'a> {
    pub page_size: NonZeroU64,
    pub continuation: Option<&'a str>,
}

#[derive(Serialize)]
struct Inventory<'a> {
    schema_version: &'static str,
    operation: &'static str,
    file_hash: &'a FileHash,
    extraction_status: &'a ExtractionStatus,
    coverage: &'a CoverageOverview,
    include_hidden: bool,
    response_status: ResponseStatus,
    sheets: &'a [SheetSummary],
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    page: Option<PageFields>,
}

#[derive(Serialize)]
struct PageFields {
    total_items: usize,
    start_index: usize,
    continuation: Option<String>,
}

/// Encode the complete inventory or one page of whole sheet summaries.
/// The output budget includes the trailing newline and can change between pages.
pub fn sheet_inventory_json(
    mut inventory: SheetInventory,
    include_hidden: bool,
    max_output_bytes: u64,
    page: Option<SheetInventoryPageRequest<'_>>,
) -> Result<(Vec<u8>, ResponseStatus), QueryError> {
    if !include_hidden {
        inventory
            .sheets
            .retain(|sheet| sheet.visibility == SheetVisibility::Visible);
    }
    inventory
        .sheets
        .sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
    let mut coverage = CoverageOverview {
        extracted: 0,
        present_but_unsupported: 0,
        not_present: 0,
        unverified: 0,
        details_operation: "inspect".into(),
    };
    for status in inventory.coverage {
        match status {
            CoverageStatus::Extracted => coverage.extracted += 1,
            CoverageStatus::PresentButUnsupported => coverage.present_but_unsupported += 1,
            CoverageStatus::NotPresent => coverage.not_present += 1,
            CoverageStatus::Unverified => coverage.unverified += 1,
        }
    }
    let response = Inventory {
        schema_version: "untack.sheets.v1",
        operation: "sheets",
        file_hash: &inventory.file_hash,
        extraction_status: &inventory.extraction_status,
        coverage: &coverage,
        include_hidden,
        response_status: ResponseStatus::Complete,
        sheets: &inventory.sheets,
        page: None,
    };
    if let Some(page) = page {
        page_json(response, page, max_output_bytes)
    } else {
        bounded_json(&response, max_output_bytes).map(|bytes| (bytes, response.response_status))
    }
}

fn page_json(
    inventory: Inventory<'_>,
    request: SheetInventoryPageRequest<'_>,
    max_output_bytes: u64,
) -> Result<(Vec<u8>, ResponseStatus), QueryError> {
    let total_items = inventory.sheets.len();
    let request_hash = bind_revision(
        &format!("{}:{}", inventory.include_hidden, request.page_size),
        PAGE_SCHEMA.as_bytes(),
    );
    let start =
        decode_file_cursor(request.continuation, inventory.file_hash, &request_hash)? as usize;
    if request.continuation.is_some() && (start == 0 || start >= total_items) {
        return Err(QueryError::new(
            "invalid_continuation",
            "continuation index is outside the sheet inventory",
        ));
    }

    let encode = |end: usize| {
        let (response_status, continuation) = if end == total_items {
            (ResponseStatus::Complete, None)
        } else {
            let token = encode_file_cursor(inventory.file_hash, &request_hash, end as u64)?;
            (ResponseStatus::Truncated, Some(token))
        };
        let page = Inventory {
            schema_version: PAGE_SCHEMA,
            response_status,
            sheets: &inventory.sheets[start..end],
            page: Some(PageFields {
                total_items,
                start_index: start,
                continuation,
            }),
            ..inventory
        };
        bounded_json(&page, max_output_bytes).map(|bytes| (bytes, page.response_status))
    };

    let count =
        (total_items - start).min(usize::try_from(request.page_size.get()).unwrap_or(usize::MAX));
    let end = start + count;
    match encode(end) {
        Err(error) if error.code == "output_limit" => {}
        result => return result,
    }

    // Try the requested end first because a final page omits the token.
    // Smaller pages carry a token and grow with each additional summary.
    let (mut low, mut high) = (start + 1, end.saturating_sub(1));
    let mut best = None;
    while low <= high {
        let middle = low + (high - low) / 2;
        match encode(middle) {
            Ok(page) => {
                best = Some(page);
                low = middle + 1;
            }
            Err(error) if error.code == "output_limit" => high = middle - 1,
            Err(error) => return Err(error),
        }
    }
    best.ok_or_else(|| {
        QueryError::new(
            "output_limit",
            "sheet inventory page cannot fit its exact JSON byte budget; raise --max-output-bytes within the configured limit",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        extract::extract_path,
        limits::Limits,
        model::{Sheet, Workbook},
    };
    use serde_json::Value;
    use std::path::Path;

    fn workbook() -> Workbook {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/synthetic/agent-report.cell");
        extract_path(path, &Limits::default()).unwrap()
    }

    fn inventory_json(
        workbook: &Workbook,
        include_hidden: bool,
        max_output_bytes: u64,
    ) -> Result<Vec<u8>, QueryError> {
        sheet_inventory_json(
            SheetInventory::from(workbook),
            include_hidden,
            max_output_bytes,
            None,
        )
        .map(|(bytes, _)| bytes)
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
