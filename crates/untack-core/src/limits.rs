//! Bounded defaults shared by package extraction and agent responses.

use serde::{Deserialize, Serialize};
use std::{error::Error, fmt, num::NonZeroU32, time::Instant};

const MIB: u64 = 1024 * 1024;

pub(crate) struct SheetLimit {
    maximum: usize,
    pub truncated_from: Option<usize>,
}

impl SheetLimit {
    pub const CODE: &str = "sheet_limit_reached";

    pub fn new(requested: NonZeroU32, limits: &Limits) -> Self {
        Self {
            maximum: u64::from(requested.get()).min(limits.max_sheets) as usize,
            truncated_from: None,
        }
    }

    pub fn apply(&mut self, count: usize) -> Option<(usize, String)> {
        let retained = self.maximum;
        if count <= retained {
            return None;
        }
        self.truncated_from = Some(count);
        Some((
            retained,
            format!("Retained the first {retained} of {count} workbook sheets"),
        ))
    }
}

/// Extraction and response budgets. These are work limits, not a hard RSS cap.
///
/// Readers must check actual bytes and records as well as declared ZIP metadata.
/// A zero budget disables that resource; it never means unlimited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub max_input_bytes: u64,
    pub max_zip_entries: u64,
    /// Physical records in a legacy binary Workbook stream.
    pub max_binary_records: u64,
    pub max_expanded_bytes: u64,
    pub max_part_bytes: u64,
    pub max_xml_part_bytes: u64,
    pub max_xml_name_bytes: u64,
    pub max_xml_depth: u64,
    pub max_xml_nodes: u64,
    pub max_xml_retained_bytes: u64,
    pub max_sheets: u64,
    pub max_shared_strings: u64,
    pub max_shared_string_bytes: u64,
    pub max_cells: u64,
    /// Retained metadata objects, including styles, rules, pivots, drawing and rich text.
    pub max_metadata_items: u64,
    pub max_string_bytes: u64,
    pub max_decoded_text_bytes: u64,
    pub max_processing_millis: u64,
    /// Password derivation rounds, checked before the noninterruptible hash loop.
    pub max_encryption_iterations: u64,
    pub max_output_bytes: u64,
    pub max_response_items: u64,
    pub max_preview_chars: u64,
    pub max_content_chunk_chars: u64,
}

/// Compatibility name for callers describing the extraction budget explicitly.
pub type ExtractionLimits = Limits;

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: 64 * MIB,
            max_zip_entries: 4096,
            max_binary_records: 2_000_000,
            max_expanded_bytes: 256 * MIB,
            max_part_bytes: 64 * MIB,
            max_xml_part_bytes: 32 * MIB,
            max_xml_name_bytes: 4096,
            max_xml_depth: 128,
            max_xml_nodes: 2_000_000,
            max_xml_retained_bytes: 64 * MIB,
            max_sheets: 256,
            max_shared_strings: 1_000_000,
            max_shared_string_bytes: 64 * MIB,
            max_cells: 3_000_000,
            max_metadata_items: 2_000_000,
            max_string_bytes: 8 * MIB,
            max_decoded_text_bytes: 128 * MIB,
            max_processing_millis: 30_000,
            max_encryption_iterations: 1_000_000,
            max_output_bytes: 8 * MIB,
            max_response_items: 1000,
            max_preview_chars: 256,
            max_content_chunk_chars: 65_536,
        }
    }
}

impl Limits {
    /// Check a counted resource without overflow-prone subtraction.
    #[inline]
    pub fn check(resource: &str, actual: u64, limit: u64) -> Result<(), LimitError> {
        if actual > limit {
            Err(LimitError::new(resource, limit, actual))
        } else {
            Ok(())
        }
    }

    pub(crate) fn check_processing_time(&self, started: Instant) -> Result<(), LimitError> {
        let actual = if self.max_processing_millis == 0 {
            1
        } else {
            started.elapsed().as_millis().min(u64::MAX as u128) as u64
        };
        Self::check(
            "processing milliseconds",
            actual,
            self.max_processing_millis,
        )
    }

    /// Check relationships required for useful bounded responses.
    pub fn validate(&self) -> Result<(), LimitError> {
        // Other zero budgets are valid and deliberately allow no work.
        for (resource, value) in [
            ("response items", self.max_response_items),
            ("output bytes", self.max_output_bytes),
            ("content chunk characters", self.max_content_chunk_chars),
        ] {
            if value == 0 {
                return Err(LimitError::new(resource, 0, 1));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LimitError {
    pub resource: String,
    pub limit: u64,
    pub actual: u64,
}

impl LimitError {
    pub fn new(resource: impl Into<String>, limit: u64, actual: u64) -> Self {
        Self {
            resource: resource.into(),
            limit,
            actual,
        }
    }
}

impl fmt::Display for LimitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "resource limit exceeded for {}: {} > {}",
            self.resource, self.actual, self.limit
        )
    }
}

impl Error for LimitError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_check_boundaries_without_treating_zero_as_unlimited() {
        assert!(Limits::check("cells", 5, 5).is_ok());
        assert_eq!(Limits::check("cells", 6, 5).unwrap_err().actual, 6);
        assert!(Limits::check("cells", 0, 0).is_ok());
        assert!(Limits::check("cells", 1, 0).is_err());
        assert!(Limits::check("bytes", u64::MAX, u64::MAX).is_ok());
    }

    #[test]
    fn partial_configuration_retains_bounded_defaults() {
        let limits: Limits = serde_json::from_str(r#"{"max_cells":42}"#).unwrap();
        assert_eq!(limits.max_cells, 42);
        assert_eq!(limits.max_output_bytes, 8 * MIB);
        limits.validate().unwrap();
    }

    #[test]
    fn configuration_typos_cannot_silently_relax_budgets() {
        assert!(serde_json::from_str::<Limits>(r#"{"max_text_bytes":1}"#).is_err());
    }
}
