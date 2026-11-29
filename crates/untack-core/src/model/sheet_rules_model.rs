//! Stored worksheet rules. Validation formulas are evidence, not evaluated.

use crate::{address::CellRange, model::BinaryRecordEvidence};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A source XML element with expanded names; attribute values and direct text
/// are retained after XML entity decoding. This is not a byte-for-byte XML copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleXmlElement {
    pub namespace: Option<String>,
    pub name: String,
    pub attributes: BTreeMap<String, String>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<RuleXmlElement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleRanges {
    /// Original `sqref` spelling, including ordering and whitespace.
    pub sqref: Option<String>,
    pub ranges: Vec<CellRange>,
    /// Tokens that cannot be represented by bounded A1 rectangles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub invalid_references: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataValidations {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binary_additional_sources: Vec<BinaryRecordEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_source: Option<BinaryRecordEvidence>,
    pub source_part: String,
    pub disable_prompts: Option<bool>,
    pub x_window: Option<u32>,
    pub y_window: Option<u32>,
    pub declared_count: Option<u32>,
    pub attributes: BTreeMap<String, String>,
    pub rules: Vec<DataValidation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_elements: Vec<RuleXmlElement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataValidation {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binary_additional_sources: Vec<BinaryRecordEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_source: Option<BinaryRecordEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_formula1: Option<BinaryRuleFormula>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_formula2: Option<BinaryRuleFormula>,
    pub references: RuleRanges,
    pub validation_type: Option<String>,
    pub operator: Option<String>,
    pub error_style: Option<String>,
    pub ime_mode: Option<String>,
    pub allow_blank: Option<bool>,
    /// Stored flag, without interpreting its application-specific UI behavior.
    pub show_drop_down: Option<bool>,
    pub show_input_message: Option<bool>,
    pub show_error_message: Option<bool>,
    pub error_title: Option<String>,
    pub error: Option<String>,
    pub prompt_title: Option<String>,
    pub prompt: Option<String>,
    /// None and a present empty formula remain distinct. List formulas retain
    /// their original quotes; inline list strings are not split or executed.
    pub formula1: Option<String>,
    pub formula2: Option<String>,
    pub attributes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_elements: Vec<RuleXmlElement>,
}

/// BIFF formula bytes belong to a rule record, not a stored cell formula.
/// Decoded text, when available, is derived without evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryRuleFormula {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub binary_additional_sources: Vec<BinaryRecordEvidence>,
    pub source_record: BinaryRecordEvidence,
    pub token_bytes_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_bytes_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decoded_formula: Option<String>,
}

/// An Office 2010 rule group, retained separately from its standard fallback.

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataValidationsExtension {
    pub source_namespace: String,
    pub extension_uri: Option<String>,
    pub validations: DataValidations,
    /// Corresponds one-for-one to `validations.rules`.
    pub rule_metadata: Vec<DataValidationExtensionMetadata>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataValidationExtensionMetadata {
    /// The revision namespace's uid, when explicitly stored.
    pub source_uid: Option<String>,
    /// Only source-ID matches are associated. Overlapping ranges alone do not
    /// establish that two independently stored validations are the same rule.
    pub standard_fallbacks: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SheetRuleCounts {
    pub standard_validation_rules: u64,
    pub extended_validation_rules: u64,
    pub linked_validation_rules: u64,
    pub logical_validation_rules: Option<u64>,
}

/// Count records and explicitly linked logical rules without treating an x14
/// validation supplement and its standard fallback as two independent rules.
/// Ambiguous/missing supplement links stay unknown rather than being guessed.
pub fn sheet_rule_counts(sheet: &crate::model::Sheet) -> SheetRuleCounts {
    let standard_validation_rules = sheet
        .data_validations
        .as_ref()
        .map_or(0, |g| g.rules.len() as u64);
    let extended_validation_rules = sheet
        .data_validation_extensions
        .iter()
        .map(|g| g.validations.rules.len() as u64)
        .sum::<u64>();
    let mut linked_validation_rules = 0;
    let mut validation_links = std::collections::BTreeSet::new();
    let mut validation_known = sheet
        .data_validation_extensions
        .iter()
        .all(|g| g.rule_metadata.len() == g.validations.rules.len());
    for metadata in sheet
        .data_validation_extensions
        .iter()
        .flat_map(|g| &g.rule_metadata)
    {
        if let [link] = metadata.standard_fallbacks.as_slice() {
            validation_known &= validation_links.insert(*link);
            validation_known &= sheet
                .data_validations
                .as_ref()
                .and_then(|g| g.rules.get(*link as usize))
                .is_some();
            linked_validation_rules += 1;
        } else if !metadata.standard_fallbacks.is_empty() {
            validation_known = false;
        }
    }
    SheetRuleCounts {
        standard_validation_rules,
        extended_validation_rules,
        linked_validation_rules,
        logical_validation_rules: validation_known
            .then(|| {
                standard_validation_rules
                    .checked_add(extended_validation_rules)
                    .and_then(|n| n.checked_sub(linked_validation_rules))
            })
            .flatten(),
    }
}
