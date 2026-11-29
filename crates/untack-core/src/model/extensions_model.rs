//! Source XML extensions retained independently of semantic interpretation.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Legacy VML sometimes contains HTML-style markup that is not well-formed XML.
/// Such a part is retained byte-for-byte without repairing or interpreting it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpaqueExtensionContent {
    pub source_part: String,
    pub content_type: Option<String>,
    pub raw_hex: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionName {
    pub namespace: Option<String>,
    pub local_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionAttribute {
    pub name: ExtensionName,
    pub value: String,
}

/// Direct text at its original child boundary. XML entities are decoded; this
/// is lexical XML content, not SpreadsheetML escape decoding or rendered text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionTextSegment {
    pub before_child: u32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionElement {
    pub name: ExtensionName,
    pub attributes: Vec<ExtensionAttribute>,
    pub text_segments: Vec<ExtensionTextSegment>,
    pub children: Vec<ExtensionElement>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionContentKind {
    /// Source subtree excluding recognized decoration, including unselected
    /// compatibility branches. Mixed text offsets index retained children.
    Element,
    /// Only qualified extension attributes of a standard element; its ordinary
    /// text and children belong to their normal model projections.
    Attributes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtensionContent {
    pub source_part: String,
    /// One-based start-element ordinal in the original XML part, not a byte
    /// offset. It includes standard records discarded by streaming readers.
    pub source_element_index: u64,
    /// Original expanded ancestor names, from document root to parent.
    pub ancestors: Vec<ExtensionName>,
    /// Effective prefix bindings at this source element, including declarations
    /// inherited from ancestors; useful for prefix-valued extension attributes.
    pub namespace_bindings: BTreeMap<String, String>,
    pub kind: ExtensionContentKind,
    pub element: ExtensionElement,
}
