//! Record inventory reconciled with decoded worksheet rules.
//! IDs follow MS-XLS By Number and the record IDs observed in saved legacy files:
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/43684742-8fcd-4fcd-92df-157d8d7241f9>

use super::{Budget, record::Record};
use crate::{
    model::{CoverageStatus, FeatureCoverage, Sheet},
    package::PackageError,
};
use std::collections::BTreeMap;

pub(super) fn unsupported_metadata(
    records: &[Record<'_>],
    stream_name: &str,
    cell8: bool,
    sheets: &[Sheet],
    budget: &mut Budget<'_>,
) -> Result<Vec<FeatureCoverage>, PackageError> {
    let mut counts = BTreeMap::<&str, BTreeMap<u16, usize>>::new();
    for record in records {
        budget.time()?;
        let feature = match record.id {
            0x01b2 | 0x01be => "data_validation",
            0x00b0 => "pivot_tables",
            0x00eb..=0x00ed => "drawings",
            _ => continue,
        };
        *counts
            .entry(feature)
            .or_default()
            .entry(record.id)
            .or_default() += 1;
    }
    let mut result = Vec::new();
    for feature in ["data_validation", "pivot_tables", "drawings"] {
        let mut coverage = FeatureCoverage::new(feature, CoverageStatus::Unverified);
        if let Some(ids) = counts.get(feature) {
            coverage.status = CoverageStatus::PresentButUnsupported;
            coverage.parts.push(stream_name.to_owned());
            let records = ids
                .iter()
                .map(|(id, count)| format!("0x{id:04x}: {count}"))
                .collect::<Vec<_>>()
                .join(", ");
            let detail = if feature == "data_validation" {
                let decoded_headers = sheets
                    .iter()
                    .filter(|s| s.data_validations.is_some())
                    .count();
                let decoded_rules = sheets
                    .iter()
                    .filter_map(|s| s.data_validations.as_ref())
                    .map(|g| g.rules.len())
                    .sum::<usize>();
                let expected_headers = *ids.get(&0x01b2).unwrap_or(&0);
                let expected_rules = *ids.get(&0x01be).unwrap_or(&0);
                let unknown_rule_fields = sheets
                    .iter()
                    .filter_map(|sheet| sheet.data_validations.as_ref())
                    .flat_map(|group| &group.rules)
                    .filter(|rule| {
                        rule.validation_type.is_none()
                            || rule.error_style.is_none()
                            || rule.ime_mode.is_none()
                            || [&rule.binary_formula1, &rule.binary_formula2]
                                .into_iter()
                                .flatten()
                                .any(|formula| {
                                    !formula.token_bytes_hex.is_empty()
                                        && formula.decoded_formula.is_none()
                                })
                            || (matches!(
                                rule.validation_type.as_deref(),
                                Some("whole" | "decimal" | "date" | "time" | "textLength")
                            ) && rule.operator.is_none())
                    })
                    .count();
                if decoded_headers == expected_headers
                    && decoded_rules == expected_rules
                    && unknown_rule_fields == 0
                {
                    coverage.status = CoverageStatus::Extracted;
                }
                for sheet in sheets.iter().filter(|s| s.data_validations.is_some()) {
                    budget.text(&sheet.id)?;
                    coverage.sheet_ids.push(sheet.id.clone());
                }
                format!(
                    "Legacy records present ({records}); decoded {decoded_headers} data-validation collections and {decoded_rules} rules. {unknown_rule_fields} rules have unresolved fields or formulas. Saved expressions are not evaluated."
                )
            } else if feature == "pivot_tables" {
                let decoded = sheets
                    .iter()
                    .map(|sheet| sheet.binary_pivot_tables.len())
                    .sum::<usize>();
                let dialect = if cell8 { "Cell8" } else { "BIFF8" };
                format!(
                    "Legacy records present ({records}); {decoded} stored {dialect} PivotTable structures decoded with original binary evidence. Pivot refresh, rendered results, OLAP, grouping and filter semantics remain unsupported; pivot_structures separately reports decoded metadata and cache coverage."
                )
            } else {
                format!(
                    "Legacy records present ({records}); record semantics are not decoded. Style definitions alone do not establish application to cells."
                )
            };
            budget.text(&detail)?;
            coverage.detail = Some(detail);
        }
        // A missing known ID does not rule out producer-specific encodings.
        result.push(coverage);
    }
    Ok(result)
}
