//! Saved XML map identities and their worksheet bindings. XPath expressions,
//! embedded schemas, schema locations, and data connections are never executed.

use crate::{address::CellRange, model::ExtendedMetadataElement};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One workbook XML Maps part. The lexical namespace declaration string belongs
/// to these XPath expressions; it is retained without interpreting prefixes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlMapInfo {
    pub source_part: String,
    pub relationship_id: String,
    pub source_element_index: u64,
    pub selection_namespaces: Option<String>,
    pub attributes: BTreeMap<String, String>,
    pub schemas: Vec<XmlMapSchema>,
    pub maps: Vec<XmlMap>,
    pub properties: Vec<ExtendedMetadataElement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlMapSchema {
    pub source_element_index: u64,
    pub id: Option<String>,
    pub namespace: Option<String>,
    /// Saved schema reference only; no package or network lookup is performed.
    pub schema_ref: Option<String>,
    pub attributes: BTreeMap<String, String>,
    /// Embedded schema XML remains evidence, not a compiled validation schema.
    pub properties: Vec<ExtendedMetadataElement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlMap {
    pub source_element_index: u64,
    pub id: Option<u32>,
    pub name: Option<String>,
    pub root_element: Option<String>,
    pub schema_id: Option<String>,
    /// Only explicit source flags are projected; defaults are not applied.
    pub show_import_export_validation_errors: Option<bool>,
    pub auto_fit: Option<bool>,
    pub append: Option<bool>,
    pub preserve_sort_af_layout: Option<bool>,
    pub preserve_format: Option<bool>,
    pub data_binding: Option<XmlMapDataBinding>,
    pub attributes: BTreeMap<String, String>,
    pub properties: Vec<ExtendedMetadataElement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlMapDataBinding {
    pub source_element_index: u64,
    pub name: Option<String>,
    pub file_binding: Option<bool>,
    pub connection_id: Option<u32>,
    pub file_binding_name: Option<String>,
    pub load_mode: Option<u32>,
    pub attributes: BTreeMap<String, String>,
    pub properties: Vec<ExtendedMetadataElement>,
}

/// Common saved `xmlPr` / `xmlColumnPr` fields. `map_id` refers to the workbook's
/// saved XML map ID, and does not imply a successful or unique association.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlMappingProperties {
    pub source_element_index: u64,
    pub map_id: Option<u32>,
    /// XML-decoded lexical expression. No XPath normalization or evaluation.
    pub xpath: Option<String>,
    pub xml_data_type: Option<String>,
    pub attributes: BTreeMap<String, String>,
    pub properties: Vec<ExtendedMetadataElement>,
}

/// One physical `singleXmlCell`, including an anchor without a stored cell.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlCellBinding {
    pub source_part: String,
    pub relationship_id: String,
    pub source_element_index: u64,
    pub id: Option<u32>,
    pub reference: Option<String>,
    /// Present only when the source reference is one supported cell address.
    pub range: Option<CellRange>,
    pub connection_id: Option<u32>,
    pub cell_property_id: Option<u32>,
    pub unique_name: Option<String>,
    pub cell_properties_attributes: Option<BTreeMap<String, String>>,
    pub mapping: Option<XmlMappingProperties>,
    pub attributes: BTreeMap<String, String>,
    /// All source children, including unrecognized XML and mapping properties.
    pub properties: Vec<ExtendedMetadataElement>,
}

/// One physical table-column XML binding. Source column order is explicit;
/// `column_id` is an identifier, never treated as a worksheet column number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlTableBinding {
    pub source_part: String,
    pub relationship_id: String,
    pub source_element_index: u64,
    pub table_id: Option<u32>,
    pub table_name: Option<String>,
    pub table_reference: Option<String>,
    pub table_range: Option<CellRange>,
    pub table_attributes: BTreeMap<String, String>,
    /// Zero-based position in the table's saved tableColumn collection.
    pub column_index: u32,
    pub column_id: Option<u32>,
    pub column_name: Option<String>,
    pub column_attributes: BTreeMap<String, String>,
    pub denormalized: Option<bool>,
    pub mapping: XmlMappingProperties,
    /// All column children, including the original XML mapping element.
    pub properties: Vec<ExtendedMetadataElement>,
}
