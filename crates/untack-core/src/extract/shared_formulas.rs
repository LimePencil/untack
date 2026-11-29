//! Reconstruct shared followers separately from their original formula records.

use super::*;
mod a1;

struct Group {
    master: usize,
    duplicate: bool,
    followers: Vec<usize>,
}

pub(super) fn derive(
    sheet: &mut Sheet,
    hash: &FileHash,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    let mut groups = BTreeMap::<u32, Group>::new();
    for (index, cell) in sheet.cells.iter().enumerate() {
        // Most sheets have no shared groups. Keep this sparse index scan cheap
        // while still bounding the interval between time-budget checkpoints.
        if index % 1024 == 0 {
            budget.check_time()?;
        }
        let Some(formula) = &cell.formula else {
            continue;
        };
        if formula.kind != FormulaKind::Shared || formula.reference.is_none() {
            continue;
        }
        if let Some(si) = formula.shared_index {
            groups
                .entry(si)
                .and_modify(|group| group.duplicate = true)
                .or_insert(Group {
                    master: index,
                    duplicate: false,
                    followers: Vec::new(),
                });
        }
    }
    budget.check_time()?;
    if groups.is_empty() {
        return Ok(());
    }
    for (index, cell) in sheet.cells.iter().enumerate() {
        if index % 1024 == 0 {
            budget.check_time()?;
        }
        if let Some(formula) = &cell.formula
            && formula.kind == FormulaKind::Shared
            && formula.reference.is_none()
            && let Some(group) = formula.shared_index.and_then(|si| groups.get_mut(&si))
        {
            group.followers.push(index);
        }
    }
    budget.check_time()?;
    // Keep only one compiled master at a time. Neither master text nor a dense
    // rectangle is copied; follower indices are bounded by retained cells.
    for (index, group) in groups.values().enumerate() {
        if index % 1024 == 0 {
            budget.check_time()?;
        }
        if group.duplicate || group.followers.is_empty() {
            continue;
        }
        derive_group(group, sheet, hash, budget, features)?;
    }
    budget.check_time()?;
    Ok(())
}

fn derive_group(
    group: &Group,
    sheet: &mut Sheet,
    hash: &FileHash,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    let master = &sheet.cells[group.master];
    let original = master.formula.as_ref().unwrap();
    let Some(range) = original
        .range
        .filter(|range| range.contains(master.address))
    else {
        return Ok(());
    };
    if original.text.is_empty() {
        return Ok(());
    }
    let template_text = original.derived_expression_text().unwrap_or(&original.text);
    let template = a1::Template::compile(template_text, || budget.check_time())?;
    for &index in &group.followers {
        budget.check_time()?;
        let follower = &sheet.cells[index];
        let master = &sheet.cells[group.master];
        let original = master.formula.as_ref().unwrap();
        if !range.contains(follower.address) {
            // The metadata validator already cites these malformed groups.
            continue;
        }
        let expression = match &template {
            Some(template) => template.translate(
                original.derived_expression_text().unwrap_or(&original.text),
                master.address,
                follower.address,
                budget.limits.max_string_bytes,
                || budget.check_time(),
            )?,
            None => None,
        };
        let Some(expression) = expression else {
            mark(features, "formula_metadata", &sheet.part, true);
            diagnostic(
                &mut sheet.diagnostics,
                budget,
                "shared_formula_expression_unsupported",
                "Shared formula reference translation is unsupported or leaves the worksheet grid; original metadata and saved result are retained",
                &sheet.part,
                Some(source(hash, &sheet.id, follower.address)),
                Severity::Warning,
            )?;
            continue;
        };
        budget.text(&expression)?;
        budget.metadata_item()?;
        let evidence = DerivedContent {
            kind: copied("shared_formula_expression", budget)?,
            value: serde_json::Value::String(expression),
            provenance: DerivationProvenance {
                method: copied("ooxml_shared_formula_a1_translation", budget)?,
                version: Some(copied("1", budget)?),
                sources: vec![
                    source(hash, &sheet.id, master.address),
                    source(hash, &sheet.id, follower.address),
                ],
                assumptions: vec![copied(
                    "Relative A1 axes use the follower's offset from the unique sheet-local master. Absolute axes stay fixed; no formula evaluation.",
                    budget,
                )?],
            },
        };
        sheet.cells[index]
            .formula
            .as_mut()
            .unwrap()
            .derived_expression = Some(evidence);
    }
    Ok(())
}
