//! Sparse association of saved what-if data-table results, without evaluation.
//!
//! BIFF8 TABLE and PtgTbl follow MS-XLS 2.4.319 and 2.5.198.92:
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/2e33c7ad-8a8a-4abc-b36f-01c682ad2eb9>
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/5b2a3be1-7d98-4632-ac94-671c44d442c7>
//! Cell8 uses a 26-byte TABLE header with widened coordinates, unlike the
//! BIFF8 layout. Cell8 PtgTbl has a six-byte payload (u32 row, u16 column).
//!
//! Physical table membership requires an exact PtgTbl link. Cell8 coverage is
//! completed by the worksheet after reading repeated and separately stored cells.

use super::{
    Budget,
    group_coverage::{self, Cell8Coverage, GroupType},
    record::{Record, malformed, read_u16, read_u32},
};
use crate::{
    address::{CellAddress, CellRange},
    limits::Limits,
    model::{Cell, Sheet},
    package::PackageError,
};
use std::collections::BTreeMap;

#[derive(Debug)]
pub(super) struct DataTable<'a> {
    pub anchor: CellAddress,
    pub range: CellRange,
    pub flags: u16,
    pub raw_flags: u16,
    primary_deleted: bool,
    secondary_deleted: bool,
    /// None for the unused input of a one-variable table, or a deleted input.
    /// The original flags and raw metadata retain the distinction.
    pub row_input: Option<CellAddress>,
    pub column_input: Option<CellAddress>,
    pub record_id: u16,
    pub record_offset: usize,
    pub raw_metadata: &'a [u8],
    pub member_count: usize,
}

impl DataTable<'_> {
    pub fn two_variable(&self) -> bool {
        self.flags & 8 != 0
    }

    pub fn always_calc(&self) -> bool {
        self.flags & 1 != 0
    }

    pub fn row_input_deleted(&self) -> bool {
        (self.two_variable() || self.flags & 4 != 0) && self.primary_deleted
    }

    pub fn column_input_deleted(&self) -> bool {
        if self.two_variable() {
            self.secondary_deleted
        } else {
            self.flags & 4 == 0 && self.primary_deleted
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct DataTables<'a> {
    pub tables: Vec<DataTable<'a>>,
    members: BTreeMap<CellAddress, usize>,
    unlinked: BTreeMap<CellAddress, Pointer>,
}

impl<'a> DataTables<'a> {
    /// O(log physical table members), without rectangle searches.
    pub fn binding(&self, address: CellAddress) -> Option<&DataTable<'a>> {
        self.tables.get(*self.members.get(&address)?)
    }

    pub fn unlinked_anchor(&self, address: CellAddress) -> Option<CellAddress> {
        self.unlinked.get(&address).map(|pointer| pointer.anchor)
    }

    pub fn has_unlinked(&self) -> bool {
        !self.unlinked.is_empty()
    }

    pub fn validate_unlinked(
        &self,
        cells: &BTreeMap<CellAddress, Cell>,
        sheet: &mut Sheet,
        budget: &mut Budget<'_>,
    ) -> Result<(), PackageError> {
        for (&address, pointer) in &self.unlinked {
            budget.time()?;
            if !group_coverage::is_earlier_replacement(cells, pointer.anchor, pointer.record_offset)
            {
                return Err(orphan(address, pointer.anchor));
            }
            group_coverage::report(
                sheet,
                budget,
                "legacy_data_table_header_missing",
                format!(
                    "Formula {address} points to separately stored {} with no saved data-table header",
                    pointer.anchor
                ),
            )?;
        }
        Ok(())
    }

    pub fn has_incomplete_tables(&self) -> bool {
        self.tables
            .iter()
            .any(|table| table.member_count as u64 != table.range.cell_count())
    }

    fn validate_physical_tables(&self, budget: &Budget<'_>) -> Result<(), PackageError> {
        for table in &self.tables {
            budget.time()?;
            let members = table.member_count as u64;
            if members != table.range.cell_count() {
                return Err(GroupType::DataTable.incomplete(table.range, members));
            }
        }
        Ok(())
    }

    pub fn validate_cell8_coverage(
        &self,
        coverage: &mut Cell8Coverage<'_>,
        repeated: &BTreeMap<CellAddress, u64>,
        sheet: &mut Sheet,
        budget: &mut Budget<'_>,
    ) -> Result<(), PackageError> {
        for table in &self.tables {
            let members =
                table.member_count as u64 + repeated.get(&table.anchor).copied().unwrap_or(0);
            coverage.check(GroupType::DataTable, table.range, members, sheet, budget)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
struct Pointer {
    anchor: CellAddress,
    record_offset: usize,
}

fn orphan(address: CellAddress, anchor: CellAddress) -> PackageError {
    malformed(format!("orphan PtgTbl at {address}: no TABLE for {anchor}"))
}

pub(super) fn extract<'a>(
    records: &[Record<'a>],
    cell8: bool,
    defer_coverage: bool,
    budget: &mut Budget<'_>,
) -> Result<DataTables<'a>, PackageError> {
    extract_layout(records, cell8, None, defer_coverage, budget)
}

pub(super) fn extract_older<'a>(
    records: &[Record<'a>],
    version: u8,
    budget: &mut Budget<'_>,
) -> Result<DataTables<'a>, PackageError> {
    if !(2..=5).contains(&version) {
        return Err(malformed("invalid older data-table version"));
    }
    extract_layout(records, false, Some(version), false, budget)
}

fn extract_layout<'a>(
    records: &[Record<'a>],
    cell8: bool,
    older: Option<u8>,
    defer_coverage: bool,
    budget: &mut Budget<'_>,
) -> Result<DataTables<'a>, PackageError> {
    let mut result = DataTables::default();
    let mut anchors = BTreeMap::new();
    let mut pointers = BTreeMap::new();
    let mut preceding_formula = None;
    let mut nested_depth = 0usize;
    let mut formula_count = 0u64;
    for record in records {
        budget.time()?;
        if nested_depth > 0 {
            match record.id {
                0x0009 | 0x0209 | 0x0409 | 0x0809 => nested_depth += 1,
                0x000a => nested_depth -= 1,
                _ => {}
            }
            continue;
        }
        if matches!(record.id, 0x0009 | 0x0209 | 0x0409 | 0x0809) {
            nested_depth = 1;
            preceding_formula = None;
            continue;
        }
        match record.id {
            0x0006 | 0x0206 | 0x0406 if record.id == 6 || older.is_some() => {
                formula_count += 1;
                Limits::check(
                    "legacy formula cells",
                    formula_count,
                    budget.limits.max_cells,
                )?;
                let width = if cell8 { 4 } else { 2 };
                let address = dialect_address(
                    read_row(record.data, 0, cell8)?,
                    u32::from(read_u16(record.data, width)?),
                    cell8,
                )?;
                let count_at = if older.is_some_and(|v| v <= 4) {
                    16
                } else {
                    width + 18
                };
                let cce = if older == Some(2) {
                    usize::from(
                        *record
                            .data
                            .get(count_at)
                            .ok_or_else(|| malformed("short BIFF2 FORMULA count"))?,
                    )
                } else {
                    usize::from(read_u16(record.data, count_at)?)
                };
                let fixed = count_at + if older == Some(2) { 1 } else { 2 };
                let tokens = record.data.get(fixed..fixed + cce).ok_or_else(|| {
                    malformed("truncated FORMULA token stream in data-table index")
                })?;
                // The high bit is reserved and ignored in BIFF8 PtgTbl.
                let is_table = tokens
                    .first()
                    .is_some_and(|b| *b == 2 || (!cell8 && older.is_none() && *b == 0x82));
                let pointer = if is_table {
                    if tokens.len() != if older == Some(2) { 4 } else { width + 3 } {
                        return Err(malformed(
                            "PtgTbl must be the complete formula token stream",
                        ));
                    }
                    let pointer = Pointer {
                        anchor: dialect_address(
                            read_row(tokens, 1, cell8)?,
                            if older == Some(2) {
                                u32::from(tokens[3])
                            } else {
                                u32::from(read_u16(tokens, 1 + width)?)
                            },
                            cell8,
                        )?,
                        record_offset: record.offset,
                    };
                    if pointers.insert(address, pointer).is_some() {
                        return Err(malformed(format!(
                            "duplicate data-table formula cell {address}"
                        )));
                    }
                    Some(pointer)
                } else {
                    None
                };
                preceding_formula = Some((address, pointer));
            }
            0x0036 | 0x0037 | 0x0236 if record.id == 0x0236 || older == Some(2) => {
                let (address, pointer) = preceding_formula
                    .take()
                    .ok_or_else(|| malformed("TABLE is not immediately preceded by FORMULA"))?;
                let pointer = pointer.ok_or_else(|| malformed("TABLE anchor lacks PtgTbl"))?;
                let table = parse_table_layout(*record, cell8, older)?;
                if address != table.anchor || pointer.anchor != table.anchor {
                    return Err(malformed(
                        "TABLE and preceding FORMULA disagree on the anchor",
                    ));
                }
                Limits::check(
                    "legacy data tables",
                    result.tables.len() as u64 + 1,
                    budget.limits.max_cells,
                )?;
                Limits::check(
                    "legacy data-table cells",
                    table.range.cell_count(),
                    budget.limits.max_cells,
                )?;
                if anchors.insert(table.anchor, result.tables.len()).is_some() {
                    return Err(malformed("ambiguous data tables share an anchor"));
                }
                result.tables.push(table);
            }
            _ => preceding_formula = None,
        }
    }
    for (address, pointer) in pointers {
        budget.time()?;
        let Some(&index) = anchors.get(&pointer.anchor) else {
            if cell8
                && defer_coverage
                && group_coverage::could_be_replaced_anchor(pointer.anchor, address)
            {
                budget.metadata_item()?;
                result.unlinked.insert(address, pointer);
                continue;
            }
            return Err(orphan(address, pointer.anchor));
        };
        let table = &mut result.tables[index];
        if !table.range.contains(address) {
            return Err(malformed(format!(
                "data-table member {address} lies outside {}",
                table.range
            )));
        }
        if address != table.anchor && pointer.record_offset < table.record_offset {
            return Err(malformed("data-table follower precedes its anchor"));
        }
        if address == table.anchor && pointer.record_offset > table.record_offset {
            return Err(malformed("data-table anchor follows its metadata"));
        }
        table.member_count += 1;
        result.members.insert(address, index);
    }
    if !defer_coverage {
        result.validate_physical_tables(budget)?;
    }
    Ok(result)
}

fn read_row(bytes: &[u8], at: usize, cell8: bool) -> Result<u32, PackageError> {
    if cell8 {
        read_u32(bytes, at)
    } else {
        Ok(u32::from(read_u16(bytes, at)?))
    }
}

fn dialect_address(row: u32, col: u32, cell8: bool) -> Result<CellAddress, PackageError> {
    let (rows, cols) = if cell8 {
        (1_048_576, 16_384)
    } else {
        (65_536, 256)
    };
    if row >= rows || col >= cols {
        return Err(malformed(
            "data-table coordinate is outside the dialect grid",
        ));
    }
    CellAddress::from_zero_based(row, col)
        .map_err(|_| malformed("data-table coordinate is outside supported bounds"))
}

#[cfg(test)]
fn parse_table<'a>(record: Record<'a>, cell8: bool) -> Result<DataTable<'a>, PackageError> {
    parse_table_layout(record, cell8, None)
}

fn parse_table_layout<'a>(
    record: Record<'a>,
    cell8: bool,
    older: Option<u8>,
) -> Result<DataTable<'a>, PackageError> {
    let b = record.data;
    let width = if cell8 { 4 } else { 2 };
    let first_row = read_row(b, 0, cell8)?;
    let last_row = read_row(b, width, cell8)?;
    let (first_col, last_col, h) = if cell8 {
        (u32::from(read_u16(b, 8)?), u32::from(read_u16(b, 10)?), 12)
    } else {
        let cols = b
            .get(4..6)
            .ok_or_else(|| malformed("truncated TABLE range"))?;
        (u32::from(cols[0]), u32::from(cols[1]), 6)
    };
    if first_row == 0 || first_col == 0 {
        return Err(malformed(
            "TABLE range lacks its preceding input row or column",
        ));
    }
    let range = CellRange::new(
        dialect_address(first_row, first_col, cell8)?,
        dialect_address(last_row, last_col, cell8)?,
    )
    .map_err(|_| malformed("reversed TABLE range"))?;
    let raw_flags = read_u16(b, h)?;
    let flags = if older == Some(2) {
        u16::from(b[h] != 0)
            | if record.id == 0x37 {
                8
            } else {
                u16::from(b[h + 1] != 0) * 4
            }
    } else if older.is_some() {
        raw_flags & 0xf
    } else {
        raw_flags
    };
    let primary_row = read_row(b, h + 2, cell8)?;
    let primary_col = u32::from(read_u16(b, h + 2 + width)?);
    let secondary_row = if older == Some(2) && flags & 8 == 0 {
        0
    } else {
        read_row(b, h + 4 + width, cell8)?
    };
    let secondary_col = if older == Some(2) && flags & 8 == 0 {
        0
    } else {
        u32::from(read_u16(b, h + 4 + 2 * width)?)
    };
    // Deleted references use dialect-specific sentinel coordinates; retain the
    // bytes and flags without constructing an address from an ignored field.
    // Apache OpenOffice's original BIFF4W formula_import_biff4.xlw
    // explicitly labels these cases REFERENCE CELL DELETED. Both input
    // coordinates are FFFF; old flags have no BIFF8 deletion bits.
    let primary_deleted =
        flags & 0x10 != 0 || (older.is_some() && primary_row == 0xffff && primary_col == 0xffff);
    let secondary_deleted = flags & 0x20 != 0
        || (older.is_some() && secondary_row == 0xffff && secondary_col == 0xffff);
    let input_address = |row, column| {
        if older.is_some() && row >= 16_384 {
            return Err(malformed(
                "data-table input row is outside the older dialect grid",
            ));
        }
        dialect_address(row, column, cell8)
    };
    let primary = if primary_deleted {
        None
    } else {
        Some(input_address(primary_row, primary_col)?)
    };
    let two_variable = flags & 8 != 0;
    let (row_input, column_input) = if two_variable {
        let secondary = if secondary_deleted {
            None
        } else {
            Some(input_address(secondary_row, secondary_col)?)
        };
        (primary, secondary)
    } else if flags & 4 != 0 {
        (primary, None)
    } else {
        (None, primary)
    };
    Ok(DataTable {
        anchor: range.start(),
        range,
        flags,
        raw_flags,
        primary_deleted,
        secondary_deleted,
        row_input,
        column_input,
        record_id: record.id,
        record_offset: record.offset,
        raw_metadata: record.data,
        member_count: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn addr(row: u32, col: u32) -> CellAddress {
        CellAddress::from_zero_based(row, col).unwrap()
    }
    fn push_row(b: &mut Vec<u8>, row: u32, cell8: bool) {
        if cell8 {
            b.extend(row.to_le_bytes());
        } else {
            b.extend((row as u16).to_le_bytes());
        }
    }
    fn formula(cell8: bool, address: CellAddress, anchor: CellAddress) -> Vec<u8> {
        let (row, col) = address.zero_based();
        let mut b = Vec::new();
        push_row(&mut b, row, cell8);
        b.extend((col as u16).to_le_bytes());
        b.extend(0u16.to_le_bytes());
        b.extend(123.75f64.to_le_bytes());
        b.extend(0u16.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        b.extend(if cell8 { 7u16 } else { 5u16 }.to_le_bytes());
        b.push(2);
        let (row, col) = anchor.zero_based();
        push_row(&mut b, row, cell8);
        b.extend((col as u16).to_le_bytes());
        b
    }
    fn header(cell8: bool, range: CellRange, flags: u16, p: (u32, u16), s: (u32, u16)) -> Vec<u8> {
        let (rf, cf) = range.start().zero_based();
        let (rl, cl) = range.end().zero_based();
        let mut b = Vec::new();
        push_row(&mut b, rf, cell8);
        push_row(&mut b, rl, cell8);
        if cell8 {
            b.extend((cf as u16).to_le_bytes());
            b.extend((cl as u16).to_le_bytes());
        } else {
            b.extend([cf as u8, cl as u8]);
        }
        b.extend(flags.to_le_bytes());
        push_row(&mut b, p.0, cell8);
        b.extend(p.1.to_le_bytes());
        push_row(&mut b, s.0, cell8);
        b.extend(s.1.to_le_bytes());
        b
    }
    fn record(id: u16, offset: usize, data: &[u8]) -> Record<'_> {
        Record {
            id,
            offset,
            header_size: 4,
            data,
        }
    }
    fn collect<'a>(records: &[Record<'a>], cell8: bool) -> Result<DataTables<'a>, PackageError> {
        let limits = Limits::default();
        let mut budget = Budget {
            limits: &limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        extract(records, cell8, false, &mut budget)
    }

    #[test]
    fn original_biff8_tables_preserve_inputs_reserved_bits_and_trailing_bytes() {
        // Original Apache POI 44958_1.xls SHA256
        // 13cc628b6ecb3b3de0f9668932b345f8e23fd29f164606b195be72cffe72cec0,
        // TABLE at Workbook offset2506. Its reserved bit and two trailing bytes
        // are retained; it is a one-variable column-input table at E4.
        let raw = hex::decode("030003000404030004000000010000000000").unwrap();
        let a = addr(3, 4);
        let f = formula(false, a, a);
        let original = f.clone();
        let tables = collect(&[record(6, 2475, &f), record(0x236, 2506, &raw)], false).unwrap();
        let table = tables.binding(a).unwrap();
        assert_eq!(table.range, CellRange::single(a));
        assert_eq!(table.flags, 3);
        assert!(table.always_calc());
        assert!(!table.two_variable());
        assert_eq!(table.row_input, None);
        assert_eq!(table.column_input, Some(addr(4, 0)));
        assert_eq!(table.member_count, 1);
        assert_eq!(table.raw_metadata, raw);
        assert_eq!(f, original);

        // Original testArraysAndTables.xls SHA256
        // aefd045bb43f97e40cf46915c1355dd9746088887016e8e34d8d7bd80a944383,
        // TABLE14477: C27:E28, row input B26. The unused second input contains
        // 0xffff and must not become a reference or a parse error.
        let raw = hex::decode("1a001b000204040019000100ffff0000").unwrap();
        let table = parse_table(record(0x236, 14477, &raw), false).unwrap();
        assert_eq!(table.range.to_string(), "C27:E28");
        assert_eq!(table.row_input, Some(addr(25, 1)));
        assert_eq!(table.column_input, None);
        let raw = hex::decode("28002d0002050c002500010026000100").unwrap();
        let table = parse_table(record(0x236, 15860, &raw), false).unwrap();
        assert!(table.two_variable()); // fRw is ignored in two-variable mode
        assert_eq!(table.row_input, Some(addr(37, 1)));
        assert_eq!(table.column_input, Some(addr(38, 1)));
    }

    #[test]
    fn sparse_physical_links_require_their_exact_anchor_and_saved_members() {
        let a = addr(2, 1);
        let z = addr(3, 1);
        let f = formula(false, a, a);
        let follower = formula(false, z, a);
        let raw = header(
            false,
            CellRange::new(a, z).unwrap(),
            0,
            (0, 0),
            (0xffff, 0xffff),
        );
        let records = [
            record(6, 0, &f),
            record(0x236, 40, &raw),
            record(0x201, 80, &[]),
            record(6, 100, &follower),
        ];
        let tables = collect(&records, false).unwrap();
        assert_eq!(tables.binding(z).unwrap().anchor, a);
        assert_eq!(tables.binding(z).unwrap().member_count, 2);
        assert!(tables.binding(addr(4, 1)).is_none());
        assert!(
            collect(&records[..2], false)
                .unwrap_err()
                .to_string()
                .contains("saved member")
        );
        let wrong = formula(false, z, z);
        assert!(
            collect(
                &[
                    record(6, 0, &f),
                    record(0x236, 40, &raw),
                    record(6, 100, &wrong)
                ],
                false
            )
            .unwrap_err()
            .to_string()
            .contains("orphan PtgTbl")
        );
    }

    #[test]
    fn cell8_widened_table_and_pointer_layouts_follow_record_layout() {
        // Authored from the Cell8 TABLE and PtgTbl layouts. No genuine
        // Cell8 TABLE witness is claimed by this test.
        let a = addr(70_000, 300);
        let z = addr(70_001, 300);
        let f = formula(true, a, a);
        let follower = formula(true, z, a);
        let raw = header(
            true,
            CellRange::new(a, z).unwrap(),
            8,
            (80_000, 400),
            (90_000, 500),
        );
        assert_eq!(raw.len(), 26);
        let tables = collect(
            &[
                record(6, 0, &f),
                record(0x236, 40, &raw),
                record(6, 100, &follower),
            ],
            true,
        )
        .unwrap();
        let table = tables.binding(z).unwrap();
        assert_eq!(table.row_input, Some(addr(80_000, 400)));
        assert_eq!(table.column_input, Some(addr(90_000, 500)));
        assert_eq!(table.anchor, a);
        assert_eq!(&f[8..16], &123.75f64.to_le_bytes());
        assert!(collect(&[record(6, 0, &f), record(0x236, 40, &raw)], false).is_err());
    }

    #[test]
    fn deleted_and_unused_input_slots_never_invent_addresses() {
        for cell8 in [false, true] {
            let a = addr(1, 1);
            for flags in [0x10, 0x14, 0x38, 0x3c] {
                let raw = header(
                    cell8,
                    CellRange::single(a),
                    flags,
                    (u32::MAX, u16::MAX),
                    (u32::MAX, u16::MAX),
                );
                let table = parse_table(record(0x236, 40, &raw), cell8).unwrap();
                assert_eq!(table.row_input, None);
                assert_eq!(table.column_input, None);
                assert_eq!(table.row_input_deleted(), flags & 0xc != 0);
                assert_eq!(
                    table.column_input_deleted(),
                    flags & 8 != 0 || flags & 4 == 0
                );
            }
        }
    }

    #[test]
    fn older_deleted_input_sentinels_preserve_flags_and_reject_partial_sentinels() {
        for version in 2..=5 {
            for flags in [0, 4, 8, 12] {
                let mut raw = header(
                    false,
                    CellRange::single(addr(1, 1)),
                    flags,
                    (0xffff, 0xffff),
                    (0xffff, 0xffff),
                );
                let id = if version == 2 && flags & 8 != 0 {
                    0x37
                } else {
                    0x236
                };
                if version == 2 {
                    raw[6] = 0;
                    raw[7] = u8::from(flags & 4 != 0);
                }
                let table = parse_table_layout(record(id, 0, &raw), false, Some(version)).unwrap();
                assert_eq!(table.raw_flags, u16::from_le_bytes([raw[6], raw[7]]));
                assert!(table.row_input.is_none() && table.column_input.is_none());
                assert_eq!(table.row_input_deleted(), flags & 12 != 0);
                assert_eq!(
                    table.column_input_deleted(),
                    flags & 8 != 0 || flags & 4 == 0
                );
                raw[8..10].copy_from_slice(&5u16.to_le_bytes());
                assert!(parse_table_layout(record(id, 0, &raw), false, Some(version)).is_err());
                raw[8..10].copy_from_slice(&0xffffu16.to_le_bytes());
                raw[10..12].copy_from_slice(&5u16.to_le_bytes());
                assert!(parse_table_layout(record(id, 0, &raw), false, Some(version)).is_err());
                raw[8..10].copy_from_slice(&16_384u16.to_le_bytes());
                assert!(parse_table_layout(record(id, 0, &raw), false, Some(version)).is_err());
                raw[8..10].copy_from_slice(&16_383u16.to_le_bytes());
                assert!(parse_table_layout(record(id, 0, &raw), false, Some(version)).is_ok());
            }
        }
    }

    #[test]
    fn malformed_links_truncations_and_nested_substreams_are_isolated() {
        for cell8 in [false, true] {
            let a = addr(1, 1);
            let f = formula(cell8, a, a);
            let raw = header(cell8, CellRange::single(a), 0, (0, 0), (0, 0));
            assert!(collect(&[record(6, 0, &f)], cell8).is_err());
            assert!(collect(&[record(0x236, 40, &raw)], cell8).is_err());
            assert!(
                collect(
                    &[
                        record(6, 0, &f),
                        record(0x201, 35, &[]),
                        record(0x236, 40, &raw)
                    ],
                    cell8
                )
                .is_err()
            );
            for n in 0..raw.len() {
                assert!(collect(&[record(6, 0, &f), record(0x236, 40, &raw[..n])], cell8).is_err());
            }
            let nested = [
                record(0x809, 0, &[]),
                record(6, 4, &f),
                record(0x236, 40, &raw),
                record(0xa, 80, &[]),
            ];
            assert!(collect(&nested, cell8).unwrap().tables.is_empty());
            let mut tokens = f.clone();
            let fixed = if cell8 { 24 } else { 22 };
            tokens[fixed - 2] += 1;
            tokens.push(0x15);
            assert!(collect(&[record(6, 0, &tokens), record(0x236, 40, &raw)], cell8).is_err());
        }
    }

    #[test]
    fn huge_declared_tables_are_bounded_without_dense_iteration() {
        let a = addr(1, 1);
        let f = formula(true, a, a);
        let raw = header(
            true,
            CellRange::new(a, addr(1_048_575, 16_383)).unwrap(),
            0,
            (0, 0),
            (0, 0),
        );
        assert!(
            collect(&[record(6, 0, &f), record(0x236, 40, &raw)], true)
                .unwrap_err()
                .to_string()
                .contains("legacy data-table cells")
        );
    }

    #[test]
    fn biff8_ptgtbl_reserved_high_bit_is_ignored() {
        let a = addr(1, 1);
        let mut f = formula(false, a, a);
        f[22] = 0x82;
        let raw = header(false, CellRange::single(a), 0, (0, 0), (0, 0));
        assert!(
            collect(&[record(6, 0, &f), record(0x236, 40, &raw)], false)
                .unwrap()
                .binding(a)
                .is_some()
        );
    }
}
