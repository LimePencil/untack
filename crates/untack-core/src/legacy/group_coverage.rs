//! Coverage of Cell8 array and what-if table rectangles after stored row expansion.

use super::{Budget, record::malformed};
use crate::{
    address::{CellAddress, CellRange},
    limits::Limits,
    model::{Cell, CellValue, Diagnostic, FormulaKind, Severity, Sheet},
    package::PackageError,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy)]
pub(super) enum GroupType {
    Array,
    DataTable,
}

impl GroupType {
    fn description(self) -> (&'static str, FormulaKind, &'static str) {
        match self {
            Self::Array => (
                "array formula",
                FormulaKind::Array,
                "legacy_array_member_overridden",
            ),
            Self::DataTable => (
                "data table",
                FormulaKind::DataTable,
                "legacy_data_table_member_overridden",
            ),
        }
    }

    pub(super) fn incomplete(self, range: CellRange, members: u64) -> PackageError {
        let (label, _, _) = self.description();
        malformed(format!(
            "{label} {range} has {members} saved member cells, expected {}",
            range.cell_count()
        ))
    }
}

pub(super) struct Cell8Coverage<'a> {
    cells: &'a BTreeMap<CellAddress, Cell>,
    has_repeats: bool,
    checked: u64,
    replacements: BTreeSet<CellAddress>,
}

impl<'a> Cell8Coverage<'a> {
    pub(super) fn new(cells: &'a BTreeMap<CellAddress, Cell>, has_repeats: bool) -> Self {
        Self {
            cells,
            has_repeats,
            checked: 0,
            replacements: BTreeSet::new(),
        }
    }

    pub(super) fn check(
        &mut self,
        group: GroupType,
        range: CellRange,
        members: u64,
        sheet: &mut Sheet,
        budget: &mut Budget<'_>,
    ) -> Result<(), PackageError> {
        budget.time()?;
        if members == range.cell_count() {
            return Ok(());
        }
        let (_, kind, diagnostic_code) = group.description();
        let allow_missing = matches!(group, GroupType::Array)
            && members == 1
            && range.width() == 1
            && !self.has_repeats;
        let before = self.replacements.len();
        let cells = self.cells;
        let first = range.start();
        let last = range.end();
        let mut missing = 0;
        for row in first.row()..=last.row() {
            let start = CellAddress::new(row, first.column()).unwrap();
            let end = CellAddress::new(row, last.column()).unwrap();
            let mut occupied = 0;
            for (&address, cell) in cells.range(start..=end) {
                self.check_position(budget)?;
                occupied += 1;
                if cell
                    .formula
                    .as_ref()
                    .is_some_and(|formula| formula.kind == kind && formula.range == Some(range))
                {
                    continue;
                }
                if !is_physical_replacement(cell) || self.replacements.contains(&address) {
                    return Err(group.incomplete(range, members));
                }
                budget.metadata_item()?;
                self.replacements.insert(address);
            }
            if occupied != range.width() {
                if !allow_missing {
                    return Err(group.incomplete(range, members));
                }
                self.check_position(budget)?;
                missing += 1;
            }
        }
        if missing != 0 {
            let message = format!(
                "Array formula {range} has no saved cell at {missing} of its {} positions",
                range.cell_count()
            );
            report(sheet, budget, "legacy_array_saved_members_missing", message)?;
        }
        let replaced = self.replacements.len() - before;
        if replaced != 0 {
            let label = match group {
                GroupType::Array => "Array formula",
                GroupType::DataTable => "Data table",
            };
            let message = format!(
                "{label} {range} has {replaced} separately stored cell(s) within its declared range"
            );
            report(sheet, budget, diagnostic_code, message)?;
        }
        Ok(())
    }

    fn check_position(&mut self, budget: &Budget<'_>) -> Result<(), PackageError> {
        self.checked += 1;
        Limits::check(
            "Cell8 formula group coverage cells",
            self.checked,
            budget.limits.max_cells,
        )?;
        budget.time()
    }
}

fn is_physical_replacement(cell: &Cell) -> bool {
    cell.binary_source.is_some()
        && !cell
            .derived
            .iter()
            .any(|item| item.kind == "binary_row_repetition")
        && match &cell.formula {
            Some(formula) => formula.kind == FormulaKind::Normal,
            None => cell
                .stored
                .value
                .as_ref()
                .is_some_and(|value| *value != CellValue::Blank),
        }
}

pub(super) fn could_be_replaced_anchor(anchor: CellAddress, follower: CellAddress) -> bool {
    anchor != follower && anchor.row() <= follower.row() && anchor.column() <= follower.column()
}

pub(super) fn is_earlier_replacement(
    cells: &BTreeMap<CellAddress, Cell>,
    anchor: CellAddress,
    follower_offset: usize,
) -> bool {
    cells.get(&anchor).is_some_and(|cell| {
        is_physical_replacement(cell)
            && cell
                .binary_source
                .as_ref()
                .is_some_and(|source| source.offset < follower_offset as u64)
    })
}

pub(super) fn report(
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    code: &'static str,
    message: String,
) -> Result<(), PackageError> {
    budget.metadata_item()?;
    budget.text(&message)?;
    budget.text(&sheet.part)?;
    let mut diagnostic = Diagnostic::new(code, Severity::Info, message);
    diagnostic.part = Some(sheet.part.clone());
    sheet.diagnostics.push(diagnostic);
    Ok(())
}
