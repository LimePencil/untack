//! Saved BIFF RecalcId and HanCell hclCalcId records, never cache validation.
use super::*;

pub(super) fn decode(
    record: Record<'_>,
    stream: &[u8],
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<BinaryRecalculationId, PackageError> {
    let (kind, identifier) = match record.id {
        0x01c1 => {
            exact(record.data, 8, "RecalcId")?;
            if read_u16(record.data, 0)? != 0x01c1 {
                return Err(malformed("invalid RecalcId embedded record identifier"));
            }
            // The reserved word is ignored semantically, but stays in raw_hex.
            (
                BinaryRecalculationIdKind::BiffRecalcId,
                read_u32(record.data, 4)?,
            )
        }
        0xa101 => {
            exact(record.data, 4, "HanCell calculation identifier")?;
            (
                BinaryRecalculationIdKind::HanCellCalcId,
                read_u32(record.data, 0)?,
            )
        }
        _ => return Err(malformed("unexpected recalculation identifier record")),
    };
    budget.metadata_item()?;
    budget.text(stream_name)?;
    let end = record
        .offset
        .checked_add(record.header_size())
        .and_then(|end| end.checked_add(record.data.len()))
        .ok_or_else(|| malformed("recalculation identifier offset overflow"))?;
    let raw = stream
        .get(record.offset..end)
        .ok_or_else(|| malformed("recalculation identifier outside stream"))?;
    Ok(BinaryRecalculationId {
        source: BinaryRecordEvidence {
            stream: stream_name.into(),
            offset: record.offset as u64,
            record_id: record.id,
            raw_offset: None,
            raw_hex: budget.hex(raw)?,
        },
        kind,
        identifier,
    })
}
