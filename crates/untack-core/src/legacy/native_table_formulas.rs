//! Cell8 table formula framing. Auxiliary data follows in token order, without
//! a separate length. Framing is independent of the bounded unbound-A1 text projection;
//! neither establishes a worksheet origin or evaluates a formula.

use super::*;

enum FramingError {
    Truncated,
    Unsupported(&'static str),
    Limit(PackageError),
}

struct Bytes<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Bytes<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.at
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], FramingError> {
        let end = self.at.checked_add(count).ok_or(FramingError::Truncated)?;
        let bytes = self
            .bytes
            .get(self.at..end)
            .ok_or(FramingError::Truncated)?;
        self.at = end;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8, FramingError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, FramingError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn u32(&mut self) -> Result<u32, FramingError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn skip_items(&mut self, count: u64, width: u64) -> Result<(), FramingError> {
        let bytes = count
            .checked_mul(width)
            .and_then(|bytes| usize::try_from(bytes).ok())
            .ok_or(FramingError::Truncated)?;
        self.take(bytes)?;
        Ok(())
    }
}

// Native formula strings use the flagged formula layout, not the SST/archive
// string layouts. This only locates bytes; text and flag values stay original.
fn string(reader: &mut Bytes<'_>) -> Result<(), FramingError> {
    let count = u64::from(reader.u16()?);
    let flags = reader.u8()?;
    let runs = if flags & 8 != 0 {
        u64::from(reader.u16()?)
    } else {
        0
    };
    let extension = if flags & 4 != 0 {
        u64::from(reader.u32()?)
    } else {
        0
    };
    reader.skip_items(count, if flags & 1 != 0 { 2 } else { 1 })?;
    reader.skip_items(runs, 4)?;
    reader.skip_items(extension, 1)
}

fn array(reader: &mut Bytes<'_>, budget: &Budget<'_>) -> Result<(), FramingError> {
    let columns = u64::from(reader.u16()?) + 1;
    let rows = u64::from(reader.u32()?) + 1;
    let count = columns * rows; // At most 2^48, with at least one byte per value.
    if count > reader.remaining() as u64 {
        return Err(FramingError::Truncated);
    }
    for _ in 0..count {
        budget.time().map_err(FramingError::Limit)?;
        match reader.u8()? {
            1 | 4 | 16 => {
                reader.take(8)?;
            }
            2 => string(reader)?,
            _ => return Err(FramingError::Unsupported("unknown native array value type")),
        }
    }
    Ok(())
}

fn wide_string(reader: &mut Bytes<'_>) -> Result<(), FramingError> {
    let count = u64::from(reader.u16()?);
    reader.skip_items(count, 2)
}

fn table_reference(reader: &mut Bytes<'_>) -> Result<(), FramingError> {
    let has_columns = reader.u8()?;
    reader.take(2)?;
    wide_string(reader)?;
    if has_columns == 0 {
        return Ok(());
    }
    reader.take(2)?;
    let columns = reader.u8()?;
    if columns != 0 {
        reader.take(3)?;
        wide_string(reader)?;
        if columns != 1 {
            reader.take(3)?;
            wide_string(reader)?;
        }
    }
    Ok(())
}

fn auxiliary_length(
    tokens: &[u8],
    extra: &[u8],
    budget: &Budget<'_>,
) -> Result<usize, FramingError> {
    let mut tokens = Bytes::new(tokens);
    let mut extra = Bytes::new(extra);
    while tokens.remaining() != 0 {
        budget.time().map_err(FramingError::Limit)?;
        let token = tokens.u8()?;
        let kind = match token {
            0x01..=0x1f => token,
            0x20..=0x7f => (token & 0x1f) | 0x20,
            _ => return Err(FramingError::Unsupported("unknown native formula token")),
        };
        let length = match kind {
            // This compact shared-reference spelling is valid only when both
            // the remaining token and ancillary spans are four bytes.
            0x01 if tokens.remaining() == 4 && extra.remaining() == 4 => {
                extra.take(4)?;
                4
            }
            0x01 | 0x02 => 6,
            0x03..=0x16 | 0x30..=0x38 => 0,
            0x17 => {
                string(&mut tokens)?;
                continue;
            }
            0x18 => {
                let subtype = *tokens.bytes.get(tokens.at).ok_or(FramingError::Truncated)?;
                let length = match subtype {
                    // Saved Cell8 operands use these compact sizes, which are
                    // narrower than their expanded in-formula forms.
                    1 | 2 | 3 | 6 | 7 | 12..=15 => 5,
                    10 | 11 | 16 => 14,
                    25 => 13,
                    29 => 5,
                    _ => 7,
                };
                let payload = tokens.take(length)?;
                if subtype == 25 {
                    let flags = u16::from_le_bytes([payload[3], payload[4]]);
                    if flags & 0x1000 == 0 {
                        table_reference(&mut extra)?;
                    }
                } else if (11..=15).contains(&subtype) {
                    let count = u64::from(extra.u32()? & 0x3fff_ffff);
                    extra.skip_items(count, 4)?;
                }
                continue;
            }
            0x19 => {
                let flags = tokens.u8()?;
                let count = tokens.u16()?;
                if flags & 4 != 0 {
                    tokens.skip_items(u64::from(count) + 1, 2)?;
                }
                continue;
            }
            0x1a => 10,
            0x1b => 4,
            0x1c | 0x1d => 1,
            0x1e | 0x21 | 0x29 | 0x2e | 0x2f => 2,
            0x1f | 0x3a | 0x3c => 8,
            0x20 => {
                tokens.take(7)?;
                array(&mut extra, budget)?;
                continue;
            }
            0x22 => 3,
            0x23 => 4,
            0x24 | 0x27 | 0x28 | 0x2a | 0x2c | 0x39 => 6,
            0x25 | 0x2b | 0x2d => 12,
            0x26 => {
                tokens.take(6)?;
                // Cell8 memory caches use u32 counts and four u32 coordinates,
                // unlike BIFF8's u16 count and eight-byte rectangles.
                let count = u64::from(extra.u32()?);
                extra.skip_items(count, 16)?;
                continue;
            }
            0x3b | 0x3d => 14,
            _ => return Err(FramingError::Unsupported("unknown native formula token")),
        };
        tokens.take(length)?;
    }
    Ok(extra.at)
}

pub(super) fn decode(
    tail: &[u8],
    payload_offset: usize,
    flags: u8,
    budget: &mut Budget<'_>,
) -> Result<Option<NativeTableFormulaEvidence>, PackageError> {
    if flags == 0 && tail.is_empty() {
        return Ok(None);
    }
    budget.metadata_item()?;
    let mut result = NativeTableFormulaEvidence {
        status: NativeTableFormulaStatus::Complete,
        sections: Vec::new(),
        unparsed_tail_hex: String::new(),
        detail: None,
    };
    let mut at = 0;
    for flag_bit in 0..2 {
        if flags & (1 << flag_bit) == 0 {
            continue;
        }
        // Commit a boundary only after all auxiliary bytes can be located.
        let mut reader = Bytes::new(&tail[at..]);
        let section = (|| {
            let flags = reader.u8()?;
            let count = usize::from(reader.u16()?);
            let tokens = reader.take(count)?;
            let length = auxiliary_length(tokens, &reader.bytes[reader.at..], budget)?;
            let extra = reader.take(length)?;
            Ok((flags, tokens, extra))
        })();
        match section {
            Ok((flags, tokens, extra)) => {
                budget.metadata_item()?;
                let section = NativeTableFormulaSection {
                    flag_bit,
                    payload_offset: (payload_offset + at) as u64,
                    flags,
                    tokens_hex: budget.hex(tokens)?,
                    extra_hex: budget.hex(extra)?,
                    role: None,
                    token_expression: None,
                    token_expression_issue: None,
                };
                result.sections.push(section);
                at += reader.at;
            }
            Err(FramingError::Limit(error)) => return Err(error),
            Err(error) => {
                let (status, message) = match error {
                    FramingError::Truncated => (
                        NativeTableFormulaStatus::Truncated,
                        "truncated native formula section or auxiliary data",
                    ),
                    FramingError::Unsupported(message) => {
                        (NativeTableFormulaStatus::Unsupported, message)
                    }
                    FramingError::Limit(_) => unreachable!(),
                };
                result.status = status;
                budget.text(message)?;
                result.detail = Some(message.into());
                break;
            }
        }
    }
    if result.detail.is_none() && (flags & !3 != 0 || at != tail.len()) {
        result.status = NativeTableFormulaStatus::Unsupported;
        let message = "unknown native column flag bits or trailing formula bytes";
        budget.text(message)?;
        result.detail = Some(message.into());
    }
    result.unparsed_tail_hex = budget.hex(&tail[at..])?;
    Ok(Some(result))
}

/// Project framed source spans after the initial physical NAME/link catalogs have been
/// assessed. Borrow the original bytes rather than allocating a decoded hex copy.
pub(super) fn annotate(
    evidence: &mut NativeTableFormulaEvidence,
    payload: &[u8],
    context: Option<&formula::FormulaContext<'_>>,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    for section in &mut evidence.sections {
        budget.time()?;
        let start = usize::try_from(section.payload_offset)
            .ok()
            .and_then(|offset| offset.checked_add(3))
            .ok_or_else(|| malformed("native table formula span overflow"))?;
        let token_bytes = section.tokens_hex.len() / 2;
        let end = start
            .checked_add(token_bytes)
            .and_then(|end| end.checked_add(section.extra_hex.len() / 2))
            .ok_or_else(|| malformed("native table formula span overflow"))?;
        let span = payload
            .get(start..end)
            .ok_or_else(|| malformed("native table formula span outside source record"))?;
        let (tokens, extra) = span.split_at(token_bytes);
        let result = formula::decode_native_table_tokens_with_context(
            tokens,
            extra,
            context,
            payload.len() - start - token_bytes,
        );
        match result {
            Ok(decoded) => {
                let method = if decoded.native_import {
                    "cell8_unbound_native_import_v1"
                } else if decoded.native_structured_error {
                    "cell8_unbound_structured_error_v1"
                } else {
                    "cell8_unbound_a1_tokens_v18"
                };
                let value = decoded.expression;
                budget.metadata_item()?;
                budget.text(method)?;
                budget.text(&value)?;
                section.token_expression = Some(NativeTableTokenExpression {
                    method: method.into(),
                    value,
                });
            }
            Err(issue) => {
                budget.text(&issue)?;
                section.token_expression_issue = Some(issue);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(limits: &Limits) -> Budget<'_> {
        Budget {
            limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        }
    }

    fn section(tokens: &[u8], extra: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0xa5];
        bytes.extend((tokens.len() as u16).to_le_bytes());
        bytes.extend(tokens);
        bytes.extend(extra);
        bytes
    }

    fn paired(tokens: &[u8], extra: &[u8]) {
        let first = section(tokens, extra);
        let tail = [first.clone(), section(&[0x1e, 42, 0], &[])].concat();
        let result = decode(&tail, 49, 3, &mut budget(&Limits::default()))
            .unwrap()
            .unwrap();
        assert_eq!(
            result.status,
            NativeTableFormulaStatus::Complete,
            "{tokens:02x?}"
        );
        assert_eq!(result.sections.len(), 2);
        assert_eq!(result.sections[0].tokens_hex, hex::encode(tokens));
        assert_eq!(result.sections[0].extra_hex, hex::encode(extra));
        assert_eq!(result.sections[1].payload_offset, 49 + first.len() as u64);
        assert_eq!(result.sections[1].tokens_hex, "1e2a00");
        assert!(result.unparsed_tail_hex.is_empty());
        for cut in 0..first.len() {
            let partial = decode(&first[..cut], 49, 1, &mut budget(&Limits::default()))
                .unwrap()
                .unwrap();
            assert_eq!(
                partial.status,
                NativeTableFormulaStatus::Truncated,
                "tokens={tokens:02x?}, cut={cut}"
            );
            assert!(partial.sections.is_empty());
            assert_eq!(partial.unparsed_tail_hex, hex::encode(&first[..cut]));
        }
    }

    #[test]
    fn native_fixed_tokens_and_classes_stop_before_the_next_section() {
        for (kind, width) in [
            (1, 6),
            (2, 6),
            (3, 0),
            (0x16, 0),
            (0x1a, 10),
            (0x1b, 4),
            (0x1c, 1),
            (0x1d, 1),
            (0x1e, 2),
            (0x1f, 8),
            (0x21, 2),
            (0x22, 3),
            (0x23, 4),
            (0x24, 6),
            (0x25, 12),
            (0x27, 6),
            (0x28, 6),
            (0x29, 2),
            (0x2a, 6),
            (0x2b, 12),
            (0x2c, 6),
            (0x2d, 12),
            (0x2e, 2),
            (0x2f, 2),
            (0x30, 0),
            (0x38, 0),
            (0x39, 6),
            (0x3a, 8),
            (0x3b, 14),
            (0x3c, 8),
            (0x3d, 14),
        ] {
            for class in if kind >= 0x20 {
                vec![0, 0x20, 0x40]
            } else {
                vec![0]
            } {
                let mut tokens = vec![kind + class];
                tokens.extend(vec![0; width]);
                paired(&tokens, &[]);
            }
        }
        // Formula string contains bytes that would consume auxiliary data as tokens.
        paired(&[0x17, 3, 0, 0, 0x20, 0x26, 0x18], &[]);
        paired(&[0x19, 4, 1, 0, 0, 0, 0, 0], &[]);
        paired(&[], &[]);
    }

    #[test]
    fn arrays_and_memory_caches_use_native_dimensions_and_value_widths() {
        let mut extra = vec![3, 0, 0, 0, 0, 0]; // Four columns, one row.
        for kind in [1, 4, 16] {
            extra.push(kind);
            extra.extend([0; 8]);
        }
        // One UTF16 character, one rich run and two extension bytes.
        extra.extend([
            2, 1, 0, 13, 1, 0, 2, 0, 0, 0, 0x20, 0, 0, 0, 0, 0, 0x26, 0x18,
        ]);
        paired(&[0x20, 0, 0, 0, 0, 0, 0, 0], &extra);
        let mut memory = 1u32.to_le_bytes().to_vec();
        memory.extend(
            [0x12345u32, 0x34567, 0x100, 0x200]
                .into_iter()
                .flat_map(u32::to_le_bytes),
        );
        paired(&[0x26, 0, 0, 0, 0, 0, 0], &memory);
        let mut both = extra;
        both.extend(memory);
        paired(&[0x20, 0, 0, 0, 0, 0, 0, 0, 0x26, 0, 0, 0, 0, 0, 0], &both);
    }

    #[test]
    fn extended_tokens_use_wire_widths_and_preserve_auxiliary_names() {
        for (subtype, width) in [
            (1, 5),
            (2, 5),
            (3, 5),
            (6, 5),
            (7, 5),
            (10, 14),
            (11, 14),
            (12, 5),
            (13, 5),
            (14, 5),
            (15, 5),
            (16, 14),
            (29, 5),
            (0, 7),
        ] {
            let mut tokens = vec![0x18, subtype];
            tokens.extend(vec![0; width - 1]);
            let extra = if (11..=15).contains(&subtype) {
                vec![1, 0, 0, 0xc0, 0x34, 0x12, 0x78, 0x56]
            } else {
                vec![]
            };
            paired(&tokens, &extra);
        }
        let mut token = vec![0x18, 25];
        token.extend([0; 12]);
        for columns in [0, 1, 2] {
            let mut extra = vec![1, 0, 0, 1, 0, b'T', 0, 0, 0, columns];
            if columns != 0 {
                extra.extend([0, 2, 0, 1, 0, b'A', 0]);
            }
            if columns > 1 {
                extra.extend([0, 2, 0, 1, 0, b'B', 0]);
            }
            paired(&token, &extra);
        }
        paired(&token, &[0, 0, 0, 1, 0, b'T', 0]);
        token[5] = 0x10; // Token flags 0x1000 suppress auxiliary names.
        paired(&token, &[]);
    }

    #[test]
    fn unsupported_or_truncated_sections_keep_the_entire_unresolved_section() {
        let good = section(&[0x1e, 1, 0], &[]);
        let array = section(
            &[0x20, 0, 0, 0, 0, 0, 0, 0],
            &[0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0],
        );
        for end in 0..array.len() {
            let tail = [good.clone(), array[..end].to_vec()].concat();
            let result = decode(&tail, 0, 3, &mut budget(&Limits::default()))
                .unwrap()
                .unwrap();
            assert_eq!(result.status, NativeTableFormulaStatus::Truncated, "{end}");
            assert_eq!(result.sections.len(), 1);
            assert_eq!(result.unparsed_tail_hex, hex::encode(&array[..end]));
        }
        for bad in [
            section(&[0x80], &[]),
            section(&[0], &[]),
            section(&[0x20, 0, 0, 0, 0, 0, 0, 0], &[0, 0, 0, 0, 0, 0, 0]),
        ] {
            let result = decode(&bad, 0, 1, &mut budget(&Limits::default()))
                .unwrap()
                .unwrap();
            assert_eq!(result.status, NativeTableFormulaStatus::Unsupported);
            assert!(result.sections.is_empty());
            assert_eq!(result.unparsed_tail_hex, hex::encode(bad));
        }
        for bad in [
            section(&[0x26, 0, 0, 0, 0, 0, 0], &[255; 4]),
            section(&[0x20, 0, 0, 0, 0, 0, 0, 0], &[255; 6]),
        ] {
            let result = decode(&bad, 0, 1, &mut budget(&Limits::default()))
                .unwrap()
                .unwrap();
            assert_eq!(result.status, NativeTableFormulaStatus::Truncated);
            assert!(result.sections.is_empty());
        }
    }

    #[test]
    fn flags_empty_sections_and_compact_shared_references_remain_physical_evidence() {
        assert!(
            decode(&[], 0, 0, &mut budget(&Limits::default()))
                .unwrap()
                .is_none()
        );
        let bytes = section(&[], &[]);
        let result = decode(&bytes, 100, 2, &mut budget(&Limits::default()))
            .unwrap()
            .unwrap();
        assert_eq!(result.sections[0].flag_bit, 1);
        assert_eq!(result.sections[0].flags, 0xa5);
        assert_eq!(result.sections[0].payload_offset, 100);
        for (flags, tail) in [
            (0x81, bytes.clone()),
            (1, [bytes.clone(), vec![99]].concat()),
            (0, vec![99]),
        ] {
            let result = decode(&tail, 0, flags, &mut budget(&Limits::default()))
                .unwrap()
                .unwrap();
            assert_eq!(result.status, NativeTableFormulaStatus::Unsupported);
        }
        let result = decode(
            &section(&[1, 2, 0, 0, 0], &[3, 0, 0, 0]),
            0,
            1,
            &mut budget(&Limits::default()),
        )
        .unwrap()
        .unwrap();
        assert_eq!(result.status, NativeTableFormulaStatus::Complete);
        assert_eq!(result.sections[0].extra_hex, "03000000");
    }

    #[test]
    fn formula_evidence_charges_metadata_hex_diagnostics_and_time() {
        fn project(tail: &[u8], budget: &mut Budget<'_>) -> Result<(), PackageError> {
            let mut evidence = decode(tail, 0, 1, budget)?.unwrap();
            annotate(&mut evidence, tail, None, budget)
        }
        let tail = section(&[0x1e, 1, 0], &[]);
        let limits = Limits {
            max_metadata_items: 3,
            max_string_bytes: 27,
            max_decoded_text_bytes: 34,
            ..Limits::default()
        };
        let mut b = budget(&limits);
        project(&tail, &mut b).unwrap();
        assert_eq!((b.metadata_items, b.text_bytes), (3, 34));
        for limits in [
            Limits {
                max_metadata_items: 2,
                ..limits.clone()
            },
            Limits {
                max_string_bytes: 26,
                ..limits.clone()
            },
            Limits {
                max_decoded_text_bytes: 33,
                ..limits.clone()
            },
            Limits {
                max_processing_millis: 0,
                ..limits.clone()
            },
        ] {
            assert!(matches!(
                project(&tail, &mut budget(&limits)),
                Err(PackageError::Limit(_))
            ));
        }
        let defaults = Limits::default();
        let mut b = budget(&defaults);
        let bad = section(&[0x80], &[]);
        let result = decode(&bad, 0, 1, &mut b).unwrap().unwrap();
        assert_eq!(
            b.text_bytes,
            (result.detail.unwrap().len() + bad.len() * 2) as u64
        );
        assert_eq!(b.metadata_items, 1);
        // An auxiliary scan's limit is propagated rather than becoming opaque evidence.
        let limits = Limits {
            max_processing_millis: 0,
            ..Limits::default()
        };
        assert!(matches!(
            auxiliary_length(&[3], &[], &budget(&limits)),
            Err(FramingError::Limit(_))
        ));
    }
}
