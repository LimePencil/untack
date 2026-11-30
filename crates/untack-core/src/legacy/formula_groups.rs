//! Sparse association of saved shared/array formulas, without evaluation.
//!
//! BIFF8 layouts and membership rules follow MS-XLS 2.4.4 (Array),
//! 2.4.260 (ShrFmla), and 2.5.198.58 (PtgExp):
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/c6ee7512-d6ec-4d81-8dfb-a01a744a1f39>
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/984826cc-8bb7-412b-9907-7bbb9b08b4ad>
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xls/f9aa266f-f1e9-4341-a232-e9f7ec94b8f1>
//!
//! Cell8 uses wider rows, ranges and token payloads than BIFF8.
//! Formula cache bytes are never inspected or changed by this module. Bounding
//! rectangles do not imply a physical formula link. The Cell8 worksheet
//! checks array coverage separately after decoding stored and repeated cells.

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GroupKind {
    Shared,
    Array,
}

#[derive(Debug)]
pub(super) struct Group<'a> {
    pub kind: GroupKind,
    pub range: CellRange,
    pub anchor: CellAddress,
    pub record_id: u16,
    pub record_offset: usize,
    pub raw_metadata: &'a [u8],
    pub tokens: &'a [u8],
    pub extra: &'a [u8],
    /// ARRAY flags, or the packed reserved/cUse bytes of SHRFMLA.
    pub flags: u16,
    /// Preserved as evidence; some genuine writers leave a stale cUse value.
    pub declared_uses: Option<u8>,
    pub member_count: usize,
}

impl Group<'_> {
    fn saved_members(&self, repeated: &BTreeMap<CellAddress, u64>) -> u64 {
        self.member_count as u64 + repeated.get(&self.anchor).copied().unwrap_or(0)
    }
}

pub(super) struct Binding<'g, 'a> {
    pub group: &'g Group<'a>,
    /// Shared displacements use the referencing cell; an array expression is
    /// written once and keeps its top-left origin for all saved results.
    pub expression_origin: CellAddress,
}

#[derive(Debug, Default)]
pub(super) struct FormulaGroups<'a> {
    pub groups: Vec<Group<'a>>,
    members: BTreeMap<CellAddress, usize>,
    unlinked: BTreeMap<CellAddress, Member>,
}

impl<'a> FormulaGroups<'a> {
    /// O(log physical formulas), with no range search or dense iteration.
    pub fn binding(&self, address: CellAddress) -> Option<Binding<'_, 'a>> {
        let group = &self.groups[*self.members.get(&address)?];
        Some(Binding {
            group,
            expression_origin: match group.kind {
                GroupKind::Shared => address,
                GroupKind::Array => group.anchor,
            },
        })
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
            let message = format!(
                "Formula {address} points to separately stored {} with no saved array header",
                pointer.anchor
            );
            group_coverage::report(sheet, budget, "legacy_array_header_missing", message)?;
        }
        Ok(())
    }

    pub fn has_incomplete_arrays(&self) -> bool {
        self.groups.iter().any(|group| {
            group.kind == GroupKind::Array && group.member_count as u64 != group.range.cell_count()
        })
    }

    fn validate_physical_arrays(&self, budget: &Budget<'_>) -> Result<(), PackageError> {
        for group in &self.groups {
            budget.time()?;
            if group.kind != GroupKind::Array {
                continue;
            }
            let members = group.member_count as u64;
            if members != group.range.cell_count() {
                return Err(GroupType::Array.incomplete(group.range, members));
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
        for group in &self.groups {
            budget.time()?;
            if group.kind == GroupKind::Array {
                coverage.check(
                    GroupType::Array,
                    group.range,
                    group.saved_members(repeated),
                    sheet,
                    budget,
                )?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
struct Member {
    anchor: CellAddress,
    flags: u16,
    record_offset: usize,
}

fn orphan(address: CellAddress, anchor: CellAddress) -> PackageError {
    malformed(format!("orphan PtgExp at {address}: no group for {anchor}"))
}

/// Parse group headers and exact PtgExp links before the ordinary cell pass.
/// Work and retained indexes are bounded by physical records/formulas. Older
/// arrays are checked by counting unique linked members.
pub(super) fn extract<'a>(
    records: &[Record<'a>],
    cell8: bool,
    defer_coverage: bool,
    budget: &mut Budget<'_>,
) -> Result<FormulaGroups<'a>, PackageError> {
    extract_layout(records, cell8, None, defer_coverage, budget)
}

pub(super) fn extract_older<'a>(
    records: &[Record<'a>],
    version: u8,
    budget: &mut Budget<'_>,
) -> Result<FormulaGroups<'a>, PackageError> {
    if !(2..=5).contains(&version) {
        return Err(malformed("invalid older formula-group version"));
    }
    extract_layout(records, false, Some(version), false, budget)
}

fn extract_layout<'a>(
    records: &[Record<'a>],
    cell8: bool,
    older: Option<u8>,
    defer_coverage: bool,
    budget: &mut Budget<'_>,
) -> Result<FormulaGroups<'a>, PackageError> {
    let mut result = FormulaGroups::default();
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
                let row = if cell8 {
                    read_u32(record.data, 0)?
                } else {
                    u32::from(read_u16(record.data, 0)?)
                };
                let address =
                    dialect_address(row, u32::from(read_u16(record.data, width)?), cell8)?;
                let h = width + 4;
                let flags = if older == Some(2) {
                    u16::from(
                        *record
                            .data
                            .get(15)
                            .ok_or_else(|| malformed("short BIFF2 FORMULA flags"))?,
                    )
                } else {
                    read_u16(record.data, h + 8)?
                };
                let count_at = if older.is_some_and(|v| v <= 4) {
                    16
                } else {
                    h + 14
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
                let token_at = count_at + if older == Some(2) { 1 } else { 2 };
                let tokens = record
                    .data
                    .get(token_at..token_at + cce)
                    .ok_or_else(|| malformed("truncated FORMULA token stream in group index"))?;
                let pointer = if tokens.first() == Some(&1) {
                    if tokens.len()
                        != if cell8 {
                            7
                        } else if older == Some(2) {
                            4
                        } else {
                            5
                        }
                    {
                        return Err(malformed(
                            "PtgExp must be the complete formula token stream",
                        ));
                    }
                    let row = if cell8 {
                        read_u32(tokens, 1)?
                    } else {
                        u32::from(read_u16(tokens, 1)?)
                    };
                    let col = if older == Some(2) {
                        u32::from(tokens[3])
                    } else {
                        u32::from(read_u16(tokens, 1 + width)?)
                    };
                    let anchor = dialect_address(row, col, cell8)?;
                    let member = Member {
                        anchor,
                        flags,
                        record_offset: record.offset,
                    };
                    if pointers.insert(address, member).is_some() {
                        return Err(malformed(format!("duplicate formula-group cell {address}")));
                    }
                    Some(member)
                } else {
                    None
                };
                preceding_formula = Some((address, pointer));
            }
            0x0021 | 0x0221 | 0x04bc if record.id != 0x0021 || older == Some(2) => {
                if record.id == 0x04bc && older.is_some_and(|v| v < 5) {
                    return Err(malformed("shared formula record requires BIFF5 or later"));
                }
                let (anchor, pointer) = preceding_formula.take().ok_or_else(|| {
                    malformed("formula group is not immediately preceded by FORMULA")
                })?;
                let pointer = pointer
                    .ok_or_else(|| malformed("formula group anchor does not contain PtgExp"))?;
                if pointer.anchor != anchor {
                    return Err(malformed(
                        "formula group anchor PtgExp points to another cell",
                    ));
                }
                Limits::check(
                    "legacy formula groups",
                    result.groups.len() as u64 + 1,
                    budget.limits.max_cells,
                )?;
                let group = parse_group_layout(*record, cell8, older, anchor)?;
                if !group.range.contains(anchor) {
                    return Err(malformed("formula group anchor lies outside its range"));
                }
                if group.kind == GroupKind::Array {
                    if anchor != group.range.start() {
                        return Err(malformed("array formula anchor is not its top-left cell"));
                    }
                    Limits::check(
                        "legacy array formula cells",
                        group.range.cell_count(),
                        budget.limits.max_cells,
                    )?;
                }
                if anchors.insert(anchor, result.groups.len()).is_some() {
                    return Err(malformed("ambiguous formula groups share an anchor"));
                }
                result.groups.push(group);
            }
            _ => preceding_formula = None,
        }
    }
    for (address, pointer) in pointers {
        budget.time()?;
        let Some(&index) = anchors.get(&pointer.anchor) else {
            // An anchor replaced in HanCell can leave unshared followers
            // without a header. The cell pass verifies the actual replacement.
            if cell8
                && defer_coverage
                && pointer.flags & 8 == 0
                && group_coverage::could_be_replaced_anchor(pointer.anchor, address)
            {
                budget.metadata_item()?;
                result.unlinked.insert(address, pointer);
                continue;
            }
            return Err(orphan(address, pointer.anchor));
        };
        let group = &mut result.groups[index];
        if pointer.record_offset > group.record_offset && address == group.anchor {
            return Err(malformed("formula group anchor follows its metadata"));
        }
        if pointer.record_offset < group.record_offset && address != group.anchor {
            return Err(malformed("formula group follower precedes its anchor"));
        }
        if !group.range.contains(address) {
            return Err(malformed(format!(
                "formula-group member {address} lies outside {}",
                group.range
            )));
        }
        if group.kind == GroupKind::Shared && pointer.flags & 8 == 0 {
            return Err(malformed(format!(
                "shared formula member {address} lacks fShrFmla"
            )));
        }
        if group.kind == GroupKind::Array && pointer.flags & 8 != 0 {
            return Err(malformed(format!(
                "array formula member {address} also claims shared formula membership"
            )));
        }
        group.member_count += 1;
        result.members.insert(address, index);
    }
    if !defer_coverage {
        result.validate_physical_arrays(budget)?;
    }
    Ok(result)
}

fn dialect_address(row: u32, col: u32, cell8: bool) -> Result<CellAddress, PackageError> {
    let (max_rows, max_cols) = if cell8 {
        (1_048_576, 16_384)
    } else {
        (65_536, 256)
    };
    if row >= max_rows || col >= max_cols {
        return Err(malformed(
            "formula-group coordinate is outside the dialect grid",
        ));
    }
    CellAddress::from_zero_based(row, col)
        .map_err(|_| malformed("formula-group coordinate is outside supported bounds"))
}

fn parse_group_layout<'a>(
    record: Record<'a>,
    cell8: bool,
    older: Option<u8>,
    anchor: CellAddress,
) -> Result<Group<'a>, PackageError> {
    let b = record.data;
    let (first_row, last_row, first_col, last_col, h) = if cell8 {
        (
            read_u32(b, 0)?,
            read_u32(b, 4)?,
            u32::from(read_u16(b, 8)?),
            u32::from(read_u16(b, 10)?),
            12,
        )
    } else {
        let cols = b
            .get(4..6)
            .ok_or_else(|| malformed("truncated formula-group range"))?;
        (
            u32::from(read_u16(b, 0)?),
            u32::from(read_u16(b, 2)?),
            u32::from(cols[0]),
            u32::from(cols[1]),
            6,
        )
    };
    let range = CellRange::new(
        dialect_address(first_row, first_col, cell8)?,
        dialect_address(last_row, last_col, cell8)?,
    )
    .map_err(|_| malformed("reversed formula-group range"))?;
    let kind = if record.id == 0x04bc {
        GroupKind::Shared
    } else {
        GroupKind::Array
    };
    let flags = if older == Some(2) {
        u16::from(
            *b.get(h)
                .ok_or_else(|| malformed("short BIFF2 ARRAY flags"))?,
        )
    } else {
        read_u16(b, h)?
    };
    let count_at = h + if older == Some(2) {
        1
    } else if kind == GroupKind::Shared || older.is_some_and(|v| v <= 4) {
        2
    } else {
        6
    };
    let count = if older == Some(2) {
        usize::from(
            *b.get(count_at)
                .ok_or_else(|| malformed("short BIFF2 ARRAY count"))?,
        )
    } else {
        usize::from(read_u16(b, count_at)?)
    };
    if count == 0 {
        return Err(malformed("empty formula-group expression"));
    }
    let token_at = count_at + if older == Some(2) { 1 } else { 2 };
    let tokens = b
        .get(token_at..token_at + count)
        .ok_or_else(|| malformed("truncated formula-group expression"))?;
    Ok(Group {
        kind,
        range,
        anchor,
        record_id: record.id,
        record_offset: record.offset,
        raw_metadata: record.data,
        tokens,
        extra: &b[token_at + count..],
        flags,
        declared_uses: if kind == GroupKind::Shared {
            Some((flags >> 8) as u8)
        } else {
            None
        },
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
    fn pointer(cell8: bool, anchor: CellAddress) -> Vec<u8> {
        let (row, col) = anchor.zero_based();
        let mut b = vec![1];
        if cell8 {
            b.extend(row.to_le_bytes());
        } else {
            b.extend((row as u16).to_le_bytes());
        }
        b.extend((col as u16).to_le_bytes());
        b
    }
    fn formula(cell8: bool, address: CellAddress, anchor: CellAddress, shared: bool) -> Vec<u8> {
        let (row, col) = address.zero_based();
        let mut b = Vec::new();
        if cell8 {
            b.extend(row.to_le_bytes());
        } else {
            b.extend((row as u16).to_le_bytes());
        }
        b.extend((col as u16).to_le_bytes());
        b.extend(0u16.to_le_bytes());
        // An intentionally distinctive saved value. Association never reads it.
        b.extend(123.75f64.to_le_bytes());
        b.extend(if shared { 8u16 } else { 0u16 }.to_le_bytes());
        b.extend(0u32.to_le_bytes());
        let t = pointer(cell8, anchor);
        b.extend((t.len() as u16).to_le_bytes());
        b.extend(t);
        b
    }
    fn header(cell8: bool, range: CellRange, shared: bool, tokens: &[u8]) -> Vec<u8> {
        let (rf, cf) = range.start().zero_based();
        let (rl, cl) = range.end().zero_based();
        let mut b = Vec::new();
        if cell8 {
            b.extend(rf.to_le_bytes());
            b.extend(rl.to_le_bytes());
            b.extend((cf as u16).to_le_bytes());
            b.extend((cl as u16).to_le_bytes());
        } else {
            b.extend((rf as u16).to_le_bytes());
            b.extend((rl as u16).to_le_bytes());
            b.extend([cf as u8, cl as u8]);
        }
        b.extend(if shared { 2u16 << 8 } else { 0u16 }.to_le_bytes());
        if !shared {
            b.extend(0u32.to_le_bytes());
        }
        b.extend((tokens.len() as u16).to_le_bytes());
        b.extend(tokens);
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
    fn collect<'a>(records: &[Record<'a>], cell8: bool) -> Result<FormulaGroups<'a>, PackageError> {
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

    fn shared_expression(binding: Binding<'_, '_>, cell8: bool) -> String {
        let context = super::super::formula::FormulaContext {
            cell8,
            origin: binding.expression_origin,
            sheet_names: &[],
            extern_sheets: &[],
            defined_names: &[],
            repeat_names: None,
            repeat_links: None,
            external_sheet_prefixes: &[],
            deleted_sheets: &[],
            external_names: None,
        };
        super::super::formula::decode_shared_with_context(
            binding.group.tokens,
            binding.group.extra,
            &context,
        )
        .unwrap()
        .expression
    }

    #[test]
    fn original_biff8_shared_expression_uses_each_physical_origin() {
        // Genuine POI SharedFormulaTest.xls, SHA256 a4452bc616c909ddb11626e64d618d70617a0c2f252d40f1f8aedd3092e59cdc,
        // SHRFMLA at Workbook offset 27030. POI independently asserts
        // B32769=B32770*2 and C32769=C32770*2 in TestSharedFormulaRecord.java.
        let raw = hex::decode("008000800107000709004c010000c01e020005").unwrap();
        let anchor = addr(32768, 1);
        let last = addr(32768, 2);
        let f = formula(false, anchor, anchor, true);
        let z = formula(false, last, anchor, true);
        let records = [
            record(6, 26999, &f),
            record(0x4bc, 27030, &raw),
            record(6, 27100, &z),
        ];
        let groups = collect(&records, false).unwrap();
        assert_eq!(groups.groups[0].declared_uses, Some(7));
        assert_eq!(groups.groups[0].member_count, 2); // sparse SHRFMLA ranges are legal
        let g = groups.binding(last).unwrap();
        assert_eq!(g.expression_origin, last);
        assert_eq!(shared_expression(g, false), "C32770*2");
        assert!(groups.binding(addr(32768, 3)).is_none());
        assert_eq!(&f[6..14], &123.75f64.to_le_bytes());
    }

    #[test]
    fn original_biff8_array_keeps_one_origin_and_ancillary_bytes() {
        // Genuine POI TestValueAsArrayFunction.xls, SHA256 a618cadf4e0b1415f50c70ec8fef10ed8aec8c4cf63ae8721a7e0b279da41a4b,
        // ARRAY at Workbook offset 1568: SUM(VALUE(B2:B4)).
        let raw =
            hex::decode("0000000000000200000000001000650100030001c001c061210019100000").unwrap();
        let f = formula(false, addr(0, 0), addr(0, 0), false);
        let records = [record(6, 1537, &f), record(0x221, 1568, &raw)];
        let groups = collect(&records, false).unwrap();
        let binding = groups.binding(addr(0, 0)).unwrap();
        assert_eq!(binding.group.kind, GroupKind::Array);
        assert_eq!(binding.group.flags, 2);
        assert_eq!(binding.group.tokens.len(), 16);
        assert!(binding.group.extra.is_empty());
        assert_eq!(binding.expression_origin, addr(0, 0));

        for cell8 in [false, true] {
            let a = addr(3, 2);
            let z = addr(4, 2);
            let f = formula(cell8, a, a, false);
            let follower = formula(cell8, z, a, false);
            let mut raw = header(cell8, CellRange::new(a, z).unwrap(), false, &[0x1e, 7, 0]);
            raw.extend([0x81, 0x02, 0x03]);
            let records = [
                record(6, 0, &f),
                record(0x221, 40, &raw),
                record(6, 100, &follower),
            ];
            let groups = collect(&records, cell8).unwrap();
            let binding = groups.binding(z).unwrap();
            assert_eq!(binding.expression_origin, a);
            assert_eq!(binding.group.extra, [0x81, 2, 3]);
        }
    }

    #[test]
    fn overlapping_shared_rectangles_resolve_only_exact_explicit_anchors() {
        let a = addr(1, 0);
        let b = addr(3, 0);
        let z = addr(5, 0);
        let fa = formula(false, a, a, true);
        let fb = formula(false, b, b, true);
        let fz = formula(false, z, a, true);
        let ha = header(false, CellRange::new(a, z).unwrap(), true, &[0x1e, 1, 0]);
        let hb = header(
            false,
            CellRange::new(b, addr(3, 7)).unwrap(),
            true,
            &[0x1e, 2, 0],
        );
        let records = [
            record(6, 0, &fa),
            record(0x4bc, 40, &ha),
            record(6, 80, &fb),
            record(0x4bc, 120, &hb),
            record(6, 160, &fz),
        ];
        let groups = collect(&records, false).unwrap();
        assert_eq!(groups.binding(b).unwrap().group.anchor, b);
        assert_eq!(groups.binding(z).unwrap().group.anchor, a);
        assert!(groups.binding(addr(4, 0)).is_none());
    }

    #[test]
    fn cell8_wide_coordinates_and_ptgexp_are_not_biff8_or_xlsb() {
        let a = addr(70_000, 300);
        let z = addr(70_001, 300);
        let f = formula(true, a, a, true);
        let follower = formula(true, z, a, true);
        // Authored from the Cell8 RefN offset arithmetic;
        // this is not represented as a genuine Cell8 shared witness.
        // A -1 row/column displacement resolves from each member's own wide
        // coordinate, including the raw row's upper twelve sign bits.
        let raw = header(
            true,
            CellRange::new(a, z).unwrap(),
            true,
            &[0x4c, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        );
        let records = [
            record(6, 0, &f),
            record(0x4bc, 40, &raw),
            record(6, 100, &follower),
        ];
        let groups = collect(&records, true).unwrap();
        assert_eq!(groups.binding(z).unwrap().group.range.start(), a);
        assert_eq!(groups.binding(z).unwrap().expression_origin, z);
        assert_eq!(
            shared_expression(groups.binding(a).unwrap(), true),
            "KN70000"
        );
        assert_eq!(
            shared_expression(groups.binding(z).unwrap(), true),
            "KN70001"
        );
        assert!(collect(&records, false).is_err());
        assert_eq!(pointer(true, a).len(), 7); // u32 row followed by u16 column
    }

    #[test]
    fn broken_links_boundaries_and_incomplete_arrays_are_rejected() {
        for cell8 in [false, true] {
            let a = addr(0, 0);
            let z = addr(1, 0);
            let f = formula(cell8, a, a, false);
            let follower = formula(cell8, z, a, false);
            let raw = header(cell8, CellRange::new(a, z).unwrap(), false, &[0x1e, 1, 0]);
            assert!(collect(&[record(6, 0, &f)], cell8).is_err()); // orphan PtgExp
            assert!(collect(&[record(6, 0, &f), record(0x221, 40, &raw)], cell8).is_err()); // missing member
            assert!(
                collect(
                    &[
                        record(6, 0, &f),
                        record(0x0201, 35, &[]),
                        record(0x221, 40, &raw)
                    ],
                    cell8
                )
                .is_err()
            );
            assert!(
                collect(
                    &[
                        record(6, 0, &follower),
                        record(0x221, 40, &raw),
                        record(6, 100, &f)
                    ],
                    cell8
                )
                .is_err()
            );
            let wrong = formula(cell8, addr(2, 0), a, false);
            assert!(
                collect(
                    &[
                        record(6, 0, &f),
                        record(0x221, 40, &raw),
                        record(6, 100, &wrong)
                    ],
                    cell8
                )
                .is_err()
            );
            let mut extra_token = f.clone();
            let cce_at = if cell8 { 22 } else { 20 };
            let n = u16::from_le_bytes(extra_token[cce_at..cce_at + 2].try_into().unwrap()) + 1;
            extra_token[cce_at..cce_at + 2].copy_from_slice(&n.to_le_bytes());
            extra_token.push(0x15);
            assert!(
                collect(
                    &[record(6, 0, &extra_token), record(0x221, 40, &raw)],
                    cell8
                )
                .is_err()
            );
            for n in 0..raw.len() {
                assert!(collect(&[record(6, 0, &f), record(0x221, 40, &raw[..n])], cell8).is_err());
            }
        }
    }

    #[test]
    fn nested_substreams_do_not_attach_groups_to_outer_sheet() {
        let f = formula(false, addr(0, 0), addr(0, 0), true);
        let raw = header(false, CellRange::single(addr(0, 0)), true, &[0x1e, 1, 0]);
        let records = [
            record(0x0809, 0, &[]),
            record(6, 4, &f),
            record(0x4bc, 40, &raw),
            record(0xa, 80, &[]),
        ];
        assert!(collect(&records, false).unwrap().groups.is_empty());
    }

    #[test]
    fn limits_bound_actual_indexes_and_declared_arrays_without_dense_work() {
        let a = addr(0, 0);
        let f = formula(true, a, a, false);
        let raw = header(
            true,
            CellRange::new(a, addr(1_048_575, 16_383)).unwrap(),
            false,
            &[0x1e, 1, 0],
        );
        let records = [record(6, 0, &f), record(0x221, 40, &raw)];
        assert!(
            collect(&records, true)
                .unwrap_err()
                .to_string()
                .contains("legacy array formula cells")
        );
        let limits = Limits {
            max_cells: 0,
            ..Limits::default()
        };
        let mut budget = Budget {
            limits: &limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        assert!(
            extract(&records, true, false, &mut budget)
                .unwrap_err()
                .to_string()
                .contains("legacy formula cells")
        );
    }
}
