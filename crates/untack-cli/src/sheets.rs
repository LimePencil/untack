//! Unpaged sheet inventory for the JSON Lines session.

use untack_core::{
    extract::SheetInventory,
    model::Workbook,
    query::{QueryError, sheet_inventory_json},
};

pub fn inventory_json(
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
