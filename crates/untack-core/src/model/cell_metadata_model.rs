//! Saved SpreadsheetML metadata links and rich values. Indices and lexical
//! values are evidence; these models never replace or calculate cell values.

use super::{DrawingRelationshipReference, ExtendedMetadataElement};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellMetadataReference {
    /// Original Office `cm` and `vm` indices. Positive values are one-based;
    /// zero is retained as the Office no-metadata sentinel.
    pub cell_metadata_index: Option<u32>,
    pub value_metadata_index: Option<u32>,
    /// Set only when a single saved Metadata part can be identified.
    pub metadata_part: Option<String>,
    /// Exact unqualified cm/vm spellings, including malformed index text.
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellMetadataType {
    /// One-based source position addressed by an rc/@t attribute.
    pub index: u32,
    pub name: Option<String>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellMetadataRecord {
    /// Original rc/@t, a one-based metadataTypes index.
    pub metadata_type_index: Option<u32>,
    /// Original rc/@v, a zero-based futureMetadata block index.
    pub metadata_record_index: Option<u32>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellMetadataBlock {
    /// One-based source position addressed by a worksheet cm/vm attribute.
    pub index: u32,
    pub records: Vec<CellMetadataRecord>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedDynamicArrayProperties {
    pub dynamic: Option<bool>,
    /// Retained saved fCollapsed value, without assigning it behavior.
    pub collapsed: Option<bool>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FutureCellMetadataBlock {
    /// Zero-based source position addressed by rc/@v.
    pub index: u32,
    pub dynamic_arrays: Vec<SavedDynamicArrayProperties>,
    /// Saved richdata rvb/@i indices, into the zero-based rich-value list.
    pub rich_value_indices: Vec<Option<u32>>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FutureCellMetadata {
    /// Matches metadataType/@name; identifiers are not guessed or normalized.
    pub name: Option<String>,
    pub blocks: Vec<FutureCellMetadataBlock>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellMetadataPart {
    pub source_part: String,
    pub relationship_source_part: String,
    pub relationship_id: String,
    pub metadata_types: Vec<CellMetadataType>,
    pub future_metadata: Vec<FutureCellMetadata>,
    pub cell_metadata: Vec<CellMetadataBlock>,
    pub value_metadata: Vec<CellMetadataBlock>,
    pub attributes: BTreeMap<String, String>,
    /// All effective child XML, including unknown metadata and exact flags.
    /// Unselected compatibility branches remain in extension_content.
    pub properties: Vec<ExtendedMetadataElement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichValueKey {
    pub name: Option<String>,
    /// Explicit source type only: absent types are not materialized defaults.
    pub value_type: Option<String>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichValueStructure {
    pub index: u32,
    pub value_type: Option<String>,
    pub keys: Vec<RichValueKey>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichValueScalar {
    /// XML-decoded source character data and one-pass ST_Xstring decoding.
    pub source_text: String,
    pub text: String,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichValueRecord {
    pub index: u32,
    /// Zero-based rv/@s index into the saved rich-value structures.
    pub structure_index: Option<u32>,
    /// Values match structure keys by their source positions; integers and
    /// errors remain lexical and never change the worksheet's cached value.
    pub values: Vec<RichValueScalar>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichValueKeyFlag {
    pub name: Option<String>,
    pub value: Option<bool>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichValueKeyFlags {
    pub name: Option<String>,
    pub flags: Vec<RichValueKeyFlag>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichValueRelationship {
    /// Zero-based source position used by _rvRel:LocalImageIdentifier.
    pub index: u32,
    pub relationship_id: Option<String>,
    /// Saved package relationship evidence. External targets are never read.
    pub relationship: Option<DrawingRelationshipReference>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RichValueContent {
    Data {
        values: Vec<RichValueRecord>,
    },
    Structures {
        structures: Vec<RichValueStructure>,
    },
    Types {
        global_key_flags: Vec<RichValueKeyFlags>,
    },
    Relationships {
        relationships: Vec<RichValueRelationship>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichValuePart {
    pub source_part: String,
    pub relationship_source_part: String,
    pub relationship_id: String,
    pub content: RichValueContent,
    pub attributes: BTreeMap<String, String>,
    /// Complete effective root children, including fallbacks and future data.
    pub properties: Vec<ExtendedMetadataElement>,
}
