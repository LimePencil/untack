//! BIFF8 AutoFilter layouts (MS-XLS 2.4.6/2.4.8, 2.5.5) and the corresponding
//! Cell8 record layouts. Worksheet ranges come from saved defined names.
use super::*;

pub(super) fn supported(id: u16, cell8: bool) -> bool {
    matches!(id, 0x009b | 0x009d | 0x009e) || (cell8 && matches!(id, 0xb007..=0xb009))
}

fn text(
    bytes: &[u8],
    at: &mut usize,
    count: usize,
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<(u8, String), PackageError> {
    let flags = *bytes
        .get(*at)
        .ok_or_else(|| malformed("missing AutoFilter string flags"))?;
    *at += 1;
    budget.string_bound(count)?;
    // Cell8 AutoFilter strings use UTF-16 regardless of the saved flag byte.
    let wide = cell8 || flags & 1 != 0;
    let end = count
        .checked_mul(if wide { 2 } else { 1 })
        .and_then(|size| at.checked_add(size))
        .ok_or_else(|| malformed("AutoFilter string size overflow"))?;
    let data = bytes
        .get(*at..end)
        .ok_or_else(|| malformed("truncated AutoFilter string"))?;
    let units: Vec<_> = if wide {
        data.as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect()
    } else {
        data.iter().map(|b| u16::from(*b)).collect()
    };
    let value = String::from_utf16(&units).map_err(|_| malformed("invalid AutoFilter UTF-16"))?;
    budget.text(&value)?;
    *at = end;
    Ok((flags, value))
}

pub(super) fn decode(
    record: Record<'_>,
    stream: &[u8],
    stream_name: &str,
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<BinaryAutoFilterRecord, PackageError> {
    budget.metadata_item()?;
    let mut result = BinaryAutoFilterRecord {
        context: if record.id >= 0xb000 {
            BinaryFilterContext::NativeTable
        } else {
            BinaryFilterContext::Worksheet
        },
        kind: match record.id {
            0x009b => BinaryFilterRecordKind::FilterMode,
            0x009d | 0xb007 => BinaryFilterRecordKind::Info,
            0x009e | 0xb008 => BinaryFilterRecordKind::Criteria,
            0xb009 => BinaryFilterRecordKind::CriterionValue,
            _ => return Err(malformed("unexpected AutoFilter record")),
        },
        source: source_evidence(record, stream, stream_name, budget)?,
        native_table_context: None,
        column_index: None,
        column_count: None,
        flags: None,
        native_top_n: None,
        operands: Vec::new(),
        criterion_type: None,
        text: None,
        text_flags: None,
        trailing_bytes_hex: String::new(),
    };
    let bytes = record.data;
    let mut at = 0;
    match result.kind {
        BinaryFilterRecordKind::FilterMode => exact(bytes, 0, "FILTERMODE")?,
        BinaryFilterRecordKind::Info => {
            exact(bytes, 2, "AUTOFILTERINFO")?;
            result.column_count = Some(read_u16(bytes, 0)?);
            at = 2;
        }
        BinaryFilterRecordKind::Criteria => {
            if bytes.len() < 24 {
                return Err(malformed("truncated AutoFilter criteria"));
            }
            result.column_index = Some(read_u16(bytes, 0)?);
            let flags = read_u16(bytes, 2)?;
            result.flags = Some(flags);
            if flags & 0x10 != 0 && (record.id == 0x009e || (cell8 && record.id == 0xb008)) {
                budget.metadata_item()?;
                result.native_top_n = Some(NativeFilterTopN {
                    direction: if flags & 0x20 != 0 {
                        NativeFilterTopNDirection::Top
                    } else {
                        NativeFilterTopNDirection::Bottom
                    },
                    unit: if flags & 0x40 != 0 {
                        NativeFilterTopNUnit::Percent
                    } else {
                        NativeFilterTopNUnit::Items
                    },
                    quantity: flags >> 7,
                });
            }
            at = 24;
            // Top N's operand bytes are undefined, even when they resemble
            // string operands. Do not consume invented trailing strings.
            if flags & 0x10 == 0 {
                for operand in bytes[4..24].as_chunks::<10>().0 {
                    budget.metadata_item()?;
                    let value_type = operand[0];
                    let mut item = BinaryFilterOperand {
                        value_type,
                        comparison_code: operand[1],
                        value: None,
                        text_flags: None,
                        raw_hex: budget.hex(operand)?,
                    };
                    item.value = match value_type {
                        2 => Some(scalar_number(rk_number(operand, 2)?).1),
                        4 => Some(scalar_number(read_f64(operand, 2)?).1),
                        6 => {
                            let (flags, value) =
                                text(bytes, &mut at, usize::from(operand[6]), cell8, budget)?;
                            item.text_flags = Some(flags);
                            Some(CellValue::String(value))
                        }
                        8 => match operand[3] {
                            0 if operand[2] <= 1 => Some(CellValue::Boolean(operand[2] != 0)),
                            1 => Some(error_value(operand[2])),
                            _ => None,
                        },
                        _ => None,
                    };
                    match &item.value {
                        Some(CellValue::Error(value)) => budget.text(value)?,
                        Some(CellValue::Unsupported { storage_type, raw }) => {
                            if let Some(storage_type) = storage_type {
                                budget.text(storage_type)?;
                            }
                            if let Some(raw) = raw {
                                budget.text(raw)?;
                            }
                        }
                        _ => {}
                    }
                    result.operands.push(item);
                }
            }
        }
        BinaryFilterRecordKind::CriterionValue => {
            result.column_index = Some(read_u16(bytes, 0)?);
            result.criterion_type = Some(
                *bytes
                    .get(2)
                    .ok_or_else(|| malformed("missing native filter criterion type"))?,
            );
            let count = usize::from(read_u16(bytes, 3)?);
            at = 5;
            let (flags, value) = text(bytes, &mut at, count, true, budget)?;
            result.text_flags = Some(flags);
            result.text = Some(value);
        }
    }
    result.trailing_bytes_hex = budget.hex(&bytes[at..])?;
    Ok(result)
}

fn source_evidence(
    record: Record<'_>,
    stream: &[u8],
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<BinaryRecordEvidence, PackageError> {
    let end = record
        .offset
        .checked_add(record.header_size())
        .and_then(|end| end.checked_add(record.data.len()))
        .ok_or_else(|| malformed("AutoFilter source offset overflow"))?;
    let raw = stream
        .get(record.offset..end)
        .ok_or_else(|| malformed("AutoFilter source outside stream"))?;
    budget.text(stream_name)?;
    Ok(BinaryRecordEvidence {
        stream: stream_name.into(),
        offset: record.offset as u64,
        record_id: record.id,
        raw_offset: None,
        raw_hex: budget.hex(raw)?,
    })
}

/// Bind the unique same-sheet _FilterDatabase area to a consistent physical
/// AutoFilterInfo followed by its criteria (MS-XLS 2.4.6).
pub(super) fn associate_worksheet_range(
    sheet: &mut Sheet,
    range: CellRange,
    defined_name_index: usize,
    name_record: Record<'_>,
    custom_view_filter_ranges: &[Range<usize>],
    stream: &[u8],
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    use BinaryFilterRecordKind as Kind;
    let mut info_record_index = None;
    let mut criterion_columns = BTreeSet::new();
    let mut criteria = Vec::new();
    let mut view_ranges = custom_view_filter_ranges.iter().peekable();
    for (record_index, record) in sheet.binary_auto_filter_records.iter().enumerate() {
        budget.time()?;
        view_ranges.next_if(|range| range.end <= record_index);
        if record.context != BinaryFilterContext::Worksheet
            || view_ranges
                .peek()
                .is_some_and(|range| range.contains(&record_index))
        {
            continue;
        }
        match record.kind {
            Kind::Info => {
                if record.column_count.map(u32::from) != Some(range.width())
                    || info_record_index.is_some()
                {
                    return Ok(());
                }
                info_record_index = Some(record_index);
            }
            Kind::Criteria => {
                let Some(column_index) = record.column_index.map(u32::from) else {
                    return Ok(());
                };
                if info_record_index.is_none()
                    || column_index >= range.width()
                    || !criterion_columns.insert(column_index)
                {
                    return Ok(());
                }
                criteria.push(BinaryWorksheetAutoFilterCriterion {
                    record_index,
                    worksheet_column: range.start().column() + column_index,
                });
            }
            _ => {}
        }
    }
    if let Some(info_record_index) = info_record_index {
        budget.metadata_item()?;
        for _ in &criteria {
            budget.metadata_item()?;
        }
        let defined_name_source = source_evidence(name_record, stream, &sheet.part, budget)?;
        sheet.binary_worksheet_auto_filter = Some(BinaryWorksheetAutoFilter {
            range,
            defined_name_index,
            defined_name_source,
            info_record_index,
            criteria,
        });
    }
    Ok(())
}

/// Merge physical references and filter records within one parsed worksheet.
/// Both vectors retain source order; nested substreams never enter these lists.
pub(super) fn associate_native_table_context(
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    use NativeTableAssociationStatus as Association;
    use NativeTableFilterContextStatus as Status;
    let mut associations = sheet
        .native_table_associations
        .iter()
        .enumerate()
        .peekable();
    let mut status = Status::NoReference;
    let mut association_index = None;
    let mut latest_reference_record_index = None;
    for filter in &mut sheet.binary_auto_filter_records {
        budget.time()?;
        if filter.context != BinaryFilterContext::NativeTable {
            continue;
        }
        while let Some(&(index, association)) = associations.peek() {
            budget.time()?;
            let reference = &sheet.native_table_records[association.reference_record_index];
            if reference.source.offset >= filter.source.offset {
                break;
            }
            latest_reference_record_index = Some(association.reference_record_index);
            match association.status {
                Association::ZeroId => {
                    // Zero is not a valid table ID; it does not replace the current table.
                }
                Association::Linked => {
                    status = Status::Linked;
                    association_index = Some(index);
                }
                _ => {
                    // Canonical association uncertainty does not establish
                    // whether the table lookup succeeded or kept the previous table.
                    status = Status::UnresolvedReference;
                    association_index = Some(index);
                }
            }
            associations.next();
        }
        budget.metadata_item()?;
        let method = "unique_finalized_native_table_dispatch_v1";
        budget.text(method)?;
        filter.native_table_context = Some(NativeTableFilterContext {
            method: method.into(),
            status,
            association_index,
            latest_reference_record_index,
        });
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

    #[test]
    fn dispatch_context_charges_each_object_and_method_and_checks_time() {
        let limits = Limits::default();
        let raw = [7, 0xb0, 2, 0, 0, 0];
        let filter = decode(
            Record {
                id: 0xb007,
                offset: 0,
                header_size: 4,
                data: &raw[4..],
            },
            &raw,
            "Workbook",
            true,
            &mut budget(&limits),
        )
        .unwrap();
        let mut sheet = Sheet::new("sheet1", "S", 0, "Workbook");
        sheet.binary_auto_filter_records = vec![filter; 2];
        let method_bytes = "unique_finalized_native_table_dispatch_v1".len() as u64;
        let exact = Limits {
            max_metadata_items: 2,
            max_decoded_text_bytes: 2 * method_bytes,
            max_string_bytes: method_bytes,
            ..Limits::default()
        };
        let mut charged = budget(&exact);
        associate_native_table_context(&mut sheet.clone(), &mut charged).unwrap();
        assert_eq!(charged.metadata_items, 2);
        assert_eq!(charged.text_bytes, 2 * method_bytes);
        assert_eq!(charged.cells, 0);
        for constrained in [
            Limits {
                max_metadata_items: 1,
                ..exact.clone()
            },
            Limits {
                max_decoded_text_bytes: 2 * method_bytes - 1,
                ..exact.clone()
            },
            Limits {
                max_string_bytes: method_bytes - 1,
                ..exact.clone()
            },
            Limits {
                max_processing_millis: 0,
                ..exact
            },
        ] {
            assert!(matches!(
                associate_native_table_context(&mut sheet.clone(), &mut budget(&constrained)),
                Err(PackageError::Limit(_))
            ));
        }
        for filter in &mut sheet.binary_auto_filter_records {
            filter.context = BinaryFilterContext::Worksheet;
        }
        let none = Limits {
            max_metadata_items: 0,
            max_decoded_text_bytes: 0,
            ..limits
        };
        let mut uncharged = budget(&none);
        associate_native_table_context(&mut sheet, &mut uncharged).unwrap();
        assert_eq!(uncharged.metadata_items, 0);
        assert_eq!(uncharged.text_bytes, 0);
        assert!(
            sheet
                .binary_auto_filter_records
                .iter()
                .all(|f| f.native_table_context.is_none())
        );
    }

    fn ranking_payload(flags: u16) -> Vec<u8> {
        let mut bytes = vec![0xaa; 24];
        bytes[..2].copy_from_slice(&u16::MAX.to_le_bytes());
        bytes[2..4].copy_from_slice(&flags.to_le_bytes());
        // Undefined Top N operands deliberately resemble truncated strings.
        for at in [4, 14] {
            bytes[at] = 6;
            bytes[at + 6] = 255;
        }
        bytes.extend([0xde, 0xad]);
        bytes
    }

    fn decode_filter(
        id: u16,
        payload: &[u8],
        cell8: bool,
        budget: &mut Budget<'_>,
    ) -> Result<BinaryAutoFilterRecord, PackageError> {
        let mut stream = vec![0xcc; 3];
        stream.extend(id.to_le_bytes());
        stream.extend(u16::try_from(payload.len()).unwrap().to_le_bytes());
        stream.extend(payload);
        decode(
            Record {
                id,
                offset: 3,
                header_size: 4,
                data: &stream[7..],
            },
            &stream,
            "Workbook",
            cell8,
            budget,
        )
    }

    #[test]
    fn native_top_n_preserves_all_saved_parameters_and_undefined_operands() {
        let limits = Limits::default();
        for quantity in [0u16, 1, 100, 101, 511] {
            for (direction_bit, direction) in [
                (0, NativeFilterTopNDirection::Bottom),
                (0x20, NativeFilterTopNDirection::Top),
            ] {
                for (unit_bit, unit) in [
                    (0, NativeFilterTopNUnit::Items),
                    (0x40, NativeFilterTopNUnit::Percent),
                ] {
                    let flags = (quantity << 7) | 0x10 | direction_bit | unit_bit | 0x0f;
                    let payload = ranking_payload(flags);
                    let item = decode_filter(0xb008, &payload, true, &mut budget(&limits)).unwrap();
                    assert_eq!(
                        item.native_top_n,
                        Some(NativeFilterTopN {
                            direction,
                            unit,
                            quantity
                        })
                    );
                    assert_eq!(item.flags, Some(flags));
                    assert_eq!(item.column_index, Some(u16::MAX));
                    assert_eq!(item.context, BinaryFilterContext::NativeTable);
                    assert_eq!(item.kind, BinaryFilterRecordKind::Criteria);
                    assert!(item.operands.is_empty());
                    assert!(item.native_table_context.is_none());
                    assert_eq!(item.trailing_bytes_hex, "dead");
                    assert_eq!(item.source.offset, 3);
                    assert_eq!(item.source.record_id, 0xb008);
                    let mut raw = vec![8, 0xb0, 26, 0];
                    raw.extend(&payload);
                    assert_eq!(item.source.raw_hex, hex::encode(raw));
                }
            }
        }
    }

    #[test]
    fn native_top_n_gate_does_not_change_record_or_operand_admission() {
        let limits = Limits::default();
        let enabled = ranking_payload(0xffff);
        for cell8 in [false, true] {
            let item = decode_filter(0x009e, &enabled, cell8, &mut budget(&limits)).unwrap();
            assert_eq!(item.native_top_n.unwrap().quantity, 511);
            assert!(item.operands.is_empty());
            assert_eq!(item.flags, Some(0xffff));
            assert_eq!(item.trailing_bytes_hex, "dead");
        }
        let foreign = decode_filter(0xb008, &enabled, false, &mut budget(&limits)).unwrap();
        assert!(foreign.native_top_n.is_none());
        assert!(!supported(0xb008, false));
        let mut disabled = vec![0; 24];
        disabled[2..4].copy_from_slice(&0xffefu16.to_le_bytes());
        let mut charged = budget(&limits);
        let item = decode_filter(0xb008, &disabled, true, &mut charged).unwrap();
        assert!(item.native_top_n.is_none());
        assert_eq!(item.operands.len(), 2);
        assert_eq!(charged.metadata_items, 3); // Record plus two ordinary operands.
        assert_eq!(item.flags, Some(0xffef));
        for (id, payload) in [(0xb007, vec![0xff, 0xff]), (0xb009, vec![0, 0, 5, 0, 0, 0])] {
            let item = decode_filter(id, &payload, true, &mut budget(&limits)).unwrap();
            assert!(item.native_top_n.is_none());
        }
        for end in 0..24 {
            let error =
                decode_filter(0xb008, &enabled[..end], true, &mut budget(&limits)).unwrap_err();
            assert!(error.to_string().contains("truncated AutoFilter criteria"));
        }
        let exact = decode_filter(0xb008, &enabled[..24], true, &mut budget(&limits)).unwrap();
        assert_eq!(exact.native_top_n.unwrap().quantity, 511);
        assert!(exact.operands.is_empty());
        assert!(exact.trailing_bytes_hex.is_empty());
        // Disabling Top N restores the existing operand string checks; the new
        // projection must not turn undefined bytes into typed operands.
        let mut invalid_strings = enabled;
        invalid_strings[2] &= !0x10;
        assert!(decode_filter(0xb008, &invalid_strings, true, &mut budget(&limits)).is_err());
    }

    #[test]
    fn native_top_n_serialization_is_additive_and_defaults_to_absence() {
        let limits = Limits::default();
        for (flags, direction, unit) in [
            (0x10u16, "bottom", "items"),
            (0x30, "top", "items"),
            (0x50, "bottom", "percent"),
            (0x70, "top", "percent"),
        ] {
            let item = decode_filter(
                0xb008,
                &ranking_payload(flags | (511 << 7)),
                true,
                &mut budget(&limits),
            )
            .unwrap();
            let mut json = serde_json::to_value(&item).unwrap();
            assert_eq!(
                json["native_top_n"],
                serde_json::json!({
                    "direction": direction, "unit": unit, "quantity": 511,
                })
            );
            let round_trip: BinaryAutoFilterRecord = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(round_trip, item);
            json.as_object_mut().unwrap().remove("native_top_n");
            let legacy: BinaryAutoFilterRecord = serde_json::from_value(json.clone()).unwrap();
            let mut without_projection = item;
            without_projection.native_top_n = None;
            assert_eq!(legacy, without_projection);
            assert_eq!(serde_json::to_value(legacy).unwrap(), json);
        }
    }

    #[test]
    fn native_top_n_charges_one_object_and_no_additional_owned_text() {
        let defaults = Limits::default();
        let payload = ranking_payload((101 << 7) | 0x70);
        let mut ordinary_budget = budget(&defaults);
        let ordinary = decode_filter(0xb008, &payload, false, &mut ordinary_budget).unwrap();
        assert_eq!(ordinary_budget.metadata_items, 1);
        assert!(ordinary.native_top_n.is_none());
        let exact = Limits {
            max_metadata_items: 2,
            max_decoded_text_bytes: ordinary_budget.text_bytes,
            max_string_bytes: ordinary.source.raw_hex.len() as u64,
            ..defaults.clone()
        };
        let one_item = Limits {
            max_metadata_items: 1,
            ..exact.clone()
        };
        for (id, cell8) in [(0x009e, false), (0x009e, true), (0xb008, true)] {
            let mut ranked_budget = budget(&exact);
            let ranked = decode_filter(id, &payload, cell8, &mut ranked_budget).unwrap();
            assert!(ranked.native_top_n.is_some());
            assert_eq!(
                ranked_budget.metadata_items,
                ordinary_budget.metadata_items + 1
            );
            assert_eq!(ranked_budget.text_bytes, ordinary_budget.text_bytes);
            assert_eq!(ranked_budget.cells, ordinary_budget.cells);
            assert!(matches!(
                decode_filter(id, &payload, cell8, &mut budget(&one_item)),
                Err(PackageError::Limit(_))
            ));
        }
        for limits in [
            Limits {
                max_decoded_text_bytes: exact.max_decoded_text_bytes - 1,
                ..exact.clone()
            },
            Limits {
                max_string_bytes: exact.max_string_bytes - 1,
                ..exact.clone()
            },
            Limits {
                max_processing_millis: 0,
                ..exact
            },
        ] {
            for id in [0x009e, 0xb008] {
                assert!(matches!(
                    decode_filter(id, &payload, true, &mut budget(&limits)),
                    Err(PackageError::Limit(_))
                ));
            }
        }
    }
}
