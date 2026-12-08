//! Bounded, deterministic access to extracted evidence. No formulas are evaluated.
//!
//! Cells are enumerated sparsely. A response budget is checked against the exact
//! UTF-8 JSON encoding, including its trailing newline. Text windows use Unicode
//! scalar offsets rather than byte offsets; source references are never clipped.

mod types;
pub use types::*;
mod cursor;
pub(crate) use cursor::OOXML_SHEET_NAME_XSTRING;
use cursor::*;
mod projection;
use projection::*;
mod pagination;
use pagination::*;
pub(crate) use pagination::{BoundedJsonError, write_bounded_json};
pub use pagination::{bounded_json, validate_query_input};
mod selection;
use selection::*;
pub(crate) use selection::{OrderedCells, SheetQueryCache, VisibilityIndex, ordered_sheets};
pub use selection::{SheetSelector, resolve_sheet, select_images};
mod named_range;
pub use named_range::resolve_defined_name_range;
mod metadata;
use metadata::*;
mod formula_caches;
pub use formula_caches::{FormulaCachePager, FormulaCacheState, formula_caches};
mod links;
pub use links::links;
mod operations;
pub(crate) use operations::read_range_snapshot;
pub use operations::{
    FindPager, FindRangeOptions, RangeReader, charts, find, find_by_sheet_id, find_in_range,
    find_in_range_with_options, find_with_annotations, find_with_calendar_dates, find_with_nfc,
    inspect, inspect_selected, inspect_with_charts, inspect_with_kinds, read, read_by_sheet_id,
};
mod sheets;
pub use sheets::{SheetInventoryPageRequest, sheet_inventory_json, sheet_inventory_json_with_name};
#[cfg(test)]
mod tests;
