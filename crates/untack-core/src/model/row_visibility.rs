use super::Sheet;
use crate::address::CellRange;

#[derive(Default)]
pub(crate) struct RowVisibility {
    hidden_by_default: bool,
    exceptions: Vec<u32>,
}

impl RowVisibility {
    pub(crate) fn from_sheet<E>(
        sheet: &Sheet,
        mut check_time: impl FnMut() -> Result<(), E>,
    ) -> Result<Self, E> {
        let hidden_by_default = sheet.rows_hidden_by_default;
        let mut exceptions = Vec::new();
        let mut explicit_hidden = Vec::new();
        for row in &sheet.rows {
            check_time()?;
            if row.hidden != hidden_by_default {
                exceptions.push(row.row);
            } else if row.hidden {
                explicit_hidden.push(row.row);
            }
        }
        exceptions.sort_unstable();
        exceptions.dedup();
        if !explicit_hidden.is_empty() {
            explicit_hidden.sort_unstable();
            exceptions.retain(|row| explicit_hidden.binary_search(row).is_err());
            check_time()?;
        }
        Ok(Self {
            hidden_by_default,
            exceptions,
        })
    }

    pub(crate) fn has_hidden_rows(&self) -> bool {
        self.hidden_by_default || !self.exceptions.is_empty()
    }

    pub(crate) fn is_hidden(&self, row: u32) -> bool {
        self.hidden_by_default ^ self.exceptions.binary_search(&row).is_ok()
    }

    pub(crate) fn hidden_count(&self, range: CellRange) -> usize {
        let first = self
            .exceptions
            .partition_point(|row| *row < range.start().row());
        let end = self
            .exceptions
            .partition_point(|row| *row <= range.end().row());
        let count = end - first;
        if self.hidden_by_default {
            range.height() as usize - count
        } else {
            count
        }
    }
}
