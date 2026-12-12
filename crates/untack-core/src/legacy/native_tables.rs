//! Cell8 table archive records (definition, column, formula and end records).
//! Keep physical order and opaque fields; derive ID associations separately.

use super::*;

pub(super) fn is_global(id: u16) -> bool {
    matches!(id, 0xb005 | 0xb00b | 0xb00d)
}

fn string(
    bytes: &[u8],
    at: &mut usize,
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    let count = read_u32(bytes, *at)? as usize;
    *at += 4;
    if count == u32::MAX as usize {
        return Ok(None);
    }
    budget.string_bound(count)?;
    let end = count
        .checked_mul(2)
        .and_then(|length| at.checked_add(length))
        .ok_or_else(|| malformed("native table string size overflow"))?;
    let data = bytes
        .get(*at..end)
        .ok_or_else(|| malformed("truncated native table string"))?;
    let units: Vec<_> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let text = String::from_utf16(&units).map_err(|_| malformed("invalid native table UTF-16"))?;
    budget.text(&text)?;
    *at = end;
    Ok(Some(text))
}

pub(super) fn decode(
    record: Record<'_>,
    stream: &[u8],
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<NativeTableRecord, PackageError> {
    budget.metadata_item()?;
    let end = record
        .offset
        .checked_add(record.header_size())
        .and_then(|end| end.checked_add(record.data.len()))
        .ok_or_else(|| malformed("native table record offset overflow"))?;
    let raw = stream
        .get(record.offset..end)
        .ok_or_else(|| malformed("native table record outside stream"))?;
    budget.text(stream_name)?;
    let mut result = NativeTableRecord {
        kind: match record.id {
            0xb005 => NativeTableRecordKind::Definition,
            0xb00b => NativeTableRecordKind::Column,
            0xb00d => NativeTableRecordKind::End,
            0xb00a => NativeTableRecordKind::Reference,
            _ => return Err(malformed("unexpected native table record")),
        },
        source: BinaryRecordEvidence {
            stream: stream_name.into(),
            offset: record.offset as u64,
            record_id: record.id,
            raw_offset: None,
            raw_hex: budget.hex(raw)?,
        },
        range: None,
        table_id: None,
        fields: Vec::new(),
        strings: Vec::new(),
        flags: None,
        opaque_tail_hex: String::new(),
        definition_properties: None,
        column_properties: None,
        formula_evidence: None,
    };
    let bytes = record.data;
    let mut at = 0;
    match result.kind {
        NativeTableRecordKind::Definition | NativeTableRecordKind::Column => {
            let words = if record.id == 0xb005 { 16 } else { 6 };
            for _ in 0..words {
                result.fields.push(read_u32(bytes, at)?);
                at += 4;
            }
            if record.id == 0xb005 {
                // B005 stores coordinates as u32 fields. CellAddress checks
                // that all four values fit within worksheet bounds.
                let [first_row, last_row, first_col, last_col] =
                    result.fields[..4].try_into().unwrap();
                result.range = Some(
                    CellRange::new(
                        CellAddress::from_zero_based(first_row, first_col)
                            .map_err(|_| malformed("invalid native table start"))?,
                        CellAddress::from_zero_based(last_row, last_col)
                            .map_err(|_| malformed("invalid native table end"))?,
                    )
                    .map_err(|_| malformed("reversed native table range"))?,
                );
                result.table_id = Some(result.fields[5]);
            }
            for _ in 0..3 {
                result.strings.push(string(bytes, &mut at, budget)?);
            }
            // Three following style labels are framed but not decoded/retained.
            for _ in 0..3 {
                let count = read_u32(bytes, at)?;
                at += 4;
                if count != u32::MAX {
                    let end = (count as usize)
                        .checked_mul(2)
                        .and_then(|n| at.checked_add(n))
                        .ok_or_else(|| malformed("native table string size overflow"))?;
                    bytes
                        .get(at..end)
                        .ok_or_else(|| malformed("truncated native table string"))?;
                    at = end;
                }
            }
            if record.id == 0xb00b {
                result.flags =
                    Some(u16::from(*bytes.get(at).ok_or_else(|| {
                        malformed("missing native table column flags")
                    })?));
                at += 1;
                result.opaque_tail_hex = budget.hex(&bytes[at..])?;
                result.formula_evidence = native_table_formulas::decode(
                    &bytes[at..],
                    at,
                    result.flags.unwrap() as u8,
                    budget,
                )?;
                at = bytes.len();
            }
        }
        NativeTableRecordKind::Reference => {
            result.table_id = Some(read_u32(bytes, at)?);
            at += 4;
        }
        NativeTableRecordKind::End => {}
    }
    if at != bytes.len() {
        return Err(malformed("unexpected trailing native table bytes"));
    }
    properties(&mut result, budget)?;
    Ok(result)
}

fn properties(record: &mut NativeTableRecord, budget: &mut Budget<'_>) -> Result<(), PackageError> {
    // These names follow the field order shared with the XLSB table archive
    // records and the corresponding OOXML table attributes. Keep positional/raw evidence unchanged.
    // Charge aliases before cloning: nullable strings must not bypass limits.
    let mut text = |index: usize| -> Result<Option<String>, PackageError> {
        let value = &record.strings[index];
        if let Some(value) = value {
            budget.text(value)?;
        }
        Ok(value.clone())
    };
    let fields = &record.fields;
    match record.kind {
        NativeTableRecordKind::Definition => {
            record.definition_properties = Some(NativeTableDefinitionProperties {
                table_type_code: fields[4],
                // Cell8 B005 uses the MS-XLS TableFeatureType SourceType codes
                // unchanged. That domain differs from XML table types.
                source_type: match fields[4] {
                    0 => Some(NativeTableSourceType::Range),
                    1 => Some(NativeTableSourceType::WebProviderList),
                    2 => Some(NativeTableSourceType::XmlMapper),
                    3 => Some(NativeTableSourceType::ExternalDataQuery),
                    _ => None,
                },
                header_row_count: fields[6],
                totals_row_count: fields[7],
                totals_row_shown: fields[8] & 1 != 0,

                connection_id: fields[15],
                name: text(0)?,
                display_name: text(1)?,
                comment: text(2)?,
            });
        }
        NativeTableRecordKind::Column => {
            // The custom-totals formula is saved in the flag-bit 1 section and
            // is meaningful only when the totals function code is 9 (custom).
            // Other sections/codes retain framing without a guessed role.
            if fields[1] == 9
                && let Some(evidence) = &mut record.formula_evidence
            {
                for section in &mut evidence.sections {
                    if section.flag_bit == 1 {
                        section.role = Some(NativeTableFormulaRole::CustomTotals);
                    }
                }
            }
            record.column_properties = Some(NativeTableColumnProperties {
                column_id: fields[0],
                totals_row_function_code: fields[1],
                // These native codes do not use the OOXML totalsRowFunction enum
                // order. Preserve the complete u32 above, including unknown values.
                totals_row_function: match fields[1] {
                    0 => Some(NativeTableTotalsFunction::None),
                    1 => Some(NativeTableTotalsFunction::Average),
                    2 => Some(NativeTableTotalsFunction::Count),
                    3 => Some(NativeTableTotalsFunction::CountNumbers),
                    4 => Some(NativeTableTotalsFunction::Maximum),
                    5 => Some(NativeTableTotalsFunction::Minimum),
                    6 => Some(NativeTableTotalsFunction::Sum),
                    7 => Some(NativeTableTotalsFunction::StandardDeviation),
                    8 => Some(NativeTableTotalsFunction::Variance),
                    9 => Some(NativeTableTotalsFunction::Custom),
                    _ => None,
                },

                query_table_field_id: fields[5],
                name: text(0)?,
                caption: text(1)?,
                totals_row_label: text(2)?,
            });
        }
        NativeTableRecordKind::End | NativeTableRecordKind::Reference => {}
    }
    Ok(())
}

#[derive(Default)]
struct DefinitionGroup {
    definition: usize,
    columns: Vec<usize>,
    ends: Vec<usize>,
}

fn copy_indices(indices: &[usize], budget: &mut Budget<'_>) -> Result<Vec<usize>, PackageError> {
    // Repeated references can multiply retained index lists. Charge every
    // copied entry before allocation, not only the association object.
    for _ in indices {
        budget.metadata_item()?;
    }
    Ok(indices.to_vec())
}

pub(super) fn associate(
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    use NativeTableAssociationStatus as Status;
    use NativeTableRecordKind as Kind;
    let mut groups: Vec<DefinitionGroup> = Vec::new();
    let mut by_id: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (index, record) in workbook.native_table_records.iter().enumerate() {
        budget.time()?;
        if record.kind == Kind::Definition {
            let id = record.table_id.expect("decoded definition has an ID");
            by_id.entry(id).or_default().push(groups.len());
            groups.push(DefinitionGroup {
                definition: index,
                ..DefinitionGroup::default()
            });
        } else if let Some(group) = groups.last_mut() {
            match record.kind {
                Kind::Column if group.ends.is_empty() => group.columns.push(index),
                Kind::End => group.ends.push(index),
                // Orphan records and records after finalization stay physical.
                _ => {}
            }
        }
    }
    for sheet in &mut workbook.sheets {
        for (reference_record_index, reference) in sheet.native_table_records.iter().enumerate() {
            budget.time()?;
            if reference.kind != Kind::Reference {
                continue;
            }
            budget.metadata_item()?;
            let method = "unique_finalized_native_table_id_v1";
            budget.text(method)?;
            let id = reference.table_id.expect("decoded reference has an ID");
            let matches = by_id.get(&id).map(Vec::as_slice).unwrap_or_default();
            let mut association = NativeTableAssociation {
                method: method.into(),
                status: Status::MissingDefinition,
                table_id: id,
                reference_record_index,
                definition_record_indices: Vec::new(),
                column_record_indices: Vec::new(),
                end_record_indices: Vec::new(),
                range: None,
            };
            for &index in matches {
                budget.metadata_item()?;
                association
                    .definition_record_indices
                    .push(groups[index].definition);
            }
            association.status = if id == 0 {
                // Zero is never a valid table ID.
                Status::ZeroId
            } else if matches.len() > 1 {
                Status::AmbiguousDefinition
            } else if let Some(&index) = matches.first() {
                let group = &groups[index];
                association.column_record_indices = copy_indices(&group.columns, budget)?;
                association.end_record_indices = copy_indices(&group.ends, budget)?;
                let range = workbook.native_table_records[group.definition]
                    .range
                    .expect("decoded definition has a range");
                if group.ends.is_empty() {
                    Status::MissingEnd
                } else if group.ends.len() > 1 {
                    Status::RepeatedEnd
                } else if group.columns.len() != range.width() as usize {
                    // A table whose column-record count differs from its range width is inconsistent.
                    Status::ColumnCountMismatch
                } else {
                    association.range = Some(range);
                    Status::Linked
                }
            } else {
                Status::MissingDefinition
            };
            sheet.native_table_associations.push(association);
        }
        auto_filters::associate_native_table_context(sheet, budget)?;
    }
    Ok(())
}
