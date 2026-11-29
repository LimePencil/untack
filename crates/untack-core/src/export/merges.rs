//! Sparse ownership of nonoverlapping compact-grid merge rectangles.
use super::{Budget, ExportError};
use std::collections::BTreeMap;

/// Half-open top, bottom, left, right indices in the retained axes.
pub(super) type Region = (usize, usize, usize, usize);

pub(super) struct MergeIndex {
    pub regions: Vec<Region>,
    pub by_top: Vec<usize>,
    by_bottom: Vec<usize>,
}

impl MergeIndex {
    pub fn new(
        regions: Vec<Region>,
        sheet: &str,
        budget: &Budget<'_>,
    ) -> Result<Self, ExportError> {
        budget.time()?;
        let mut by_top = (0..regions.len()).collect::<Vec<_>>();
        by_top.sort_unstable_by_key(|&id| (regions[id].0, regions[id].2));
        let mut by_bottom = (0..regions.len()).collect::<Vec<_>>();
        by_bottom.sort_unstable_by_key(|&id| regions[id].1);
        let index = Self {
            regions,
            by_top,
            by_bottom,
        };
        // Visit every start row, even ones that later point queries skip.
        // Active intervals are disjoint. The last one starting before `right`
        // detects any overlap.
        let mut sweep = index.sweep();
        for &id in &index.by_top {
            budget.time()?;
            let (top, _, left, right) = index.regions[id];
            sweep.expire(top, budget)?;
            let previous = sweep.active.range(..right).next_back();
            if previous.is_some_and(|(_, &id)| index.regions[id].3 > left) {
                return Err(ExportError::OverlappingMerges(sheet.into()));
            }
            sweep.insert(id);
        }
        budget.time()?;
        Ok(index)
    }

    pub fn sweep(&self) -> MergeSweep<'_> {
        MergeSweep {
            index: self,
            active: BTreeMap::new(),
            covered: BTreeMap::new(),
            next_start: 0,
            next_end: 0,
            row: None,
        }
    }
}

pub(super) struct MergeSweep<'a> {
    index: &'a MergeIndex,
    active: BTreeMap<usize, usize>,
    // Union of adjacent active column intervals. A fully covered row can be
    // skipped in one lookup even when thousands of separate merges cover it.
    covered: BTreeMap<usize, usize>,
    next_start: usize,
    next_end: usize,
    row: Option<usize>,
}

impl MergeSweep<'_> {
    pub fn advance_to(&mut self, row: usize, budget: &Budget<'_>) -> Result<(), ExportError> {
        debug_assert!(self.row.is_none_or(|previous| previous <= row));
        self.row = Some(row);
        self.expire(row, budget)?;
        while let Some(&id) = self.index.by_top.get(self.next_start) {
            let (top, bottom, _, _) = self.index.regions[id];
            if top > row {
                break;
            }
            budget.time()?;
            self.next_start += 1;
            if bottom > row {
                self.insert(id);
            }
        }
        Ok(())
    }

    pub fn owner(&self, column: usize) -> Option<usize> {
        let (_, &id) = self.active.range(..=column).next_back()?;
        (column < self.index.regions[id].3).then_some(id)
    }

    pub fn next_uncovered(&self, column: usize) -> usize {
        self.covered
            .range(..=column)
            .next_back()
            .map_or(column, |(_, &end)| column.max(end))
    }

    pub fn starting_at(&self, row: usize) -> &[usize] {
        let end = self.next_start;
        let start = self.index.by_top[..end].partition_point(|&id| self.index.regions[id].0 < row);
        &self.index.by_top[start..end]
    }

    fn insert(&mut self, id: usize) {
        let (_, _, mut left, mut right) = self.index.regions[id];
        self.active.insert(left, id);
        if let Some((&previous, &end)) = self.covered.range(..left).next_back() {
            debug_assert!(end <= left);
            if end == left {
                self.covered.remove(&previous);
                left = previous;
            }
        }
        if let Some(end) = self.covered.remove(&right) {
            right = end;
        }
        self.covered.insert(left, right);
    }

    fn expire(&mut self, row: usize, budget: &Budget<'_>) -> Result<(), ExportError> {
        while let Some(&id) = self.index.by_bottom.get(self.next_end) {
            let (_, bottom, left, right) = self.index.regions[id];
            if bottom > row {
                break;
            }
            budget.time()?;
            self.next_end += 1;
            // A point-query sweep may jump over a whole rectangle.
            if self.active.get(&left) != Some(&id) {
                continue;
            }
            self.active.remove(&left);
            let (&start, &end) = self.covered.range(..=left).next_back().unwrap();
            debug_assert!(start <= left && right <= end);
            self.covered.remove(&start);
            if start < left {
                self.covered.insert(start, left);
            }
            if right < end {
                self.covered.insert(right, end);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::Limits;
    use std::time::Instant;

    #[test]
    fn sparse_sweeps_match_a_dense_oracle_including_skipped_rows_and_column_reuse() {
        let limits = Limits::default();
        let budget = Budget {
            limits: &limits,
            start: Instant::now(),
        };
        let mut state = 7u32;
        let mut random = |bound| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            state as usize % bound
        };
        for _ in 0..100 {
            let mut regions = Vec::new();
            let mut taken = [[false; 13]; 17];
            for _ in 0..80 {
                let top = random(17);
                let bottom = top + 1 + random(17 - top);
                let left = random(13);
                let right = left + 1 + random(13 - left);
                if taken[top..bottom]
                    .iter()
                    .any(|row| row[left..right].iter().any(|&v| v))
                {
                    continue;
                }
                for row in &mut taken[top..bottom] {
                    row[left..right].fill(true);
                }
                regions.push((top, bottom, left, right));
            }
            regions.reverse();
            let index = MergeIndex::new(regions, "Test", &budget).unwrap();
            for selected_rows in [(0..17).collect::<Vec<_>>(), vec![0, 5, 10, 16]] {
                let mut sweep = index.sweep();
                for row in selected_rows {
                    sweep.advance_to(row, &budget).unwrap();
                    // Repeated point queries at the same row must not advance
                    // the start/end cursors or duplicate interval unions.
                    sweep.advance_to(row, &budget).unwrap();
                    for column in 0..=13 {
                        let expected =
                            index
                                .regions
                                .iter()
                                .position(|&(top, bottom, left, right)| {
                                    (top..bottom).contains(&row) && (left..right).contains(&column)
                                });
                        assert_eq!(sweep.owner(column), expected);
                        let mut free = column;
                        while free < 13 && taken[row][free] {
                            free += 1;
                        }
                        assert_eq!(sweep.next_uncovered(column), free);
                    }
                    let starts = sweep.starting_at(row);
                    assert_eq!(
                        starts.len(),
                        index.regions.iter().filter(|r| r.0 == row).count()
                    );
                    assert!(
                        starts
                            .windows(2)
                            .all(|ids| index.regions[ids[0]].2 < index.regions[ids[1]].2)
                    );
                }
            }
        }
    }

    #[test]
    fn overlap_validation_checks_predecessors_successors_and_expired_edges() {
        let limits = Limits::default();
        let budget = Budget {
            limits: &limits,
            start: Instant::now(),
        };
        for regions in [
            vec![(0, 4, 4, 8), (2, 3, 2, 5)],
            vec![(0, 4, 4, 8), (2, 3, 7, 9)],
            vec![(0, 4, 4, 8), (2, 3, 4, 8)],
            vec![(0, 4, 4, 8), (0, 4, 4, 8)],
            vec![(0, 4, 4, 8), (2, 3, 3, 9)],
        ] {
            assert!(matches!(
                MergeIndex::new(regions, "Test", &budget),
                Err(ExportError::OverlappingMerges(_))
            ));
        }
        assert!(
            MergeIndex::new(
                vec![(0, 4, 4, 8), (4, 5, 4, 8), (0, 4, 8, 10)],
                "Test",
                &budget
            )
            .is_ok()
        );
    }
}
