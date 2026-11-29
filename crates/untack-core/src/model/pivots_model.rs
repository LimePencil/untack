//! Stored PivotTable evidence. No aggregates, filters, refreshes, or layouts are
//! evaluated. Indices refer to the original collections and remain zero based.

use super::{BinaryRecordEvidence, CellValue};
use crate::address::CellRange;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// An effective XML subtree retained for pivot features whose semantics are not
/// interpreted (for example grouping, OLAP hierarchies, and extension data).
/// Attribute keys use Clark notation for qualified names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PivotMetadata {
    pub namespace: Option<String>,
    pub element: String,
    pub attributes: BTreeMap<String, String>,
    pub text: String,
    pub children: Vec<PivotMetadata>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PivotRelationship {
    pub id: String,
    pub relationship_type: String,
    pub target: String,
    pub external: bool,
    pub resolved_part: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PivotCache {
    /// Workbook-scoped cacheId, distinct from part filenames and field indices.
    pub cache_id: u32,
    pub relationship_id: String,
    pub source_part: String,
    pub registration_attributes: BTreeMap<String, String>,
    pub attributes: BTreeMap<String, String>,
    pub declared_record_count: Option<u32>,
    pub source: Option<PivotCacheSource>,
    pub fields: Vec<PivotCacheField>,
    pub fields_attributes: Option<BTreeMap<String, String>>,
    pub records: Option<PivotCacheRecords>,
    /// Includes external source relationships without dereferencing them.
    pub relationships: Vec<PivotRelationship>,
    pub metadata: Vec<PivotMetadata>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PivotCacheSource {
    pub source_type: Option<String>,
    pub connection_id: Option<u32>,
    pub attributes: BTreeMap<String, String>,
    pub worksheet: Option<PivotWorksheetSource>,
    /// Consolidation ranges and future/OLAP source structures are retained here.
    pub metadata: Vec<PivotMetadata>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PivotWorksheetSource {
    pub sheet: Option<String>,
    pub name: Option<String>,
    pub reference: Option<String>,
    pub range: Option<CellRange>,
    pub relationship_id: Option<String>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PivotCacheField {
    pub index: u32,
    pub name: Option<String>,
    pub caption: Option<String>,
    pub formula: Option<String>,
    pub number_format_id: Option<u32>,
    pub attributes: BTreeMap<String, String>,
    /// Sparse one-pass ST_Xstring projections of name, caption, formula and
    /// propertyName, only when decoding changes the raw attribute. Unpaired
    /// surrogates remain lexical. Missing/empty/unchanged attributes stay solely
    /// in attributes; original typed name/caption/formula fields never change.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub decoded_attributes: BTreeMap<String, String>,
    pub shared_items: Option<PivotSharedItems>,
    pub metadata: Vec<PivotMetadata>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PivotSharedItems {
    pub declared_count: Option<u32>,
    pub attributes: BTreeMap<String, String>,
    pub items: Vec<PivotValue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PivotValueKind {
    Missing,
    Number,
    Boolean,
    Error,
    String,
    DateTime,
    SharedIndex,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PivotValue {
    pub kind: PivotValueKind,
    /// Original v attribute; date-times remain lexical rather than timezone or
    /// date-system conversions. Missing v differs from present-empty v.
    pub raw_value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub numeric_value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boolean_value: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_index: Option<u32>,
    /// Additional attributes; unqualified v is represented by raw_value above.
    pub attributes: BTreeMap<String, String>,
    pub metadata: Vec<PivotMetadata>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PivotCacheRecords {
    pub source_part: String,
    pub relationship_id: String,
    pub declared_count: Option<u32>,
    pub attributes: BTreeMap<String, String>,
    /// Physical r records in source order. Shared indices are deliberately not
    /// expanded; repeated values remain references into each field's items.
    pub rows: Vec<Vec<PivotValue>>,
    /// Sparse zero-based row metadata; values remain in rows rather than
    /// being duplicated in these attribute/text-only metadata shells.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub row_metadata: BTreeMap<u32, PivotMetadata>,
    pub metadata: Vec<PivotMetadata>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PivotTable {
    pub source_part: String,
    pub relationship_id: String,
    pub name: Option<String>,
    pub cache_id: Option<u32>,
    pub data_caption: Option<String>,
    pub attributes: BTreeMap<String, String>,
    pub collection_attributes: BTreeMap<String, BTreeMap<String, String>>,
    pub location: Option<PivotLocation>,
    pub fields: Vec<PivotField>,
    /// Signed field indices preserve the -2 data-field sentinel.
    pub row_fields: Vec<i32>,
    pub column_fields: Vec<i32>,
    pub page_fields: Vec<PivotPageField>,
    pub data_fields: Vec<PivotDataField>,
    pub row_items: Vec<PivotAxisItem>,
    pub column_items: Vec<PivotAxisItem>,
    /// Filters, formats, calculated items and extensions are source evidence;
    /// no filtering, aggregation, or display result is inferred from them.
    pub metadata: Vec<PivotMetadata>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PivotLocation {
    pub reference: Option<String>,
    pub range: Option<CellRange>,
    pub first_header_row: Option<u32>,
    pub first_data_row: Option<u32>,
    pub first_data_column: Option<u32>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PivotField {
    pub index: u32,
    pub name: Option<String>,
    pub axis: Option<String>,
    pub data_field: Option<bool>,
    pub attributes: BTreeMap<String, String>,
    pub items: Vec<PivotFieldItem>,
    pub items_attributes: Option<BTreeMap<String, String>>,
    pub metadata: Vec<PivotMetadata>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PivotFieldItem {
    pub cache_index: Option<u32>,
    pub item_type: Option<String>,
    pub hidden: Option<bool>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PivotPageField {
    pub field_index: Option<i32>,
    pub item: Option<u32>,
    pub hierarchy: Option<i32>,
    pub name: Option<String>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PivotDataField {
    pub name: Option<String>,
    pub field_index: Option<u32>,
    pub subtotal: Option<String>,
    pub show_data_as: Option<String>,
    pub base_field: Option<i32>,
    pub base_item: Option<u32>,
    pub number_format_id: Option<u32>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PivotAxisItem {
    pub item_type: Option<String>,
    pub repeated_count: Option<u32>,
    pub data_field_index: Option<u32>,
    /// None preserves omitted v (schema default), without inventing an explicit
    /// stored zero. These index the PivotField items, not shared cache items.
    pub item_indices: Vec<Option<u32>>,
    pub attributes: BTreeMap<String, String>,
}

/// Native BIFF5/7, BIFF8, or verified Cell8 PivotTable view. Coordinates are stored zero-based,
/// absolute worksheet coordinates, unlike OOXML location-relative offsets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotTable {
    pub name: Option<String>,
    pub data_caption: Option<String>,
    pub body: CellRange,
    /// Zero-based index of an SXStreamID in workbook globals (not its idstm).
    pub cache_index: u16,
    pub first_header_row: u32,
    pub first_data_row: u32,
    pub first_data_column: u16,
    pub data_axis_flags: u16,
    pub data_position: i16,
    pub declared_field_count: u16,
    pub declared_row_field_count: u16,
    pub declared_column_field_count: u16,
    pub declared_page_field_count: u16,
    pub declared_data_field_count: u16,
    pub declared_row_line_count: u32,
    pub declared_column_line_count: u16,
    pub flags: u16,
    pub fields: Vec<BinaryPivotField>,
    pub row_fields: Vec<i16>,
    pub column_fields: Vec<i16>,
    pub page_fields: Vec<BinaryPivotPageField>,
    pub data_fields: Vec<BinaryPivotDataField>,
    /// Stored SXLI entries in physical order; indices and sentinels are not
    /// expanded or used to generate worksheet cells.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layout_lines: Vec<BinaryPivotLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub record_metadata: Vec<BinaryPivotRecordMetadata>,
    pub source: BinaryRecordEvidence,
    /// Layout lines, extension/filter/grouping records retain exact bytes.
    pub other_records: Vec<BinaryRecordEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotLine {
    pub axis: String,
    pub record_offset: u64,
    /// Byte offset within the SXLI payload and any consecutive Continue
    /// payloads. Points to this entry's eight-byte header.
    pub item_offset: u32,
    pub repeated_count: i16,
    pub item_type: u16,
    pub displayed_item_count: i16,
    pub flags: u16,
    /// Signed values preserve native blank/undefined entries, including 0x7fff.
    pub item_indices: Vec<i32>,
}

/// Verified stored fields of an auxiliary record. Exact bytes remain in the
/// containing object's other_records, identified by this stream offset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotRecordMetadata {
    pub record_offset: u64,
    pub record_id: u16,
    pub field_index: Option<u32>,
    pub fields: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotField {
    pub index: u32,
    pub name: Option<String>,
    pub axis_flags: u16,
    pub subtotal_count: u16,
    pub subtotal_flags: u16,
    pub declared_item_count: u32,
    pub items: Vec<BinaryPivotItem>,
    pub source: BinaryRecordEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotItem {
    pub item_type: i16,
    pub flags: u16,
    pub cache_index: i32,
    pub name: Option<String>,
    pub source: BinaryRecordEvidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotPageField {
    pub field_index: u16,
    /// Includes the 0x7ffd "all items" sentinel without inventing an index.
    pub selected_item: u32,
    pub object_id: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotDataField {
    pub field_index: u16,
    pub aggregation: u16,
    pub display_calculation: u16,
    pub base_field: u16,
    pub base_item: u16,
    pub number_format_id: u16,
    pub name: Option<String>,
    pub source: BinaryRecordEvidence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BinaryPivotCache {
    pub index: u32,
    pub stream_id: u16,
    pub source_type: Option<u16>,
    pub source_reference: Option<BinaryPivotSource>,
    pub source: BinaryRecordEvidence,
    pub definition_records: Vec<BinaryRecordEvidence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub record_metadata: Vec<BinaryPivotRecordMetadata>,
    pub data: Option<BinaryPivotCacheData>,
    pub opaque_data: Option<BinaryPivotOpaqueData>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotOpaqueData {
    pub stream: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub retained_prefix_hex: String,
    pub truncated: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotSource {
    pub range: CellRange,
    /// DConRef encoded path keeps its control characters. No external source is
    /// opened and no URL/workbook identity is inferred from those characters.
    pub encoded_path: String,
    pub source: BinaryRecordEvidence,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BinaryPivotCacheData {
    pub stream: String,
    pub declared_record_count: u32,
    pub source_field_count: u16,
    pub total_field_count: u16,
    pub used_record_count: u16,
    pub source_type: u16,
    pub flags: u16,
    pub refreshed_by: Option<String>,
    pub fields: Vec<BinaryPivotCacheField>,
    pub rows: Vec<BinaryPivotCacheRow>,
    pub rows_decoded: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub record_metadata: Vec<BinaryPivotRecordMetadata>,
    pub source: BinaryRecordEvidence,
    pub other_records: Vec<BinaryRecordEvidence>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BinaryPivotCacheField {
    pub index: u32,
    pub name: String,
    pub flags: u16,
    pub parent_field: u16,
    pub base_field: u16,
    pub declared_unique_item_count: u16,
    pub declared_shared_item_count: u32,
    pub declared_group_item_count: u32,
    pub declared_base_item_count: u32,
    /// Physical dictionary/grouping scalar order. Grouping records can include
    /// boundary values; grouping and shared-reference resolution are not run.
    pub items: Vec<BinaryPivotValue>,
    /// Slice of items indexed by stored SXDBB values. Group labels and range
    /// boundaries remain outside this source-value dictionary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_item_range: Option<BinaryPivotItemRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_item_range: Option<BinaryPivotItemRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range_group: Option<BinaryPivotRangeGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discrete_group_maps: Vec<BinaryPivotDiscreteMap>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub record_metadata: Vec<BinaryPivotRecordMetadata>,
    pub source: BinaryRecordEvidence,
    pub other_records: Vec<BinaryRecordEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotItemRange {
    pub start: u32,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotRangeGroup {
    pub record_offset: u64,
    pub flags: u16,
    /// 0 numeric; 1 seconds; 2 minutes; 3 hours; 4 days; 5 months;
    /// 6 quarters; 7 years. Reserved bits remain in flags.
    pub group_by: u8,
    /// Three physical values: start, end, interval. No grouping is calculated.
    pub boundary_items: BinaryPivotItemRange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotDiscreteMap {
    pub record_offset: u64,
    pub continuation_offsets: Vec<u64>,
    /// Stored base-item-to-group-item mapping, without inventing cache rows.
    /// Cell8 stores 32-bit entries; BIFF5/7 and BIFF8 store 16-bit entries.
    pub item_indices: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BinaryPivotValue {
    pub value: Option<CellValue>,
    pub date_components: Option<BinaryPivotDate>,
    pub source: BinaryRecordEvidence,
    pub continuation_records: Vec<BinaryRecordEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotDate {
    pub year: u16,
    pub month: u16,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BinaryPivotCacheRow {
    pub shared_indices: Vec<BinaryPivotIndex>,
    pub inline_values: Vec<BinaryPivotInlineValue>,
    pub source: Option<BinaryRecordEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryPivotIndex {
    pub field_index: u32,
    pub item_index: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BinaryPivotInlineValue {
    pub field_index: u32,
    pub value: BinaryPivotValue,
}
