//! Coordinate fields and reference spelling for legacy formula dialects.
//!
//! The caller supplies the formula mode and a verified origin. These helpers
//! do not select origins or infer membership for native repeated formulas.

use super::{Node, Reader, typed_atom};
use crate::address::{CellAddress, CellRange};

fn reference_grid(cell8: bool) -> (u32, u32) {
    if cell8 {
        (1_048_576, 16_384)
    } else {
        (65_536, 256)
    }
}

pub(in crate::legacy) fn absolute_area3d(tokens: &[u8], cell8: bool) -> Option<(u16, CellRange)> {
    const PTG_AREA3D_REFERENCE: u8 = 0x3b;
    let mut reader = Reader {
        bytes: tokens,
        pos: 0,
    };
    if reader.u8().ok()? != PTG_AREA3D_REFERENCE {
        return None;
    }
    let link_index = reader.u16().ok()?;
    let first_row = reader.row(cell8).ok()?;
    let last_row = reader.row(cell8).ok()?;
    let first_column = u32::from(reader.u16().ok()?);
    let last_column = u32::from(reader.u16().ok()?);
    let (max_row, max_column) = reference_grid(cell8);
    if reader.remaining() != 0
        || first_row.max(last_row) >= max_row
        || first_column.max(last_column) >= max_column
    {
        return None;
    }
    let start = CellAddress::from_zero_based(first_row, first_column).ok()?;
    let end = CellAddress::from_zero_based(last_row, last_column).ok()?;
    Some((link_index, CellRange::new(start, end).ok()?))
}

pub(super) fn reference_older(
    row: u32,
    flags: u16,
    offset: bool,
    origin: CellAddress,
) -> Result<String, String> {
    let (mut row, mut column) = (row, u32::from(flags & 0x3fff));
    if offset {
        let (origin_row, origin_column) = origin.zero_based();
        if origin_row >= 16384 || origin_column >= 256 {
            return Err("older formula origin outside its 16384-by-256 grid".into());
        }
        if flags & 0x8000 != 0 {
            let delta = ((row as i16) << 2) >> 2;
            row = (i64::from(origin_row) + i64::from(delta)).rem_euclid(16384) as u32;
        }
        if flags & 0x4000 != 0 {
            column =
                (i64::from(origin_column) + i64::from(column as u8 as i8)).rem_euclid(256) as u32;
        }
    }
    if row >= 16384 || column >= 256 {
        return Err("older formula reference outside its dialect grid".into());
    }
    reference(row, column as u16 | (flags & 0xc000), false, false, origin)
}

pub(super) fn reference(
    row: u32,
    flags: u16,
    offset: bool,
    cell8: bool,
    origin: CellAddress,
) -> Result<String, String> {
    let column = u32::from(flags & 0x3fff);
    let relative_column = flags & 0x4000 != 0;
    let relative_row = flags & 0x8000 != 0;
    let (max_row, max_column) = reference_grid(cell8);
    let (row, column) = if offset {
        let (origin_row, origin_column) = origin.zero_based();
        if origin_row >= max_row || origin_column >= max_column {
            return Err("formula origin outside the dialect grid".into());
        }
        let row = if relative_row {
            if cell8 {
                // Cell8 shared-formula offsets: add the low20 row bits to
                // the explicit follower origin and wrap on the Cell8 grid.
                (origin_row + (row & 0x000f_ffff)) & 0x000f_ffff
            } else {
                (i64::from(origin_row) + i64::from(row as u16 as i16))
                    .rem_euclid(i64::from(max_row)) as u32
            }
        } else {
            row
        };
        // ColRelNegU encodes a signed 14-bit displacement; wrapping to the
        // BIFF8 grid then gives the physical referenced column.
        let column = if relative_column {
            if cell8 {
                (origin_column + column) & 0x3fff
            } else {
                let displacement = ((column as i16) << 2) >> 2;
                if !(-255..=255).contains(&displacement) {
                    return Err("formula column displacement outside the dialect grid".into());
                }
                (i64::from(origin_column) + i64::from(displacement))
                    .rem_euclid(i64::from(max_column)) as u32
            }
        } else {
            column
        };
        (row, column)
    } else {
        (row, column)
    };
    if row >= max_row || column >= max_column {
        return Err("formula reference outside the dialect grid".into());
    }
    let address = CellAddress::from_zero_based(row, column)
        .map_err(|_| "formula reference outside supported coordinates")?
        .to_string();
    let split = address.find(|ch: char| ch.is_ascii_digit()).unwrap();
    Ok(format!(
        "{}{}{}{}",
        if relative_column { "" } else { "$" },
        &address[..split],
        if relative_row { "" } else { "$" },
        &address[split..]
    ))
}

pub(super) fn area_mode(
    reader: &mut Reader<'_>,
    offset: bool,
    cell8: bool,
    origin: CellAddress,
    absolute_only: bool,
    relative_error: &str,
) -> Result<String, String> {
    area_mode_dialect(
        reader,
        offset,
        cell8,
        origin,
        absolute_only,
        relative_error,
        None,
    )
}

/// BIFF8 PtgElfRadical / RgceElfLoc (MS-XLS 2.5.198.51/.107).
/// Label flags describe spelling/copy behavior; the following PtgArea carries
/// the saved range and its own dollar flags. Native extended tokens differ.
pub(super) fn elf_radical(reader: &mut Reader<'_>, origin: CellAddress) -> Result<Node, String> {
    let subtype = reader.u8()?;
    if subtype != 0x0a {
        return Err(format!(
            "unsupported natural-language formula subtype 0x{subtype:02x}"
        ));
    }
    let label_row = u32::from(reader.u16()?);
    let label_column = u32::from(reader.u16()? & 0x3fff);
    if label_column > 255 {
        return Err("natural-language label is outside the BIFF8 grid".into());
    }
    let token = reader.u8()?;
    match token {
        0x25 | 0x45 | 0x65 => {
            let first_row = u32::from(reader.u16()?);
            let last_row = u32::from(reader.u16()?);
            let first_flags = reader.u16()?;
            let last_flags = reader.u16()?;
            let first_column = u32::from(first_flags & 0x3fff);
            let last_column = u32::from(last_flags & 0x3fff);
            if first_row > last_row || first_column > last_column || last_column > 255 {
                return Err("invalid natural-language formula area".into());
            }
            let horizontal = first_row == last_row
                && label_row == first_row
                && (label_column + 1 == first_column || last_column + 1 == label_column);
            let vertical = first_column == last_column
                && label_column == first_column
                && (label_row + 1 == first_row || last_row + 1 == label_row);
            if horizontal == vertical {
                return Err("natural-language label is not adjacent to its saved area".into());
            }
            Ok(typed_atom(
                format!(
                    "{}:{}",
                    reference(first_row, first_flags, false, false, origin)?,
                    reference(last_row, last_flags, false, false, origin)?
                ),
                token & 0x60 == 0x20,
            ))
        }
        0x2b | 0x4b | 0x6b => {
            reader.take(8)?;
            Ok(typed_atom("#REF!".into(), token & 0x60 == 0x20))
        }
        _ => Err("natural-language operand must be followed immediately by an area".into()),
    }
}

pub(super) fn reference_fields(
    reader: &mut Reader<'_>,
    cell8: bool,
    older: Option<u8>,
) -> Result<(u32, u16), String> {
    let row = reader.row(cell8)?;
    let column = if older.is_some() {
        u16::from(reader.u8()?) | (row as u16 & 0xc000)
    } else {
        reader.u16()?
    };
    Ok((if older.is_some() { row & 0x3fff } else { row }, column))
}

pub(super) fn area_mode_dialect(
    reader: &mut Reader<'_>,
    offset: bool,
    cell8: bool,
    origin: CellAddress,
    absolute_only: bool,
    relative_error: &str,
    older: Option<u8>,
) -> Result<String, String> {
    let first_raw_row = reader.row(cell8)?;
    let last_raw_row = reader.row(cell8)?;
    let (first_row, last_row, first_column, last_column) = if older.is_some() {
        (
            first_raw_row & 0x3fff,
            last_raw_row & 0x3fff,
            u16::from(reader.u8()?) | (first_raw_row as u16 & 0xc000),
            u16::from(reader.u8()?) | (last_raw_row as u16 & 0xc000),
        )
    } else {
        (first_raw_row, last_raw_row, reader.u16()?, reader.u16()?)
    };
    if absolute_only && (first_column | last_column) & 0xc000 != 0 {
        return Err(relative_error.into());
    }
    Ok(format!(
        "{}:{}",
        if older.is_some() {
            reference_older(first_row, first_column, offset, origin)?
        } else {
            reference(first_row, first_column, offset, cell8, origin)?
        },
        if older.is_some() {
            reference_older(last_row, last_column, offset, origin)?
        } else {
            reference(last_row, last_column, offset, cell8, origin)?
        }
    ))
}
