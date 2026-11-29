//! Stored string runs, phonetic annotations and binary framing.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Ordered string runs and their source boundaries. Text offsets
/// count Unicode scalar values in the decoded main string, never UTF-8 bytes.
/// Phonetic annotations remain separate from the main string.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichText {
    pub source_part: String,
    pub runs: Vec<RichTextRun>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub phonetic_runs: Vec<PhoneticRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phonetic_properties: Option<RichTextProperty>,
    /// Exact native run/extension bytes and their framing. Unknown metadata
    /// remains separate from decoded text and phonetic annotations.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binary_metadata: Vec<RichTextProperty>,
}

impl RichText {
    /// Count structural allocations too: a shared string with thousands of empty
    /// runs must not expand into arbitrarily many zero-text model objects.
    pub(crate) fn account_usage<E>(
        &self,
        mut account: impl FnMut(&str, usize) -> Result<(), E>,
    ) -> Result<(), E> {
        fn attributes<E>(
            attributes: &BTreeMap<String, String>,
            account: &mut impl FnMut(&str, usize) -> Result<(), E>,
        ) -> Result<(), E> {
            for (key, value) in attributes {
                // Include entry storage and a conservative B-tree pointer allowance.
                account(
                    key,
                    std::mem::size_of::<(String, String)>() + 3 * std::mem::size_of::<usize>(),
                )?;
                account(value, 0)?;
            }
            Ok(())
        }
        fn spans<E>(
            spans: &[RichTextSpan],
            account: &mut impl FnMut(&str, usize) -> Result<(), E>,
        ) -> Result<(), E> {
            for span in spans {
                account("", std::mem::size_of::<RichTextSpan>())?;
                attributes(&span.attributes, account)?;
            }
            Ok(())
        }
        fn property<E>(
            value: &RichTextProperty,
            account: &mut impl FnMut(&str, usize) -> Result<(), E>,
        ) -> Result<(), E> {
            account(&value.name, std::mem::size_of::<RichTextProperty>())?;
            if let Some(namespace) = &value.namespace {
                account(namespace, 0)?;
            }
            account(&value.text, 0)?;
            attributes(&value.attributes, account)?;
            for child in &value.children {
                property(child, account)?;
            }
            Ok(())
        }
        account(&self.source_part, std::mem::size_of::<RichText>())?;
        for run in &self.runs {
            account(&run.kind, std::mem::size_of::<RichTextRun>())?;
            account(&run.source_text, 0)?;
            account(&run.text, 0)?;
            attributes(&run.attributes, &mut account)?;
            spans(&run.text_spans, &mut account)?;
        }
        for run in &self.phonetic_runs {
            account(&run.source_text, std::mem::size_of::<PhoneticRun>())?;
            account(&run.text, 0)?;
            attributes(&run.attributes, &mut account)?;
            spans(&run.text_spans, &mut account)?;
        }
        if let Some(value) = &self.phonetic_properties {
            property(value, &mut account)?;
        }
        for value in &self.binary_metadata {
            property(value, &mut account)?;
        }
        Ok(())
    }
}

/// A source text run. Decorative run properties are omitted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextRun {
    /// Source record kind: `t` / `r` for XML text/runs. Native BIFF8 uses
    /// `biff8_format_run` (SST/RSTRING), `biff8_txo_run` (comments),
    /// `cell8_format_run`, `cell8_txo_run`, or `biff5_format_run`. Dialect-specific `_text`
    /// kinds preserve prefixes without an explicit run; `binary_text` carries
    /// plain text whose binary metadata is retained separately.
    /// Original `ich` positions remain in `attributes`; font indices are omitted.
    pub kind: String,
    /// XML-decoded text before SpreadsheetML `_xHHHH_` decoding, or original
    /// decoded binary text when that format has no such escape layer.
    pub source_text: String,
    /// Decoded text, matching the ordinary cell string value.
    pub text: String,
    pub start_character: u64,
    pub end_character: u64,
    /// Expanded attribute names use `{namespace}local` for qualified names.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
    /// Original `t` boundaries and attributes such as `xml:space`. Offsets are
    /// relative to this run; source offsets refer to `source_text`.
    pub text_spans: Vec<RichTextSpan>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextSpan {
    pub start_character: u64,
    pub end_character: u64,
    pub source_start_character: u64,
    pub source_end_character: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
}

/// Namespace-aware phonetic annotations and original binary framing. Boolean and numeric spellings
/// remain lexical evidence, including present-empty and explicit false values.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichTextProperty {
    pub name: String,
    pub namespace: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<RichTextProperty>,
}

/// Saved phonetic text and its original XML `sb`/`eb` or BIFF8
/// `ichFirst`/`ichMom`/`cchMom` indices. Native indices count UTF-16 code units;
/// they are not coerced into the decoded string's scalar positions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneticRun {
    pub source_text: String,
    pub text: String,
    pub attributes: BTreeMap<String, String>,
    pub text_spans: Vec<RichTextSpan>,
}
