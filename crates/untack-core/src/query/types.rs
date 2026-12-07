use crate::{
    address::CellRange,
    model::{CoverageStatus, DateSystem, ExtractionStatus, FileHash, SheetVisibility, Workbook},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, fmt};

pub const QUERY_SCHEMA_VERSION: &str = "untack.query.v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct QueryOptions {
    /// Include hidden sheets, rows, and columns. Defaults to true.
    pub include_hidden: bool,
    pub page_size: u64,
    pub text_offset: u64,
    pub text_limit: u64,
    pub array_offset: u64,
    pub array_limit: u64,
    pub object_offset: u64,
    pub object_limit: u64,
    /// Per-field offsets for text, arrays, and objects, keyed by original JSON pointer.
    pub window_offsets: BTreeMap<String, u64>,
    pub max_output_bytes: u64,
    pub continuation: Option<String>,
    pub expected_file_hash: Option<FileHash>,
}

impl Default for QueryOptions {
    fn default() -> Self {
        Self {
            include_hidden: true,
            page_size: 100,
            text_offset: 0,
            text_limit: 256,
            array_offset: 0,
            array_limit: 32,
            object_offset: 0,
            object_limit: 32,
            window_offsets: BTreeMap::new(),
            max_output_bytes: 8 * 1024 * 1024,
            continuation: None,
            expected_file_hash: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InspectRequest {
    pub options: QueryOptions,
    /// First stored cells in row/column order per sheet. Other cells are read via read.
    pub preview_cells: u64,
}

impl Default for InspectRequest {
    fn default() -> Self {
        Self {
            options: QueryOptions::default(),
            preview_cells: 5,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FindRequest {
    pub options: QueryOptions,
    pub query: String,
    pub sheet: Option<String>,
    pub case_sensitive: bool,
    pub include_formulas: bool,
    /// Sparse context within this many rows/columns of each match; at most ten.
    pub context_radius: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadRequest {
    /// Omit workbook/sheet metadata; cell records, coverage and read scope remain.
    #[serde(default, skip_serializing_if = "is_false")]
    pub cells_only: bool,
    pub options: QueryOptions,
    /// Exact original sheet name or stable sheet ID.
    pub sheet: String,
    pub range: CellRange,
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadScope {
    pub cells_only: bool,
    pub sheet_id: String,
    pub range: CellRange,
    pub sheet_visibility: SheetVisibility,
    pub date_system: DateSystem,
    pub metadata_operation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResponseStatus {
    Complete,
    Truncated,
}

/// Document metadata has no artificial sheet or coordinate. Cells and anchored
/// structural items cite stored ranges; unanchored or discontiguous metadata
/// retains its actual sheet without inventing a containing rectangle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuerySource {
    pub file_hash: FileHash,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheet_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<CellRange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextWindow {
    /// RFC 6901 JSON pointer into the item's data.
    pub path: String,
    pub original_path: String,
    pub offset: u64,
    pub total_chars: u64,
    pub returned_chars: u64,
    /// Some of the original string is outside this window.
    pub complete: bool,
    pub next_offset: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArrayWindow {
    pub path: String,
    pub original_path: String,
    pub offset: u64,
    pub total_items: u64,
    pub returned_items: u64,
    pub complete: bool,
    pub next_offset: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectWindow {
    pub path: String,
    pub original_path: String,
    pub offset: u64,
    pub total_entries: u64,
    pub returned_entries: u64,
    pub complete: bool,
    pub next_offset: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryItem {
    pub kind: String,
    pub source: QuerySource,
    /// Original model fields, with long string leaves replaced by the indicated window.
    pub data: Value,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub text_windows: Vec<TextWindow>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub array_windows: Vec<ArrayWindow>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub object_windows: Vec<ObjectWindow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_scope: Option<ReadScope>,
    pub schema_version: String,
    pub operation: String,
    pub file_hash: FileHash,
    pub extraction_status: ExtractionStatus,
    pub coverage: CoverageOverview,
    pub include_hidden: bool,
    pub response_status: ResponseStatus,
    pub total_items: u64,
    pub start_index: u64,
    pub items: Vec<QueryItem>,
    /// Opaque deterministic token for the next item page. Text windows have their own offsets.
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoverageOverview {
    pub extracted: u64,
    pub present_but_unsupported: u64,
    pub not_present: u64,
    pub unverified: u64,
    /// CLI command and flags for paginated coverage details.
    pub details_operation: String,
}

impl CoverageOverview {
    pub(super) fn from_workbook(workbook: &Workbook, details_operation: &str) -> Self {
        let mut result = Self {
            extracted: 0,
            present_but_unsupported: 0,
            not_present: 0,
            unverified: 0,
            details_operation: details_operation.into(),
        };
        for coverage in &workbook.coverage {
            match coverage.status {
                CoverageStatus::Extracted => result.extracted += 1,
                CoverageStatus::PresentButUnsupported => result.present_but_unsupported += 1,
                CoverageStatus::NotPresent => result.not_present += 1,
                CoverageStatus::Unverified => result.unverified += 1,
            }
        }
        result
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct QueryError {
    pub code: String,
    pub message: String,
}

impl QueryError {
    pub(super) fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for QueryError {}
