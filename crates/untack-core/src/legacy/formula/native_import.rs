//! Selected Cell8 extended labels after load-time operand conversion.
//!
//! These operands are converted before formatting. The results are
//! import results, not recovered authored syntax. The caller must also prove
//! the complete conversion prefix: auxiliary failures change cached-label
//! consumption. General structured-table and callback labels stay unsupported.

use super::Reader;

/// Subtype 25's saved error bit bypasses table/column lookup and auxiliary
/// reads. Its XTI must still resolve before the label becomes #REF!, so the
/// caller must independently establish a self-workbook target.
pub(super) fn read_structured_error(input: &mut Reader<'_>) -> Result<u16, String> {
    if input.u8()? != 25 {
        return Err("expected a native structured-reference error".into());
    }
    let link = input.u16()?;
    if input.u16()? & 0x1000 == 0 {
        return Err("native structured reference requires the saved error flag".into());
    }
    input.take(8)?; // Opaque table identifier and column endpoints.
    Ok(link)
}

pub(super) enum Operand {
    NameError,
    Area {
        rows: [u32; 2],
        columns: [u16; 2],
        reference: bool,
    },
}

impl Operand {
    pub(super) fn converted_bytes(&self) -> usize {
        match self {
            Self::NameError => 2,
            Self::Area { .. } => 13,
        }
    }
}

/// Read the payload after opcode 0x18. This neither mutates saved bytes nor
/// allocates a cache proportional to an untrusted count.
pub(super) fn read(input: &mut Reader<'_>, auxiliary: &mut Reader<'_>) -> Result<Operand, String> {
    let subtype = input.u8()?;
    if matches!(subtype, 1 | 16) {
        input.take(if subtype == 1 { 4 } else { 13 })?;
        return Ok(Operand::NameError);
    }
    if !matches!(subtype, 2 | 3 | 6 | 7 | 10..=15) {
        return Err(format!("unsupported native import label subtype {subtype}"));
    }
    let mut row = input.u16()?;
    let mut column = input.u16()?;
    let mut relative = column & 0x8000 != 0;
    if subtype >= 11 {
        let header = auxiliary.u32()?;
        relative = header & 0x8000_0000 != 0;
        // Bit 30 does not affect the converted label.
        let count = usize::try_from(header & 0x3fff_ffff)
            .map_err(|_| "native label cache count exceeds the platform limit")?;
        if count > auxiliary.remaining() / 4 {
            return Err("truncated native label cache".into());
        }
        row = 0;
        column = 0;
        for _ in 0..count {
            row = row.max(auxiliary.u16()?);
            column = column.max(auxiliary.u16()? & 0xff);
        }
    }
    column &= 0xff;
    let (rows, mut columns) = if matches!(subtype, 10 | 11) {
        input.u8()?; // Preserved opaque byte; it does not affect the converted label.
        let rows = [u32::from(input.u16()?), u32::from(input.u16()?)];
        let mut columns = [input.u16()? & 0xff, input.u16()? & 0xff];
        let flags = if !relative {
            0
        } else if columns[0] > column {
            0x8000
        } else if rows[0] > u32::from(row) {
            0x4000
        } else {
            0
        };
        columns.iter_mut().for_each(|column| *column |= flags);
        (rows, columns)
    } else if matches!(subtype, 2 | 6 | 12 | 14) {
        ([u32::from(row); 2], [(column + 1).min(255), 255])
    } else {
        ([u32::from(row.saturating_add(1)), 65_535], [column; 2])
    };
    if relative && !matches!(subtype, 10 | 11) {
        let flags = if matches!(subtype, 2 | 6 | 12 | 14) {
            0x8000
        } else {
            0x4000
        };
        columns.iter_mut().for_each(|column| *column |= flags);
    }
    Ok(Operand::Area {
        rows,
        columns,
        reference: !matches!(subtype, 6 | 7 | 14 | 15),
    })
}
