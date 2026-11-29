//! Validate relationships between retained formula records without expanding them.

use std::collections::BTreeMap;

use crate::{
    address::{CellAddress, CellRange},
    model::{Cell, FormulaKind},
};

pub(crate) struct Finding {
    pub address: CellAddress,
    pub code: &'static str,
    pub message: &'static str,
}

struct SharedAnchor {
    range: Option<CellRange>,
    duplicate: bool,
}

/// The caller owns diagnostic/source allocation and its budget. `None` is a
/// time-budget checkpoint, including while building the index on valid input.
/// The index is bounded by stored cells; ranges are never enumerated.
pub(crate) fn validate<E>(
    cells: &[Cell],
    mut visit: impl FnMut(Option<Finding>) -> Result<(), E>,
) -> Result<(), E> {
    let mut anchors = BTreeMap::<u32, SharedAnchor>::new();
    // Most stored cells have no formula; the second pass visits only these.
    let mut formula_cells = Vec::new();
    for cell in cells {
        visit(None)?;
        let Some(formula) = &cell.formula else {
            continue;
        };
        formula_cells.push(cell);
        if formula.kind != FormulaKind::Shared || formula.reference.is_none() {
            continue;
        }
        if let Some(index) = formula.shared_index {
            anchors
                .entry(index)
                .and_modify(|anchor| anchor.duplicate = true)
                .or_insert(SharedAnchor {
                    range: formula.range,
                    duplicate: false,
                });
        }
    }
    for cell in formula_cells {
        visit(None)?;
        let Some(formula) = &cell.formula else {
            continue;
        };
        let mut report = |code, message| {
            visit(Some(Finding {
                address: cell.address,
                code,
                message,
            }))
        };
        match formula.kind {
            FormulaKind::Array => {
                if formula.text.is_empty() {
                    report(
                        "array_formula_missing_expression",
                        "Array formula anchor has no expression; original metadata is retained",
                    )?;
                }
                match formula.range {
                    None => report(
                        "array_formula_missing_range",
                        "Array formula anchor has no supported range; original metadata is retained",
                    )?,
                    Some(range) if !range.contains(cell.address) => report(
                        "array_formula_anchor_mismatch",
                        "Array formula anchor lies outside its declared range; original metadata is retained",
                    )?,
                    Some(_) => {}
                }
            }
            FormulaKind::Shared => {
                // Missing si is diagnosed when reading the record.
                let Some(index) = formula.shared_index else {
                    continue;
                };
                // Only ref identifies a master. Non-master shared records may
                // retain expression text, which does not create another master.
                let is_anchor = formula.reference.is_some();
                if is_anchor {
                    if formula.text.is_empty() {
                        report(
                            "shared_formula_missing_expression",
                            "Shared formula anchor declares a range but has no expression; original metadata is retained",
                        )?;
                    }
                    match formula.range {
                        None => report(
                            "shared_formula_missing_range",
                            "Shared formula anchor has no supported range; original metadata is retained",
                        )?,
                        Some(range) if !range.contains(cell.address) => report(
                            "shared_formula_anchor_mismatch",
                            "Shared formula anchor lies outside its declared range; original metadata is retained",
                        )?,
                        Some(_) => {}
                    }
                }
                match anchors.get(&index) {
                    None => report(
                        "shared_formula_missing_anchor",
                        "Shared formula follower has no anchor with its shared index in this sheet; no expression is invented",
                    )?,
                    Some(anchor) if anchor.duplicate => report(
                        "shared_formula_duplicate_anchor",
                        "Shared formula index has multiple anchors in this sheet; no anchor is selected or expression invented",
                    )?,
                    Some(anchor)
                        if !is_anchor
                            && anchor
                                .range
                                .is_some_and(|range| !range.contains(cell.address)) =>
                    {
                        report(
                            "shared_formula_follower_outside_range",
                            "Shared formula follower lies outside its anchor's declared range; no expression is invented",
                        )?
                    }
                    Some(_) => {}
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Formula, StoredCell};

    fn formula(address: &str, kind: FormulaKind, text: &str, reference: Option<&str>) -> Cell {
        let mut cell = Cell::new(address.parse().unwrap(), StoredCell::default());
        cell.formula = Some(Box::new(Formula {
            kind,
            text: text.into(),
            reference: reference.map(str::to_owned),
            range: reference.map(|value| value.parse().unwrap()),
            shared_index: (kind == FormulaKind::Shared).then_some(7),
            ..Formula::default()
        }));
        cell
    }

    fn findings(cells: &[Cell]) -> Vec<(CellAddress, &'static str)> {
        let mut findings = Vec::new();
        validate::<()>(cells, |finding| {
            if let Some(finding) = finding {
                assert!(!finding.message.is_empty());
                findings.push((finding.address, finding.code));
            }
            Ok(())
        })
        .unwrap();
        findings
    }

    #[test]
    fn valid_shared_followers_can_precede_anchor_and_keep_empty_text() {
        let cells = vec![
            formula("B2", FormulaKind::Shared, "", None),
            formula("B1", FormulaKind::Shared, "A1+1", Some("B1:B2")),
            formula("D1", FormulaKind::Array, "SUM(A1:A2)", Some("D1:D2")),
        ];
        let original = cells.clone();
        assert!(findings(&cells).is_empty());
        assert_eq!(cells, original);
    }

    #[test]
    fn plain_cells_between_formulas_keep_order_and_checkpoints() {
        let plain = |address: &str| Cell::new(address.parse().unwrap(), StoredCell::default());
        let cells = vec![
            plain("A1"),
            formula("B1", FormulaKind::Array, "", Some("B1")),
            plain("C1"),
            formula("D1", FormulaKind::Shared, "", None),
            plain("E1"),
        ];
        assert_eq!(
            findings(&cells),
            vec![
                ("B1".parse().unwrap(), "array_formula_missing_expression"),
                ("D1".parse().unwrap(), "shared_formula_missing_anchor"),
            ]
        );
        // Every stored cell is still a time checkpoint while indexing.
        let mut checkpoints = 0;
        validate::<()>(&cells[..1], |finding| {
            checkpoints += usize::from(finding.is_none());
            Ok(())
        })
        .unwrap();
        assert_eq!(checkpoints, 1);
    }

    #[test]
    fn orphan_and_out_of_range_followers_are_reported_at_the_cell() {
        let orphan = formula("B2", FormulaKind::Shared, "", None);
        assert_eq!(
            findings(&[orphan]),
            vec![("B2".parse().unwrap(), "shared_formula_missing_anchor")]
        );
        let cells = vec![
            formula("B1", FormulaKind::Shared, "A1+1", Some("B1:B2")),
            formula("B3", FormulaKind::Shared, "", None),
        ];
        assert_eq!(
            findings(&cells),
            vec![(
                "B3".parse().unwrap(),
                "shared_formula_follower_outside_range"
            )]
        );
    }

    #[test]
    fn shared_followers_with_text_are_not_anchors_and_still_check_ranges() {
        let cells = vec![
            formula("B2", FormulaKind::Shared, "ROW()", None),
            formula("B1", FormulaKind::Shared, "ROW()", Some("B1:B2")),
        ];
        let original = cells.clone();
        assert!(findings(&cells).is_empty());
        assert_eq!(cells, original);
        let mut outside = cells.clone();
        outside[0].address = "B3".parse().unwrap();
        assert_eq!(
            findings(&outside),
            vec![(
                "B3".parse().unwrap(),
                "shared_formula_follower_outside_range"
            )]
        );
    }

    #[test]
    fn duplicate_anchors_are_ambiguous_even_with_equal_expressions() {
        let cells = vec![
            formula("B1", FormulaKind::Shared, "A1+1", Some("B1:B2")),
            formula("B2", FormulaKind::Shared, "A1+1", Some("B1:B2")),
            formula("B3", FormulaKind::Shared, "", None),
        ];
        assert_eq!(
            findings(&cells)
                .iter()
                .map(|(_, code)| *code)
                .collect::<Vec<_>>(),
            vec!["shared_formula_duplicate_anchor"; 3]
        );
    }

    #[test]
    fn inconsistent_anchor_ranges_and_missing_metadata_are_reported() {
        for (cell, expected) in [
            (
                formula("B3", FormulaKind::Array, "A1:A2", Some("B1:B2")),
                "array_formula_anchor_mismatch",
            ),
            (
                formula("B3", FormulaKind::Shared, "A1", Some("B1:B2")),
                "shared_formula_anchor_mismatch",
            ),
            (
                formula("B1", FormulaKind::Array, "A1", None),
                "array_formula_missing_range",
            ),
            (
                formula("B1", FormulaKind::Shared, "A1", None),
                "shared_formula_missing_anchor",
            ),
            (
                formula("B1", FormulaKind::Shared, "", Some("B1:B2")),
                "shared_formula_missing_expression",
            ),
        ] {
            let original = cell.clone();
            assert_eq!(
                findings(std::slice::from_ref(&cell)),
                vec![(cell.address, expected)]
            );
            assert_eq!(cell, original);
        }
    }

    #[test]
    fn budget_callback_can_abort_indexing_and_diagnostics() {
        let cells = vec![formula("B1", FormulaKind::Shared, "", None)];
        assert_eq!(validate(&cells, |_| Err("time")), Err("time"));
        assert_eq!(
            validate(&cells, |finding| if finding.is_some() {
                Err("diagnostic")
            } else {
                Ok(())
            }),
            Err("diagnostic")
        );
    }
}
