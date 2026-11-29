//! Saved binary filter records. Extraction never applies criteria or hides rows.
use super::{BinaryRecordEvidence, CellValue};
use crate::address::CellRange;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinaryFilterContext {
    Worksheet,
    NativeTable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinaryFilterRecordKind {
    FilterMode,
    Info,
    Criteria,
    CriterionValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeTableFilterContextStatus {
    NoReference,
    Linked,
    UnresolvedReference,
}

/// Derived saved table dispatch context, not evidence that a filter exists or
/// that a criterion was accepted. This does not establish an effective range
/// or the worksheet owning a previously created filter object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTableFilterContext {
    pub method: String,
    pub status: NativeTableFilterContextStatus,
    /// Index into this sheet's native_table_associations. Identifies either the
    /// selected linked association or the association making selection uncertain.
    pub association_index: Option<usize>,
    /// Latest preceding reference in this sheet's native_table_records. A zero
    /// ID updates this index while preserving the prior status and association.
    pub latest_reference_record_index: Option<usize>,
}

/// Saved Top N request parameters from a worksheet or native table filter.
/// Row visibility comes from the workbook's saved row state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeFilterTopN {
    pub direction: NativeFilterTopNDirection,
    pub unit: NativeFilterTopNUnit,
    /// Complete saved flags shifted right seven (0..511), without validation,
    /// clamping or a default. Percent quantities are not divided by 100.
    pub quantity: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeFilterTopNDirection {
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeFilterTopNUnit {
    Items,
    Percent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BinaryAutoFilterRecord {
    pub context: BinaryFilterContext,
    pub kind: BinaryFilterRecordKind,
    pub source: BinaryRecordEvidence,
    /// Present only for native table filter records extracted with dispatch
    /// context derivation; absent from ordinary filters and older models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_table_context: Option<NativeTableFilterContext>,
    /// Saved zero-based index within the filter, not a worksheet coordinate.
    pub column_index: Option<u16>,
    pub column_count: Option<u16>,
    /// Complete source flags. Undefined/reserved bits are not normalized.
    pub flags: Option<u16>,
    /// Present for worksheet AutoFilter records and native Cell8 B008 records
    /// with saved bit 0x10 set.
    /// Omission does not establish the absence of runtime ranking state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_top_n: Option<NativeFilterTopN>,
    /// Both physical operands, including absent/unknown types. Empty for Top N
    /// filters, whose operand bytes are undefined and retained in source.
    pub operands: Vec<BinaryFilterOperand>,
    /// Native 0xb009 criterion type and text, without wildcard interpretation.
    pub criterion_type: Option<u8>,
    pub text: Option<String>,
    pub text_flags: Option<u8>,
    pub trailing_bytes_hex: String,
}

/// Saved worksheet filter range and the physical records supporting it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryWorksheetAutoFilter {
    pub range: CellRange,
    /// Index into the workbook's defined_names.
    pub defined_name_index: usize,
    pub defined_name_source: BinaryRecordEvidence,
    /// Index into this sheet's binary_auto_filter_records.
    pub info_record_index: usize,
    /// Criteria in physical record order.
    pub criteria: Vec<BinaryWorksheetAutoFilterCriterion>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryWorksheetAutoFilterCriterion {
    /// Index into this sheet's binary_auto_filter_records.
    pub record_index: usize,
    /// One-based worksheet column resolved from the saved relative index.
    pub worksheet_column: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BinaryFilterOperand {
    pub value_type: u8,
    pub comparison_code: u8,
    /// Stored scalar only. Wildcards, matching rules and comparisons are not
    /// evaluated. Blank/nonblank predicates and unknown types have no scalar.
    pub value: Option<CellValue>,
    pub text_flags: Option<u8>,
    /// Complete ten-byte operand; variable string bytes remain in record source.
    pub raw_hex: String,
}
