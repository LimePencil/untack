//! Stored threaded conversation metadata. No collaboration,
//! identity-provider lookup, formula evaluation, or rendering is performed.

use crate::address::CellRange;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Effective XML evidence. Expanded attribute names use `{namespace}local`.
/// Text is XML-decoded character data, before SpreadsheetML text escapes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtendedMetadataElement {
    pub name: String,
    pub namespace: Option<String>,
    pub attributes: BTreeMap<String, String>,
    pub text: String,
    pub children: Vec<ExtendedMetadataElement>,
}

/// A saved person identity. Identifier strings remain exact; there is no
/// inferred connection to an account beyond the original package attributes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub source_part: String,
    pub relationship_id: String,
    pub id: Option<String>,
    pub display_name: Option<String>,
    pub user_id: Option<String>,
    pub provider_id: Option<String>,
    pub attributes: BTreeMap<String, String>,
    pub properties: Vec<ExtendedMetadataElement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadedCommentMention {
    /// Original `mentionpersonId` and `mentionId` identifiers.
    pub person_id: Option<String>,
    pub id: Option<String>,
    /// Original source indices. They are not converted to UTF-8 byte offsets or
    /// used to rewrite text or substitute a person's display name.
    pub start_index: Option<u32>,
    pub length: Option<u32>,
    pub attributes: BTreeMap<String, String>,
}

/// One physical threaded comment, in source order. Replies retain their own
/// IDs and parent IDs. Missing anchors remain absent; no cell is fabricated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadedComment {
    pub source_part: String,
    pub relationship_id: String,
    pub reference: Option<String>,
    pub range: Option<CellRange>,
    pub person_id: Option<String>,
    pub id: Option<String>,
    pub parent_id: Option<String>,
    /// Lexical timestamp, without assigning a timezone to missing offsets.
    pub date_time: Option<String>,
    pub done: Option<bool>,
    /// Missing text differs from present-empty text. The lexical projection is
    /// retained separately from one-pass SpreadsheetML escape decoding.
    pub source_text: Option<String>,
    pub text: Option<String>,
    pub mentions: Vec<ThreadedCommentMention>,
    pub attributes: BTreeMap<String, String>,
    /// All child XML, including text, mentions and future extension metadata.
    pub properties: Vec<ExtendedMetadataElement>,
}
