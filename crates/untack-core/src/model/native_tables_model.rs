//! Physical Cell8 table records with verified named properties. Positional
//! evidence, unknown enum codes and derived ID associations remain separate.

use super::BinaryRecordEvidence;
use crate::address::CellRange;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeTableRecordKind {
    Definition,
    Column,
    End,
    Reference,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTableRecord {
    pub kind: NativeTableRecordKind,
    pub source: BinaryRecordEvidence,
    /// Definition range only; this does not create or fill worksheet cells.
    pub range: Option<CellRange>,
    /// Definition/reference ID only. Repeated or missing IDs are not resolved.
    pub table_id: Option<u32>,
    /// Definition: all sixteen u32 words, including the four range endpoints.
    /// Column: six u32 words. Other records have no words here.
    pub fields: Vec<u32>,
    /// Name, caption/display name and label/comment strings, in source order.
    /// Empty strings remain explicit; the archive's 0xffffffff sentinel is
    /// null, distinct from a zero-length string. No values are synthesized.
    pub strings: Vec<Option<String>>,
    /// Original column u8 flags, without enum interpretation.
    pub flags: Option<u16>,
    /// All bytes following column flags, including undecoded formula sections.
    /// Empty for other record kinds.
    pub opaque_tail_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition_properties: Option<NativeTableDefinitionProperties>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column_properties: Option<NativeTableColumnProperties>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula_evidence: Option<NativeTableFormulaEvidence>,
}

/// Physical framing only: completeness does not imply valid RPN, a resolved
/// expression, a worksheet origin, or an effective calculated column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTableFormulaEvidence {
    pub status: NativeTableFormulaStatus,
    pub sections: Vec<NativeTableFormulaSection>,
    /// Starts at the first section whose complete boundary is unresolved,
    /// or after the last framed section when extra bytes remain.
    pub unparsed_tail_hex: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeTableFormulaStatus {
    Complete,
    Unsupported,
    Truncated,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTableFormulaSection {
    /// Zero-based bit in the original column flags, not a physical cell index.
    pub flag_bit: u8,
    /// Offset of the section's flag byte within the record payload.
    pub payload_offset: u64,
    pub flags: u8,
    pub tokens_hex: String,
    pub extra_hex: String,
    /// Verified saved section role only; no expression or worksheet origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<NativeTableFormulaRole>,
    /// Reconstructed token text, not a stored expression or evaluated result.
    /// Ref/Area operands retain coordinates without resolved worksheet binding;
    /// admitted Name operands identify the initial physical catalog only.
    /// Source identity is the enclosing record and this section's payload
    /// offset; no formula origin is assigned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_expression: Option<NativeTableTokenExpression>,
    /// Why this completely framed section has no token-expression projection.
    /// Independent of framing status; original bytes remain authoritative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_expression_issue: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTableTokenExpression {
    pub method: String,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeTableFormulaRole {
    CustomTotals,
}

/// Saved fields, not an effective table state. Counts and numeric codes
/// are not normalized.
/// Strings retain the archive's null-versus-empty distinction without fallback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTableDefinitionProperties {
    pub table_type_code: u32,
    /// Saved source domain shared with XLS SourceType, not an XML table-type
    /// ordinal or effective live table behavior. Absent for unknown codes and
    /// older serialized models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_type: Option<NativeTableSourceType>,
    pub header_row_count: u32,
    pub totals_row_count: u32,
    pub totals_row_shown: bool,
    pub connection_id: u32,
    pub name: Option<String>,
    pub display_name: Option<String>,
    pub comment: Option<String>,
}

/// Native saved source roles; Cell8 B005 shares these codes with the XLS table archive.
/// These labels do not imply source refresh, XML mapping or query execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeTableSourceType {
    /// XLS LTRANGE (0).
    Range,
    /// XLS LTSHAREPOINT (1): a read/write list from a web provider.
    WebProviderList,
    /// XLS LTXML (2).
    XmlMapper,
    /// XLS LTEXTERNALDATA (3).
    ExternalDataQuery,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTableColumnProperties {
    pub column_id: u32,
    /// Original code, not an OOXML enum ordinal or an evaluated function.
    pub totals_row_function_code: u32,
    /// Verified meaning of a known native code. Absent for unknown codes or
    /// older serialized models; this does not evaluate a totals-row formula.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totals_row_function: Option<NativeTableTotalsFunction>,
    pub query_table_field_id: u32,
    pub name: Option<String>,
    pub caption: Option<String>,
    pub totals_row_label: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeTableTotalsFunction {
    None,
    Average,
    Count,
    CountNumbers,
    Maximum,
    Minimum,
    Sum,
    StandardDeviation,
    Variance,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeTableAssociationStatus {
    Linked,
    ZeroId,
    MissingDefinition,
    AmbiguousDefinition,
    MissingEnd,
    RepeatedEnd,
    ColumnCountMismatch,
}

/// Derived association, not a physical record or an effective table.
/// Global indices address Workbook.native_table_records; the reference index
/// addresses this Sheet's native_table_records. Raw evidence stays there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTableAssociation {
    pub method: String,
    pub status: NativeTableAssociationStatus,
    pub table_id: u32,
    pub reference_record_index: usize,
    /// All matching global definitions, including incomplete/duplicate ones.
    pub definition_record_indices: Vec<usize>,
    /// Populated only for a unique definition; records before its first end.
    pub column_record_indices: Vec<usize>,
    pub end_record_indices: Vec<usize>,
    /// Present only for a unique, finalized definition of consistent width.
    pub range: Option<CellRange>,
}
