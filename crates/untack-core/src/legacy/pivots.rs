//! Stored native BIFF5/7, BIFF8 and Cell8 pivot views and cache streams.
//! BIFF8 layouts follow MS-XLS; BIFF5/7 byte strings are verified against
//! original Excel 95 documents, and Cell8 widths follow observed Cell8 layouts.
//! Records include SXVIEW/SXVD/SXVI/SXIVD/SXPI/SXDI and SXDB/SXFDB/SXDBB.
//! Stored grouping associations and layout/extension metadata are extracted;
//! cache refresh, group calculation, filtering and rendering are not executed.

use super::*;

/// Selected from the authoritative Workbook BOF, never inferred from a string
/// flag or a cache stream name. Excel 5/95 strings have no Unicode flag byte.
#[derive(Clone, Copy)]
enum Dialect {
    Biff8,
    Biff5(older::CodePage),
    Cell8,
}

fn evidence(
    record: Record<'_>,
    stream: &[u8],
    name: &str,
    budget: &mut Budget<'_>,
) -> Result<BinaryRecordEvidence, PackageError> {
    budget.metadata_item()?;
    let end = record
        .offset
        .checked_add(record.header_size())
        .and_then(|x| x.checked_add(record.data.len()))
        .ok_or_else(|| malformed("pivot evidence offset overflow"))?;
    let bytes = stream
        .get(record.offset..end)
        .ok_or_else(|| malformed("pivot evidence outside source stream"))?;
    budget.text(name)?;
    Ok(BinaryRecordEvidence {
        stream: name.to_owned(),
        offset: record.offset as u64,
        record_id: record.id,
        raw_offset: None,
        raw_hex: budget.hex(bytes)?,
    })
}

fn no_count_string(
    bytes: &[u8],
    at: &mut usize,
    count: u16,
    dialect: Dialect,
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    if count == 0xffff {
        return Ok(None);
    }
    budget.string_bound(count as usize)?;
    if let Dialect::Biff5(codepage) = dialect {
        let end = at
            .checked_add(usize::from(count))
            .ok_or_else(|| malformed("pivot byte string overflow"))?;
        let bytes = bytes
            .get(*at..end)
            .ok_or_else(|| malformed("truncated pivot byte string"))?;
        *at = end;
        return codepage.decode(bytes, budget).map(Some);
    }
    let flags = *bytes
        .get(*at)
        .ok_or_else(|| malformed("truncated pivot Unicode flag"))?;
    *at += 1;
    let wide = matches!(dialect, Dialect::Cell8) || flags & 1 != 0;
    let length = usize::from(count) * if wide { 2 } else { 1 };
    let text = bytes
        .get(*at..at.saturating_add(length))
        .ok_or_else(|| malformed("truncated pivot Unicode text"))?;
    *at += length;
    let units: Vec<u16> = if wide {
        text.as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect()
    } else {
        text.iter().map(|&b| u16::from(b)).collect()
    };
    let value = String::from_utf16(&units).map_err(|_| malformed("invalid pivot UTF-16"))?;
    budget.text(&value)?;
    Ok(Some(value))
}

fn string(
    bytes: &[u8],
    at: &mut usize,
    dialect: Dialect,
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    let count = read_u16(bytes, *at)?;
    *at += 2;
    no_count_string(bytes, at, count, dialect, budget)
}

fn body(bytes: &[u8]) -> Result<CellRange, PackageError> {
    let start = CellAddress::from_zero_based(
        u32::from(read_u16(bytes, 0)?),
        u32::from(read_u16(bytes, 4)?),
    )
    .map_err(|_| malformed("invalid pivot body start"))?;
    let end = CellAddress::from_zero_based(
        u32::from(read_u16(bytes, 2)?),
        u32::from(read_u16(bytes, 6)?),
    )
    .map_err(|_| malformed("invalid pivot body end"))?;
    CellRange::new(start, end).map_err(|_| malformed("reversed pivot body"))
}

fn view(
    record: Record<'_>,
    stream: &[u8],
    name: &str,
    dialect: Dialect,
    budget: &mut Budget<'_>,
) -> Result<BinaryPivotTable, PackageError> {
    if matches!(dialect, Dialect::Cell8) {
        return cell8_view(record, stream, name, budget);
    }
    let b = record.data;
    let name_count = read_u16(b, 40)?;
    let caption_count = read_u16(b, 42)?;
    let mut at = 44;
    let table_name = no_count_string(b, &mut at, name_count, dialect, budget)?;
    let data_caption = no_count_string(b, &mut at, caption_count, dialect, budget)?;
    Ok(BinaryPivotTable {
        name: table_name,
        data_caption,
        body: body(b)?,
        cache_index: read_u16(b, 14)?,
        first_header_row: u32::from(read_u16(b, 8)?),
        first_data_row: u32::from(read_u16(b, 10)?),
        first_data_column: read_u16(b, 12)?,
        data_axis_flags: read_u16(b, 18)?,
        data_position: read_u16(b, 20)? as i16,
        declared_field_count: read_u16(b, 22)?,
        declared_row_field_count: read_u16(b, 24)?,
        declared_column_field_count: read_u16(b, 26)?,
        declared_page_field_count: read_u16(b, 28)?,
        declared_data_field_count: read_u16(b, 30)?,
        declared_row_line_count: u32::from(read_u16(b, 32)?),
        declared_column_line_count: read_u16(b, 34)?,
        flags: read_u16(b, 36)?,
        fields: Vec::new(),
        row_fields: Vec::new(),
        column_fields: Vec::new(),
        page_fields: Vec::new(),
        data_fields: Vec::new(),
        layout_lines: Vec::new(),
        record_metadata: Vec::new(),
        source: evidence(record, stream, name, budget)?,
        other_records: Vec::new(),
    })
}

/// Cell8 worksheet SXVIEW record. The fixed header has this exact field-size
/// sequence: 4,4,2,2,4,4,2,2,2,2,2,2,2,2,2,2,4,2,2,2,2,2 (54 bytes).
fn cell8_view(
    record: Record<'_>,
    stream: &[u8],
    name: &str,
    budget: &mut Budget<'_>,
) -> Result<BinaryPivotTable, PackageError> {
    let b = record.data;
    let first = CellAddress::from_zero_based(read_u32(b, 0)?, u32::from(read_u16(b, 8)?))
        .map_err(|_| malformed("invalid Cell8 pivot body start"))?;
    let last = CellAddress::from_zero_based(read_u32(b, 4)?, u32::from(read_u16(b, 10)?))
        .map_err(|_| malformed("invalid Cell8 pivot body end"))?;
    let mut at = 54;
    let table_name = no_count_string(b, &mut at, read_u16(b, 50)?, Dialect::Cell8, budget)?;
    let caption_count = read_u16(b, 52)?;
    let data_caption = if caption_count == 0 {
        Some(String::new()) // The flag and text are absent when this count is zero.
    } else {
        no_count_string(b, &mut at, caption_count, Dialect::Cell8, budget)?
    };
    Ok(BinaryPivotTable {
        name: table_name,
        data_caption,
        body: CellRange::new(first, last).map_err(|_| malformed("reversed Cell8 pivot body"))?,
        cache_index: read_u16(b, 22)?,
        first_header_row: read_u32(b, 12)?,
        first_data_row: read_u32(b, 16)?,
        first_data_column: read_u16(b, 20)?,
        data_axis_flags: read_u16(b, 26)?,
        data_position: read_u16(b, 28)? as i16,
        declared_field_count: read_u16(b, 30)?,
        declared_row_field_count: read_u16(b, 32)?,
        declared_column_field_count: read_u16(b, 34)?,
        declared_page_field_count: read_u16(b, 36)?,
        declared_data_field_count: read_u16(b, 38)?,
        declared_row_line_count: read_u32(b, 40)?,
        declared_column_line_count: read_u16(b, 44)?,
        flags: read_u16(b, 46)?,
        fields: Vec::new(),
        row_fields: Vec::new(),
        column_fields: Vec::new(),
        page_fields: Vec::new(),
        data_fields: Vec::new(),
        layout_lines: Vec::new(),
        record_metadata: Vec::new(),
        source: evidence(record, stream, name, budget)?,
        other_records: Vec::new(),
    })
}

pub(super) fn extract_sheet(
    records: &[Record<'_>],
    stream: &[u8],
    name: &str,
    cell8: bool,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    extract_sheet_dialect(
        records,
        stream,
        name,
        if cell8 {
            Dialect::Cell8
        } else {
            Dialect::Biff8
        },
        sheet,
        budget,
    )
}

pub(super) fn extract_older_sheet(
    records: &[Record<'_>],
    stream: &[u8],
    name: &str,
    codepage: older::CodePage,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    extract_sheet_dialect(
        records,
        stream,
        name,
        Dialect::Biff5(codepage),
        sheet,
        budget,
    )
}

fn metadata_field(
    fields: &mut BTreeMap<String, String>,
    key: &str,
    value: impl ToString,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    let value = value.to_string();
    budget.metadata_item()?;
    budget.text(key)?;
    budget.text(&value)?;
    fields.insert(key.to_owned(), value);
    Ok(())
}

/// Auxiliary layouts are additive: unverified or truncated variants keep their
/// raw record evidence without turning metadata absence into workbook failure.
fn record_metadata(
    record: Record<'_>,
    dialect: Dialect,
    field_index: Option<u32>,
    budget: &mut Budget<'_>,
) -> Result<Option<BinaryPivotRecordMetadata>, PackageError> {
    let b = record.data;
    let mut fields = BTreeMap::new();
    match record.id {
        0x0122 if b.len() == 12 => {
            let number = f64::from_le_bytes(b[..8].try_into().unwrap());
            metadata_field(
                &mut fields,
                "refresh_date_number_bits",
                format!("{:016x}", number.to_bits()),
                budget,
            )?;
            if number.is_finite() {
                metadata_field(&mut fields, "refresh_date_number", number, budget)?;
            }
            metadata_field(&mut fields, "formula_count", read_u32(b, 8)?, budget)?;
        }
        0x01bb if b.len() == 2 => {
            metadata_field(&mut fields, "sql_type", read_u16(b, 0)? as i16, budget)?;
        }
        0x0864 if b.len() >= 6 && read_u16(b, 0)? == 0x0864 => {
            metadata_field(&mut fields, "future_record_flags", read_u16(b, 2)?, budget)?;
            metadata_field(&mut fields, "class", b[4], budget)?;
            metadata_field(&mut fields, "subtype", b[5], budget)?;
        }
        0x0100 if b.len() >= 10 => {
            let flags = read_u16(b, 0)?;
            metadata_field(&mut fields, "flags", flags, budget)?;
            metadata_field(&mut fields, "layout_flags", b[2], budget)?;
            metadata_field(&mut fields, "auto_show_count", b[3], budget)?;
            metadata_field(
                &mut fields,
                "auto_sort_data_item",
                read_u16(b, 4)? as i16,
                budget,
            )?;
            metadata_field(
                &mut fields,
                "auto_show_data_item",
                read_u16(b, 6)? as i16,
                budget,
            )?;
            metadata_field(&mut fields, "number_format_id", read_u16(b, 8)?, budget)?;
            for (key, mask) in [
                ("show_all_items", 1),
                ("auto_sort", 0x200),
                ("ascending_sort", 0x400),
                ("auto_show", 0x800),
                ("top_auto_show", 0x1000),
                ("hide_new_items", 0x8000),
            ] {
                metadata_field(&mut fields, key, flags & mask != 0, budget)?;
            }
            // Cell8 stores an additional 16-bit field before the
            // optional caption header. Its meaning is not inferred here.
            if matches!(dialect, Dialect::Cell8) && b.len() >= 12 {
                metadata_field(&mut fields, "cell8_extra_flags", read_u16(b, 10)?, budget)?;
            }
            let opt = if matches!(dialect, Dialect::Cell8) {
                12
            } else {
                10
            };
            if b.len() >= opt + 10 {
                let count = read_u16(b, opt)?;
                let mut at = opt + 10;
                match no_count_string(b, &mut at, count, dialect, budget) {
                    Ok(Some(caption)) => {
                        metadata_field(&mut fields, "subtotal_caption", caption, budget)?
                    }
                    Ok(None) | Err(PackageError::MalformedPackage(_)) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        0x00f1 if b.len() >= 24 => {
            for (key, at) in [
                ("selection_count", 8),
                ("page_row_count", 10),
                ("page_column_count", 12),
                ("page_layout_flags", 14),
                ("view_flags", 16),
            ] {
                metadata_field(&mut fields, key, read_u16(b, at)?, budget)?;
            }
            let mut at = 24;
            for (key, count_at) in [("error_caption", 2), ("null_caption", 4), ("tag", 6)] {
                let count = read_u16(b, count_at)?;
                // Treat a count/payload mismatch as unknown auxiliary text.
                // Bounds are checked before decoding so budget failures still
                // propagate rather than being hidden as missing metadata.
                if count != 0xffff {
                    let width = if matches!(dialect, Dialect::Biff5(_)) {
                        1
                    } else if matches!(dialect, Dialect::Cell8)
                        || b.get(at).is_some_and(|x| x & 1 != 0)
                    {
                        2
                    } else {
                        1
                    };
                    let flag = usize::from(!matches!(dialect, Dialect::Biff5(_)));
                    if at.saturating_add(flag + usize::from(count) * width) > b.len() {
                        break;
                    }
                }
                match no_count_string(b, &mut at, count, dialect, budget) {
                    Ok(Some(value)) => metadata_field(&mut fields, key, value, budget)?,
                    Ok(None) => {}
                    Err(PackageError::MalformedPackage(_)) => break,
                    Err(error) => return Err(error),
                }
            }
        }
        // The older rule/filter binary headers differ in Cell8 (extra 16-bit
        // field indices). Restrict these bitfields to documented BIFF8.
        0x00f0 if matches!(dialect, Dialect::Biff8) && b.len() >= 8 => {
            metadata_field(&mut fields, "axis_position", b[0], budget)?;
            metadata_field(&mut fields, "field_selector", b[1], budget)?;
            metadata_field(&mut fields, "flags", read_u16(b, 2)?, budget)?;
            metadata_field(&mut fields, "filter_count", read_u16(b, 6)?, budget)?;
        }
        0x00f2 if matches!(dialect, Dialect::Biff8) && b.len() == 8 => {
            metadata_field(&mut fields, "axis_flags", read_u16(b, 0)? & 15, budget)?;
            metadata_field(
                &mut fields,
                "axis_position",
                (read_u16(b, 0)? as i16) >> 6,
                budget,
            )?;
            let selector = read_u16(b, 2)?;
            metadata_field(
                &mut fields,
                "field_selector",
                ((selector << 6) as i16) >> 6,
                budget,
            )?;
            metadata_field(&mut fields, "flags", selector, budget)?;
            metadata_field(&mut fields, "subtotal_flags", read_u16(b, 4)?, budget)?;
            metadata_field(&mut fields, "item_count", read_u16(b, 6)?, budget)?;
        }
        0x00f5 if matches!(dialect, Dialect::Biff8) && b.len().is_multiple_of(2) => {
            for (index, item) in b.as_chunks::<2>().0.iter().enumerate() {
                metadata_field(
                    &mut fields,
                    &format!("item_index.{index}"),
                    read_u16(item, 0)?,
                    budget,
                )?;
            }
        }
        0x00f7 if matches!(dialect, Dialect::Biff8) && b.len() == 26 => {
            metadata_field(&mut fields, "active_pane", b[2], budget)?;
            for (key, at) in [
                ("axis_flags", 4),
                ("axis_position", 6),
                ("first_selected_line", 8),
                ("active_line", 10),
                ("minimum_line", 12),
                ("maximum_line", 14),
                ("clicked_row", 16),
                ("clicked_column", 18),
                ("previous_clicked_row", 20),
                ("previous_clicked_column", 22),
                ("selection_flags", 24),
            ] {
                metadata_field(&mut fields, key, read_u16(b, at)?, budget)?;
            }
        }
        0x0810
            if matches!(dialect, Dialect::Biff8) && b.len() >= 16 && read_u16(b, 0)? == 0x0810 =>
        {
            metadata_field(&mut fields, "future_record_flags", read_u16(b, 2)?, budget)?;
            metadata_field(&mut fields, "view_flags", read_u32(b, 8)?, budget)?;
            let mut at = 14;
            match string(b, &mut at, dialect, budget) {
                Ok(Some(caption)) => {
                    metadata_field(&mut fields, "grand_total_caption", caption, budget)?
                }
                Ok(None) | Err(PackageError::MalformedPackage(_)) => {}
                Err(error) => return Err(error),
            }
        }
        _ => return Ok(None),
    }
    budget.metadata_item()?;
    Ok(Some(BinaryPivotRecordMetadata {
        record_offset: record.offset as u64,
        record_id: record.id,
        field_index,
        fields,
    }))
}

fn layout_lines(
    record: Record<'_>,
    dialect: Dialect,
    table: &mut BinaryPivotTable,
    column: bool,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    let field_count = usize::from(if column {
        table.declared_column_field_count
    } else {
        table.declared_row_field_count
    });
    let index_width = if matches!(dialect, Dialect::Cell8) {
        4
    } else {
        2
    };
    let width = 8 + field_count * index_width;
    // SXLIItem.isxviMac is the displayed count; the physical array always has
    // the axis's field count entries, including undefined grand-total entries.
    if !record.data.len().is_multiple_of(width) {
        return Ok(());
    }
    for (index, b) in record.data.chunks_exact(width).enumerate() {
        budget.metadata_item()?;
        budget.text(if column { "column" } else { "row" })?;
        let mut indices = Vec::new();
        for item in b[8..].chunks_exact(index_width) {
            budget.metadata_item()?;
            indices.push(if index_width == 4 {
                read_u32(item, 0)? as i32
            } else {
                i32::from(read_u16(item, 0)? as i16)
            });
        }
        table.layout_lines.push(BinaryPivotLine {
            axis: if column { "column" } else { "row" }.to_owned(),
            record_offset: record.offset as u64,
            item_offset: u32::try_from(index * width)
                .map_err(|_| malformed("pivot line offset overflow"))?,
            repeated_count: read_u16(b, 0)? as i16,
            item_type: read_u16(b, 2)? & 0x7fff,
            displayed_item_count: read_u16(b, 4)? as i16,
            flags: read_u16(b, 6)?,
            item_indices: indices,
        });
    }
    Ok(())
}

fn extract_sheet_dialect(
    records: &[Record<'_>],
    stream: &[u8],
    name: &str,
    dialect: Dialect,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    let mut current: Option<usize> = None;
    let mut nested = 0usize;
    let mut axis_collection = 0;
    let mut line_collection = 0;
    let mut continued_through = 0;
    for (record_index, &record) in records.iter().enumerate() {
        budget.time()?;
        if record_index < continued_through {
            continue;
        }
        if record.id == 0x0809 {
            nested += 1;
            continue;
        }
        if record.id == 0x000a && nested > 0 {
            nested -= 1;
            continue;
        }
        if nested > 0 {
            continue;
        }
        if record.id == 0x00b0 {
            sheet
                .binary_pivot_tables
                .push(view(record, stream, name, dialect, budget)?);
            current = Some(sheet.binary_pivot_tables.len() - 1);
            axis_collection = 0;
            line_collection = 0;
            continue;
        }
        let Some(table_index) = current else {
            continue;
        };
        let table = &mut sheet.binary_pivot_tables[table_index];
        let b = record.data;
        match record.id {
            0x00b1 => {
                let cell8 = matches!(dialect, Dialect::Cell8);
                let mut at = if cell8 { 10 } else { 8 };
                let field_name = string(b, &mut at, dialect, budget)?;
                table.fields.push(BinaryPivotField {
                    index: u32::try_from(table.fields.len())
                        .map_err(|_| malformed("pivot field index overflow"))?,
                    name: field_name,
                    axis_flags: read_u16(b, 0)?,
                    subtotal_count: read_u16(b, 2)?,
                    subtotal_flags: read_u16(b, 4)?,
                    declared_item_count: if cell8 {
                        read_u32(b, 6)?
                    } else {
                        u32::from(read_u16(b, 6)?)
                    },
                    items: Vec::new(),
                    source: evidence(record, stream, name, budget)?,
                });
            }
            0x00b2 => {
                let field = table
                    .fields
                    .last_mut()
                    .ok_or_else(|| malformed("SXVI without Sxvd"))?;
                let cell8 = matches!(dialect, Dialect::Cell8);
                let mut at = if cell8 { 8 } else { 6 };
                let item_name = string(b, &mut at, dialect, budget)?;
                field.items.push(BinaryPivotItem {
                    item_type: read_u16(b, 0)? as i16,
                    flags: read_u16(b, 2)?,
                    cache_index: if cell8 {
                        read_u32(b, 4)? as i32
                    } else {
                        i32::from(read_u16(b, 4)? as i16)
                    },
                    name: item_name,
                    source: evidence(record, stream, name, budget)?,
                });
            }
            0x00b4 => {
                if b.len() % 2 != 0 {
                    return Err(malformed("odd SxIvd length"));
                }
                let target = if table.declared_row_field_count > 0 && axis_collection == 0 {
                    &mut table.row_fields
                } else {
                    &mut table.column_fields
                };
                for value in b.as_chunks::<2>().0 {
                    budget.metadata_item()?;
                    target.push(i16::from_le_bytes([value[0], value[1]]));
                }
                axis_collection += 1;
                table
                    .other_records
                    .push(evidence(record, stream, name, budget)?);
            }
            0x00b6 => {
                let cell8 = matches!(dialect, Dialect::Cell8);
                let width = if cell8 { 8 } else { 6 };
                if b.len() % width != 0 {
                    return Err(malformed("invalid SXPI length"));
                }
                for value in b.chunks_exact(width) {
                    budget.metadata_item()?;
                    table.page_fields.push(BinaryPivotPageField {
                        field_index: read_u16(value, 0)?,
                        selected_item: if cell8 {
                            read_u32(value, 2)?
                        } else {
                            u32::from(read_u16(value, 2)?)
                        },
                        object_id: read_u16(value, if cell8 { 6 } else { 4 })?,
                    });
                }
                table
                    .other_records
                    .push(evidence(record, stream, name, budget)?);
            }
            0x00c5 => {
                let mut at = 12;
                let data_name = string(b, &mut at, dialect, budget)?;
                table.data_fields.push(BinaryPivotDataField {
                    field_index: read_u16(b, 0)?,
                    aggregation: read_u16(b, 2)?,
                    display_calculation: read_u16(b, 4)?,
                    base_field: read_u16(b, 6)?,
                    base_item: read_u16(b, 8)?,
                    number_format_id: read_u16(b, 10)?,
                    name: data_name,
                    source: evidence(record, stream, name, budget)?,
                });
            }
            0x00b5 => {
                let continued = records[record_index + 1..]
                    .iter()
                    .take_while(|r| r.id == 0x003c)
                    .count();
                if continued == 0 {
                    layout_lines(record, dialect, table, line_collection > 0, budget)?;
                } else {
                    let mut joined = record.data.to_vec();
                    for next in &records[record_index + 1..=record_index + continued] {
                        budget.time()?;
                        joined.extend_from_slice(next.data);
                    }
                    layout_lines(
                        Record {
                            data: &joined,
                            ..record
                        },
                        dialect,
                        table,
                        line_collection > 0,
                        budget,
                    )?;
                    continued_through = record_index + continued + 1;
                }
                line_collection += 1;
                table
                    .other_records
                    .push(evidence(record, stream, name, budget)?);
                for &next in &records[record_index + 1..record_index + continued + 1] {
                    table
                        .other_records
                        .push(evidence(next, stream, name, budget)?);
                }
            }
            0x00f0..=0x00fb | 0x0100 | 0x080c..=0x0810 | 0x0864 => {
                let field_index = if record.id == 0x0100 {
                    table.fields.last().map(|f| f.index)
                } else {
                    None
                };
                if let Some(metadata) = record_metadata(record, dialect, field_index, budget)? {
                    table.record_metadata.push(metadata);
                }
                table
                    .other_records
                    .push(evidence(record, stream, name, budget)?);
            }
            _ => {}
        }
    }
    Ok(())
}

pub(super) fn extract_globals(
    records: &[Record<'_>],
    stream: &[u8],
    name: &str,
    cell8: bool,
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
    pivot_streams: Option<&BTreeMap<String, Vec<u8>>>,
) -> Result<(), PackageError> {
    extract_globals_dialect(
        records,
        stream,
        name,
        if cell8 {
            Dialect::Cell8
        } else {
            Dialect::Biff8
        },
        workbook,
        budget,
        pivot_streams,
    )
}

pub(super) fn extract_older_globals(
    records: &[Record<'_>],
    stream: &[u8],
    name: &str,
    codepage: older::CodePage,
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
    pivot_streams: Option<&BTreeMap<String, Vec<u8>>>,
) -> Result<(), PackageError> {
    extract_globals_dialect(
        records,
        stream,
        name,
        Dialect::Biff5(codepage),
        workbook,
        budget,
        pivot_streams,
    )
}

fn extract_globals_dialect(
    records: &[Record<'_>],
    stream: &[u8],
    name: &str,
    dialect: Dialect,
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
    pivot_streams: Option<&BTreeMap<String, Vec<u8>>>,
) -> Result<(), PackageError> {
    let mut current: Option<usize> = None;
    for &record in records {
        budget.time()?;
        if record.id == 0x00d5 {
            exact(record.data, 2, "SXStreamID")?;
            let stream_id = read_u16(record.data, 0)?;
            let storage = match dialect {
                Dialect::Biff8 | Dialect::Cell8 => "_SX_DB_CUR",
                Dialect::Biff5(_) => "_SX_DB",
            };
            let wanted = format!("{storage}/{stream_id:04X}");
            let mut data = None;
            let mut opaque_data = None;
            if let Some((path, bytes)) = pivot_streams.and_then(|streams| {
                streams
                    .iter()
                    .find(|(path, _)| path.eq_ignore_ascii_case(&wanted))
            }) {
                let parsed = if read_u16(bytes, 0).ok() == Some(0x00c6)
                    && read_u16(bytes, 8).ok() == Some(stream_id)
                {
                    cache_data_dialect(bytes, path, dialect, budget)
                } else {
                    Err(malformed(
                        "unrecognized or encrypted PivotCache stream header/idstm",
                    ))
                };
                match parsed {
                    Ok(parsed) => data = Some(parsed),
                    Err(error @ PackageError::Limit(_)) => return Err(error),
                    Err(error) => {
                        budget.metadata_item()?;
                        let reason = error.to_string();
                        let sha256 = hex::encode(Sha256::digest(bytes));
                        budget.text(path)?;
                        budget.text(&reason)?;
                        budget.text(&sha256)?;
                        let count = bytes
                            .len()
                            .min(65_536)
                            .min((budget.limits.max_string_bytes / 2) as usize)
                            .min(
                                (budget
                                    .limits
                                    .max_decoded_text_bytes
                                    .saturating_sub(budget.text_bytes)
                                    / 2) as usize,
                            );
                        opaque_data = Some(BinaryPivotOpaqueData {
                            stream: path.clone(),
                            size_bytes: bytes.len() as u64,
                            sha256,
                            retained_prefix_hex: budget.hex(&bytes[..count])?,
                            truncated: count < bytes.len(),
                            reason,
                        });
                    }
                }
            }
            workbook.binary_pivot_caches.push(BinaryPivotCache {
                index: u32::try_from(workbook.binary_pivot_caches.len())
                    .map_err(|_| malformed("pivot cache index overflow"))?,
                stream_id,
                source_type: None,
                source_reference: None,
                source: evidence(record, stream, name, budget)?,
                definition_records: Vec::new(),
                record_metadata: Vec::new(),
                data,
                opaque_data,
            });
            current = Some(workbook.binary_pivot_caches.len() - 1);
            continue;
        }
        let Some(index) = current else {
            continue;
        };
        let cache = &mut workbook.binary_pivot_caches[index];
        match record.id {
            0x00e3 => {
                cache.source_type = Some(read_u16(record.data, 0)?);
                cache
                    .definition_records
                    .push(evidence(record, stream, name, budget)?);
            }
            0x0051 => {
                let b = record.data;
                // Cell8 SX source ranges store 4,4,2,2-byte bounds before
                // the stored count/flag/UTF-16 path; BIFF uses 2,2,1,1.
                let (first_row, last_row, first_col, last_col, mut at) =
                    if matches!(dialect, Dialect::Cell8) {
                        (
                            read_u32(b, 0)?,
                            read_u32(b, 4)?,
                            u32::from(read_u16(b, 8)?),
                            u32::from(read_u16(b, 10)?),
                            12,
                        )
                    } else {
                        (
                            u32::from(read_u16(b, 0)?),
                            u32::from(read_u16(b, 2)?),
                            u32::from(*b.get(4).ok_or_else(|| malformed("short DConRef"))?),
                            u32::from(*b.get(5).ok_or_else(|| malformed("short DConRef"))?),
                            6,
                        )
                    };
                let first = CellAddress::from_zero_based(first_row, first_col)
                    .map_err(|_| malformed("invalid DConRef start"))?;
                let last = CellAddress::from_zero_based(last_row, last_col)
                    .map_err(|_| malformed("invalid DConRef end"))?;
                let encoded_path = match dialect {
                    Dialect::Biff8 | Dialect::Cell8 => {
                        string(b, &mut at, dialect, budget)?.unwrap_or_default()
                    }
                    Dialect::Biff5(codepage) => {
                        let count = u16::from(
                            *b.get(at)
                                .ok_or_else(|| malformed("short BIFF5 DConRef byte count"))?,
                        );
                        at += 1;
                        no_count_string(b, &mut at, count, Dialect::Biff5(codepage), budget)?
                            .unwrap_or_default()
                    }
                };
                cache.source_reference = Some(BinaryPivotSource {
                    range: CellRange::new(first, last)
                        .map_err(|_| malformed("reversed DConRef"))?,
                    encoded_path,
                    source: evidence(record, stream, name, budget)?,
                });
            }
            0x0050 | 0x0052 | 0x00cd | 0x00d0..=0x00d2 | 0x00dc | 0x0864 => {
                if let Some(metadata) = record_metadata(record, dialect, None, budget)? {
                    cache.record_metadata.push(metadata);
                }
                cache
                    .definition_records
                    .push(evidence(record, stream, name, budget)?);
            }
            _ => {}
        }
    }
    if !workbook.binary_pivot_caches.is_empty()
        || workbook
            .sheets
            .iter()
            .any(|s| !s.binary_pivot_tables.is_empty())
    {
        let incomplete = workbook.binary_pivot_caches.iter().any(|cache| {
            cache.data.is_none()
                || cache.opaque_data.is_some()
                || cache.data.as_ref().is_some_and(|data| !data.rows_decoded)
        }) || workbook
            .sheets
            .iter()
            .flat_map(|sheet| &sheet.binary_pivot_tables)
            .any(|table| {
                usize::from(table.cache_index) >= workbook.binary_pivot_caches.len()
                    || table.fields.len() != usize::from(table.declared_field_count)
                    || table.fields.iter().any(|field| {
                        field.items.len() as u64 != u64::from(field.declared_item_count)
                    })
                    || table.row_fields.len() != usize::from(table.declared_row_field_count)
                    || table.column_fields.len() != usize::from(table.declared_column_field_count)
                    || table.page_fields.len() != usize::from(table.declared_page_field_count)
                    || table.data_fields.len() != usize::from(table.declared_data_field_count)
            });
        let mut coverage = FeatureCoverage::new(
            "pivot_structures",
            if incomplete {
                CoverageStatus::PresentButUnsupported
            } else {
                CoverageStatus::Extracted
            },
        );
        budget.text(name)?;
        coverage.parts.push(name.to_owned());
        for sheet in &workbook.sheets {
            if !sheet.binary_pivot_tables.is_empty() {
                budget.text(&sheet.id)?;
                coverage.sheet_ids.push(sheet.id.clone());
            }
        }
        let detail = "BIFF5/7, BIFF8 and verified Cell8 stored pivot views, fields/items/axes/data/page fields and SXDB/SXFDB/SXDBB cache rows are extracted with exact record bytes. Verified group-label/source-dictionary/range-boundary slices, discrete grouping maps, SXLI layout entries, view/field options, SQL field types, stored refresh metadata and SXAddl class/subtype selectors are exposed. Missing cache streams remain unavailable; unknown layouts retain opaque or exact raw evidence. No group calculation, aggregate calculation, refresh, filtering, OLAP query or rendering is performed. Cell8 widened layout/discrete indices and native text/count widths follow verified Cell8 record layouts.";
        budget.text(detail)?;
        coverage.detail = Some(detail.to_owned());
        workbook.coverage.push(coverage);
    }
    Ok(())
}

fn scalar(id: u16) -> bool {
    matches!(id, 0x00c9..=0x00cf)
}

fn cache_value(
    records: &[Record<'_>],
    cursor: &mut usize,
    stream: &[u8],
    name: &str,
    dialect: Dialect,
    budget: &mut Budget<'_>,
) -> Result<BinaryPivotValue, PackageError> {
    let record = records[*cursor];
    let b = record.data;
    let mut continuations = Vec::new();
    let mut date_components = None;
    let value = match record.id {
        0x00c9 => {
            exact(b, 8, "SXNum")?;
            let number = read_f64(b, 0)?;
            number.is_finite().then_some(CellValue::Number(number))
        }
        0x00ca => {
            exact(b, 2, "SxBool")?;
            match read_u16(b, 0)? {
                0 => Some(CellValue::Boolean(false)),
                1 => Some(CellValue::Boolean(true)),
                _ => None,
            }
        }
        0x00cb => {
            exact(b, 2, "SxErr")?;
            let text = match read_u16(b, 0)? {
                0 => Some("#NULL!"),
                7 => Some("#DIV/0!"),
                15 => Some("#VALUE!"),
                23 => Some("#REF!"),
                29 => Some("#NAME?"),
                36 => Some("#NUM!"),
                42 => Some("#N/A"),
                _ => None,
            };
            text.map(|text| {
                budget.text(text)?;
                Ok::<_, PackageError>(CellValue::Error(text.to_owned()))
            })
            .transpose()?
        }
        0x00cc => {
            exact(b, 2, "SXInt")?;
            Some(CellValue::Number((read_u16(b, 0)? as i16).into()))
        }
        0x00cd => {
            let mut parts = vec![b];
            while records.get(*cursor + 1).is_some_and(|r| r.id == 0x003c) {
                *cursor += 1;
                let continuation = records[*cursor];
                parts.push(continuation.data);
                continuations.push(evidence(continuation, stream, name, budget)?);
            }
            let mut chunks = strings::Chunks::new(parts);
            let text = match dialect {
                Dialect::Biff8 => chunks.string(false, false, false, budget)?,
                Dialect::Cell8 => chunks.string(true, false, false, budget)?,
                Dialect::Biff5(codepage) => {
                    let count = usize::from(chunks.word()?);
                    budget.string_bound(count)?;
                    codepage.decode(&chunks.take(count)?, budget)?
                }
            };
            Some(CellValue::String(text))
        }
        0x00ce => {
            exact(b, 8, "SXDtr")?;
            date_components = Some(BinaryPivotDate {
                year: read_u16(b, 0)?,
                month: read_u16(b, 2)?,
                day: b[4],
                hour: b[5],
                minute: b[6],
                second: b[7],
            });
            None
        }
        0x00cf => {
            exact(b, 0, "SxNil")?;
            Some(CellValue::Blank)
        }
        _ => None,
    };
    *cursor += 1;
    Ok(BinaryPivotValue {
        value,
        date_components,
        source: evidence(record, stream, name, budget)?,
        continuation_records: continuations,
    })
}

#[cfg(test)]
fn cache_data(
    stream: &[u8],
    name: &str,
    budget: &mut Budget<'_>,
) -> Result<BinaryPivotCacheData, PackageError> {
    cache_data_dialect(stream, name, Dialect::Biff8, budget)
}

fn cache_data_dialect(
    stream: &[u8],
    name: &str,
    dialect: Dialect,
    budget: &mut Budget<'_>,
) -> Result<BinaryPivotCacheData, PackageError> {
    let records = record::frame(
        stream,
        matches!(dialect, Dialect::Cell8),
        budget.limits,
        budget.started,
    )?;
    let eof = records
        .iter()
        .position(|record| record.id == 0x000a)
        .ok_or_else(|| malformed("PivotCache stream has no EOF"))?;
    if eof + 1 != records.len() || !records[eof].data.is_empty() {
        return Err(malformed(
            "records or nonempty payload after PivotCache EOF",
        ));
    }
    let header = *records
        .first()
        .ok_or_else(|| malformed("empty PivotCache stream"))?;
    if header.id != 0x00c6 {
        return Err(malformed("PivotCache stream does not start with SXDB"));
    }
    let b = header.data;
    let mut at = 18;
    let refreshed_by = string(b, &mut at, dialect, budget)?;
    let mut output = BinaryPivotCacheData {
        stream: name.to_owned(),
        declared_record_count: read_u32(b, 0)?,
        source_field_count: read_u16(b, 10)?,
        total_field_count: read_u16(b, 12)?,
        used_record_count: read_u16(b, 14)?,
        source_type: read_u16(b, 16)?,
        flags: read_u16(b, 6)?,
        refreshed_by,
        fields: Vec::new(),
        rows: Vec::new(),
        rows_decoded: true,
        record_metadata: Vec::new(),
        source: evidence(header, stream, name, budget)?,
        other_records: Vec::new(),
    };
    budget.text(name)?;
    let mut cursor = 1;
    // Scalar groups before the data section stay attached to their physical
    // SXFDB field. Grouping boundary values remain explicit stored scalars.
    while cursor < records.len() && output.fields.len() < usize::from(output.total_field_count) {
        let record = records[cursor];
        if record.id != 0x00c7 {
            if let Some(metadata) = record_metadata(record, dialect, None, budget)? {
                output.record_metadata.push(metadata);
            }
            output
                .other_records
                .push(evidence(record, stream, name, budget)?);
            cursor += 1;
            continue;
        }
        let b = record.data;
        // Cell8 SXFDB stores 2,2,2,2,4,4,4-byte fields before
        // the name. Unique count remains u16; the final three counts widen.
        let cell8 = matches!(dialect, Dialect::Cell8);
        let mut at = if cell8 { 20 } else { 14 };
        let field_name = string(b, &mut at, dialect, budget)?.unwrap_or_default();
        let mut field = BinaryPivotCacheField {
            index: output.fields.len() as u32,
            name: field_name,
            flags: read_u16(b, 0)?,
            parent_field: read_u16(b, 2)?,
            base_field: read_u16(b, 4)?,
            declared_unique_item_count: read_u16(b, 6)?,
            declared_shared_item_count: if cell8 {
                read_u32(b, 16)?
            } else {
                u32::from(read_u16(b, 12)?)
            },
            declared_group_item_count: if cell8 {
                read_u32(b, 8)?
            } else {
                u32::from(read_u16(b, 8)?)
            },
            declared_base_item_count: if cell8 {
                read_u32(b, 12)?
            } else {
                u32::from(read_u16(b, 10)?)
            },
            items: Vec::new(),
            shared_item_range: None,
            group_item_range: None,
            range_group: None,
            discrete_group_maps: Vec::new(),
            record_metadata: Vec::new(),
            source: evidence(record, stream, name, budget)?,
            other_records: Vec::new(),
        };
        cursor += 1;
        let last = output.fields.len() + 1 == usize::from(output.total_field_count);
        let minimum = u64::from(field.declared_shared_item_count)
            .saturating_add(u64::from(field.declared_group_item_count))
            .saturating_add(if field.flags & 0x10 != 0 { 3 } else { 0 });
        let mut range_markers = Vec::new();
        while cursor < records.len() {
            let record = records[cursor];
            if matches!(record.id, 0x00c7 | 0x00c8 | 0x000a) {
                break;
            }
            // A final source field with inline values has no dictionary. Its
            // first scalar is already a cache row, after optional metadata.
            if last
                && field.items.len() as u64 >= minimum
                && scalar(record.id)
                && field.flags & 0x10 == 0
            {
                break;
            }
            if scalar(record.id) {
                field.items.push(cache_value(
                    &records,
                    &mut cursor,
                    stream,
                    name,
                    dialect,
                    budget,
                )?);
            } else {
                if record.id == 0x00d8 && record.data.len() == 2 {
                    budget.metadata_item()?;
                    range_markers.push((
                        record.offset as u64,
                        read_u16(record.data, 0)?,
                        field.items.len(),
                    ));
                }
                if let Some(metadata) = record_metadata(record, dialect, Some(field.index), budget)?
                {
                    field.record_metadata.push(metadata);
                }
                field
                    .other_records
                    .push(evidence(record, stream, name, budget)?);
                cursor += 1;
                if record.id == 0x00d9 {
                    let mut map = BinaryPivotDiscreteMap {
                        record_offset: record.offset as u64,
                        continuation_offsets: Vec::new(),
                        item_indices: Vec::new(),
                    };
                    let width = if cell8 { 4 } else { 2 };
                    let mut bytes = [0u8; 4];
                    let mut filled = 0;
                    let mut payload = record.data;
                    loop {
                        for &value in payload {
                            bytes[filled] = value;
                            filled += 1;
                            if filled == width {
                                budget.metadata_item()?;
                                map.item_indices.push(u32::from_le_bytes(bytes));
                                bytes = [0; 4];
                                filled = 0;
                            }
                        }
                        if !records.get(cursor).is_some_and(|r| r.id == 0x003c) {
                            break;
                        }
                        let continued = records[cursor];
                        budget.metadata_item()?;
                        map.continuation_offsets.push(continued.offset as u64);
                        field
                            .other_records
                            .push(evidence(continued, stream, name, budget)?);
                        payload = continued.data;
                        cursor += 1;
                    }
                    // Odd vectors are unknown layouts, retained exactly above.
                    if filled == 0 {
                        budget.metadata_item()?;
                        field.discrete_group_maps.push(map);
                    }
                }
            }
        }
        let group_count = field.declared_group_item_count;
        let shared_count = field.declared_shared_item_count;
        let item_count = field.items.len() as u64;
        let mut shared_start = u64::from(group_count);
        let mut known = field.flags & 0x8000 == 0;
        if field.flags & 0x10 != 0 {
            known &= range_markers.len() == 1;
            if let Some(&(record_offset, flags, start)) = range_markers.first() {
                let start = start as u64;
                let end = start.saturating_add(3);
                known &= start == u64::from(group_count) && end <= item_count;
                if start == u64::from(group_count) && end <= item_count && range_markers.len() == 1
                {
                    budget.metadata_item()?;
                    field.range_group = Some(BinaryPivotRangeGroup {
                        record_offset,
                        flags,
                        group_by: ((flags >> 2) & 7) as u8,
                        boundary_items: BinaryPivotItemRange {
                            start: group_count,
                            count: 3,
                        },
                    });
                }
            }
            shared_start = shared_start.saturating_add(3);
        } else {
            known &= range_markers.is_empty();
        }
        if known && shared_start.saturating_add(u64::from(shared_count)) == item_count {
            if group_count > 0 {
                budget.metadata_item()?;
                field.group_item_range = Some(BinaryPivotItemRange {
                    start: 0,
                    count: group_count,
                });
            }
            if field.flags & 1 != 0 {
                budget.metadata_item()?;
                field.shared_item_range = Some(BinaryPivotItemRange {
                    start: u32::try_from(shared_start)
                        .map_err(|_| malformed("pivot dictionary offset overflow"))?,
                    count: shared_count,
                });
            }
        }
        output.fields.push(field);
    }
    let source_count = usize::from(output.source_field_count);
    if output.fields.len() < source_count
        || output.flags & 1 == 0
        || output.fields.iter().take(source_count).any(|field| {
            field.flags & 0x8000 != 0 || (field.flags & 1 != 0 && field.shared_item_range.is_none())
        })
    {
        output.rows_decoded = false;
    }
    while cursor < records.len() {
        let record = records[cursor];
        if record.id == 0x000a {
            output
                .other_records
                .push(evidence(record, stream, name, budget)?);
            cursor += 1;
            continue;
        }
        if !output.rows_decoded || (!scalar(record.id) && record.id != 0x00c8) {
            output
                .other_records
                .push(evidence(record, stream, name, budget)?);
            cursor += 1;
            continue;
        }
        budget.metadata_item()?;
        let mut row = BinaryPivotCacheRow {
            shared_indices: Vec::new(),
            inline_values: Vec::new(),
            source: None,
        };
        let all_atoms = output
            .fields
            .iter()
            .take(source_count)
            .any(|field| field.flags & 1 != 0);
        if all_atoms {
            if record.id != 0x00c8 {
                output.rows_decoded = false;
                continue;
            }
            row.source = Some(evidence(record, stream, name, budget)?);
            let mut offset = 0;
            for field in output
                .fields
                .iter()
                .take(source_count)
                .filter(|field| field.flags & 1 != 0)
            {
                budget.metadata_item()?;
                let wide = field.flags & 0x0200 != 0;
                let item_index = if wide {
                    read_u16(record.data, offset)?
                } else {
                    u16::from(
                        *record
                            .data
                            .get(offset)
                            .ok_or_else(|| malformed("short SXDBB index vector"))?,
                    )
                };
                offset += if wide { 2 } else { 1 };
                row.shared_indices.push(BinaryPivotIndex {
                    field_index: field.index,
                    item_index,
                });
                if field
                    .shared_item_range
                    .as_ref()
                    .is_some_and(|range| u32::from(item_index) >= range.count)
                {
                    output.rows_decoded = false;
                }
            }
            if offset != record.data.len() {
                return Err(malformed("trailing SXDBB bytes"));
            }
            cursor += 1;
        }
        for field in output
            .fields
            .iter()
            .take(source_count)
            .filter(|field| field.flags & 1 == 0)
        {
            if !records.get(cursor).is_some_and(|record| scalar(record.id)) {
                output.rows_decoded = false;
                break;
            }
            row.inline_values.push(BinaryPivotInlineValue {
                field_index: field.index,
                value: cache_value(&records, &mut cursor, stream, name, dialect, budget)?,
            });
        }
        output.rows.push(row);
        if source_count == 0 {
            output.rows_decoded = false;
        }
    }
    if output.rows.len() as u64 != u64::from(output.declared_record_count)
        || output.fields.len() != usize::from(output.total_field_count)
    {
        output.rows_decoded = false;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push(stream: &mut Vec<u8>, id: u16, data: &[u8]) {
        stream.extend_from_slice(&id.to_le_bytes());
        stream.extend_from_slice(&(data.len() as u16).to_le_bytes());
        stream.extend_from_slice(data);
    }

    fn words(values: &[u16]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    fn text(value: &str) -> Vec<u8> {
        let mut result = (value.len() as u16).to_le_bytes().to_vec();
        result.push(0);
        result.extend_from_slice(value.as_bytes());
        result
    }

    fn budget(limits: &Limits) -> Budget<'_> {
        Budget {
            limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        }
    }

    fn cache_stream() -> Vec<u8> {
        let mut stream = Vec::new();
        let mut header = u32::MAX.to_le_bytes().to_vec();
        header.extend(words(&[1, 33, 0, 2, 2, 1, 1, 0xffff]));
        push(&mut stream, 0x00c6, &header);
        let mut field = words(&[1, 0xffff, 0xffff, 1, 0, 0, 1]);
        field.extend(text("Category"));
        push(&mut stream, 0x00c7, &field);
        push(&mut stream, 0x00cd, &text("Alpha"));
        let mut field = words(&[0, 0xffff, 0xffff, 1, 0, 0, 0]);
        field.extend(text("Amount"));
        push(&mut stream, 0x00c7, &field);
        push(&mut stream, 0x00c8, &[0]);
        push(&mut stream, 0x00c9, &7.5f64.to_le_bytes());
        push(&mut stream, 0x000a, &[]);
        stream
    }

    #[test]
    fn native_cache_keeps_dictionary_indices_inline_values_and_real_counts() {
        let limits = Limits::default();
        let stream = cache_stream();
        let data = cache_data(&stream, "_SX_DB_CUR/0001", &mut budget(&limits)).unwrap();
        assert_eq!(data.declared_record_count, u32::MAX);
        assert_eq!(data.fields.len(), 2);
        assert_eq!(
            data.fields[0].items[0].value,
            Some(CellValue::String("Alpha".into()))
        );
        assert!(data.fields[1].items.is_empty());
        assert!(!data.rows_decoded); // stale declared count remains explicit
        assert_eq!(data.rows.len(), 1);
        assert_eq!(data.rows[0].shared_indices[0].field_index, 0);
        assert_eq!(data.rows[0].shared_indices[0].item_index, 0);
        assert_eq!(data.rows[0].inline_values[0].field_index, 1);
        assert_eq!(
            data.rows[0].inline_values[0].value.value,
            Some(CellValue::Number(7.5))
        );
        let evidence = &data.rows[0].inline_values[0].value.source;
        assert_eq!(
            hex::decode(&evidence.raw_hex).unwrap(),
            stream[evidence.offset as usize..evidence.offset as usize + 12]
        );
        let limits = Limits {
            max_metadata_items: 3,
            ..limits
        };
        assert!(
            cache_data(&stream, "_SX_DB_CUR/0001", &mut budget(&limits))
                .unwrap_err()
                .to_string()
                .contains("metadata items")
        );
    }

    #[test]
    fn native_view_keeps_absolute_locations_fields_items_and_signed_axes() {
        let mut stream = Vec::new();
        let mut header = words(&[
            2, 8, 3, 5, 4, 5, 4, 0, 0, 1, 0xffff, 2, 1, 1, 0, 1, 5, 1, 3, 0, 4, 6,
        ]);
        header.push(0);
        header.extend(b"Pivt");
        header.push(0);
        header.extend(b"Values");
        push(&mut stream, 0x00b0, &header);
        push(&mut stream, 0x00b1, &words(&[1, 1, 1, 1, 0xffff]));
        push(&mut stream, 0x00b2, &words(&[0, 1, 0, 0xffff]));
        push(&mut stream, 0x00b1, &words(&[8, 0, 0, 0, 0xffff]));
        push(&mut stream, 0x00b4, &words(&[0]));
        push(&mut stream, 0x00b4, &words(&[0xfffe]));
        let mut data = words(&[1, 2, 0, 0, 0, 2]);
        data.extend(text("Mean"));
        push(&mut stream, 0x00c5, &data);
        let line = words(&[0, 13, 1, 0x0800, 0x7fff]);
        push(&mut stream, 0x00b5, &line[..3]);
        push(&mut stream, 0x003c, &line[3..]);
        push(&mut stream, 0x00b5, &words(&[0, 0, 1, 0, 0]));
        let limits = Limits::default();
        let records = record::frame(&stream, false, &limits, Instant::now()).unwrap();
        let mut sheet = Sheet::new("sheet1", "Sheet", 0, "Workbook");
        extract_sheet(
            &records,
            &stream,
            "Workbook",
            false,
            &mut sheet,
            &mut budget(&limits),
        )
        .unwrap();
        let table = &sheet.binary_pivot_tables[0];
        assert_eq!(table.name.as_deref(), Some("Pivt"));
        assert_eq!(table.body, "D3:F9".parse().unwrap());
        assert_eq!(table.first_header_row, 4);
        assert_eq!(table.fields[0].items[0].flags, 1);
        assert_eq!(table.column_fields, [-2]);
        assert_eq!(table.data_fields[0].aggregation, 2);
        assert_eq!(table.data_fields[0].name.as_deref(), Some("Mean"));
        assert_eq!(table.layout_lines.len(), 2);
        assert_eq!(table.layout_lines[0].item_indices, [0x7fff]);
        assert_eq!(table.layout_lines[1].axis, "column");
        assert!(table.other_records.iter().any(|r| r.record_id == 0x003c));
    }

    #[test]
    fn unrecognized_auxiliary_cache_remains_opaque_with_hash_and_bounded_bytes() {
        let mut stream = Vec::new();
        push(&mut stream, 0x00d5, &words(&[1]));
        let limits = Limits::default();
        let records = record::frame(&stream, false, &limits, Instant::now()).unwrap();
        let mut workbook = Workbook::new(
            SourceFile {
                sha256: FileHash::parse(&"ab".repeat(32)).unwrap(),
                size_bytes: 6,
                file_name: None,
            },
            DetectedFormat::Biff8Spreadsheet,
            ExtractorInfo {
                name: "test".into(),
                version: "test".into(),
                backend: "test".into(),
                backend_version: "test".into(),
            },
        );
        let cache = vec![13u8; 100_000];
        let streams = BTreeMap::from([("_SX_DB_CUR/0001".to_owned(), cache.clone())]);
        extract_globals(
            &records,
            &stream,
            "Workbook",
            false,
            &mut workbook,
            &mut budget(&limits),
            Some(&streams),
        )
        .unwrap();
        let opaque = workbook.binary_pivot_caches[0]
            .opaque_data
            .as_ref()
            .unwrap();
        assert!(workbook.binary_pivot_caches[0].data.is_none());
        assert_eq!(opaque.sha256, hex::encode(Sha256::digest(&cache)));
        assert_eq!(opaque.retained_prefix_hex.len(), 2 * 65_536);
        assert!(opaque.truncated);
        assert_eq!(
            workbook.coverage[0].status,
            CoverageStatus::PresentButUnsupported
        );
    }

    #[test]
    fn native_cache_eof_and_disabled_saved_data_do_not_create_extra_rows() {
        let limits = Limits::default();
        let mut stream = cache_stream();
        stream.truncate(stream.len() - 4);
        assert!(
            cache_data(&stream, "_SX_DB_CUR/0001", &mut budget(&limits))
                .unwrap_err()
                .to_string()
                .contains("no EOF")
        );
        push(&mut stream, 0x000a, &[]);
        push(&mut stream, 0x00c8, &[0]);
        assert!(
            cache_data(&stream, "_SX_DB_CUR/0001", &mut budget(&limits))
                .unwrap_err()
                .to_string()
                .contains("after PivotCache EOF")
        );
        let mut stream = cache_stream();
        stream[10..12].copy_from_slice(&0u16.to_le_bytes());
        let data = cache_data(&stream, "_SX_DB_CUR/0001", &mut budget(&limits)).unwrap();
        assert!(!data.rows_decoded);
        assert!(data.rows.is_empty());
        assert!(
            data.other_records
                .iter()
                .any(|record| record.record_id == 0x00c8)
        );
        assert!(
            data.other_records
                .iter()
                .any(|record| record.record_id == 0x00c9)
        );
    }

    fn grouped_cache(row_index: u8, omit_boundary: bool) -> Vec<u8> {
        let mut stream = Vec::new();
        let mut header = 1u32.to_le_bytes().to_vec();
        header.extend(words(&[1, 1, 0, 1, 1, 1, 1, 0xffff]));
        push(&mut stream, 0xc6, &header);
        let mut field = words(&[0x31, 0, 0, 2, 2, 0, 2]);
        field.extend(text("Amount"));
        push(&mut stream, 0xc7, &field);
        for label in ["Low", "High"] {
            push(&mut stream, 0xcd, &text(label));
        }
        push(&mut stream, 0xd8, &words(&[3]));
        for number in if omit_boundary {
            vec![0.0, 20.0, 15.0, 5.0]
        } else {
            vec![0.0, 20.0, 10.0, 15.0, 5.0]
        } {
            push(&mut stream, 0xc9, &f64::to_le_bytes(number));
        }
        push(&mut stream, 0xc8, &[row_index]);
        push(&mut stream, 0xa, &[]);
        stream
    }

    #[test]
    fn numeric_grouping_associates_source_dictionary_without_calculating_groups() {
        let limits = Limits::default();
        let stream = grouped_cache(1, false);
        let data = cache_data(&stream, "cache", &mut budget(&limits)).unwrap();
        assert!(data.rows_decoded);
        let field = &data.fields[0];
        assert_eq!(
            field.group_item_range,
            Some(BinaryPivotItemRange { start: 0, count: 2 })
        );
        assert_eq!(
            field.shared_item_range,
            Some(BinaryPivotItemRange { start: 5, count: 2 })
        );
        let group = field.range_group.as_ref().unwrap();
        assert_eq!(group.flags, 3);
        assert_eq!(group.group_by, 0);
        assert_eq!(
            group.boundary_items,
            BinaryPivotItemRange { start: 2, count: 3 }
        );
        assert_eq!(data.rows[0].shared_indices[0].item_index, 1);
        assert_eq!(field.items[6].value, Some(CellValue::Number(5.0)));
        assert_eq!(field.items[1].value, Some(CellValue::String("High".into())));
        // The original numeric dictionary item is 5; no group index is derived.
        let invalid = cache_data(&grouped_cache(2, false), "cache", &mut budget(&limits)).unwrap();
        assert!(!invalid.rows_decoded);
        assert_eq!(invalid.rows[0].shared_indices[0].item_index, 2);
        let incomplete =
            cache_data(&grouped_cache(0, true), "cache", &mut budget(&limits)).unwrap();
        assert!(!incomplete.rows_decoded);
        assert!(incomplete.fields[0].shared_item_range.is_none());
        assert!(incomplete.other_records.iter().any(|r| r.record_id == 0xc8));
    }

    #[test]
    fn discrete_maps_join_continuations_and_preserve_physical_evidence() {
        let limits = Limits::default();
        let mut stream = Vec::new();
        let mut header = 1u32.to_le_bytes().to_vec();
        header.extend(words(&[1, 1, 0, 1, 2, 1, 1, 0xffff]));
        push(&mut stream, 0xc6, &header);
        let mut field = words(&[1, 1, 0, 2, 0, 0, 2]);
        field.extend(text("Source"));
        push(&mut stream, 0xc7, &field);
        for label in ["A", "B"] {
            push(&mut stream, 0xcd, &text(label));
        }
        let mut field = words(&[1, 0, 0, 1, 1, 2, 0]);
        field.extend(text("Group"));
        push(&mut stream, 0xc7, &field);
        push(&mut stream, 0xcd, &text("Both"));
        push(&mut stream, 0xd9, &[0]);
        push(&mut stream, 0x3c, &[0, 0, 0]);
        push(&mut stream, 0xc8, &[1]);
        push(&mut stream, 0xa, &[]);
        let data = cache_data(&stream, "cache", &mut budget(&limits)).unwrap();
        assert!(data.rows_decoded);
        let field = &data.fields[1];
        assert_eq!(field.discrete_group_maps[0].item_indices, [0, 0]);
        assert_eq!(field.discrete_group_maps[0].continuation_offsets.len(), 1);
        assert_eq!(
            field
                .other_records
                .iter()
                .map(|r| r.record_id)
                .collect::<Vec<_>>(),
            [0xd9, 0x3c]
        );
        assert_eq!(
            field.group_item_range,
            Some(BinaryPivotItemRange { start: 0, count: 1 })
        );
        let limits = Limits {
            max_metadata_items: 12,
            ..limits
        };
        assert!(
            cache_data(&stream, "cache", &mut budget(&limits))
                .unwrap_err()
                .to_string()
                .contains("metadata items")
        );
    }

    #[test]
    fn cell8_discrete_map_entries_remain_32_bit_across_continuations() {
        let limits = Limits::default();
        let mut stream = Vec::new();
        let mut header = 0u32.to_le_bytes().to_vec();
        header.extend(words(&[1, 1, 0, 0, 1, 0, 1, 0xffff]));
        push(&mut stream, 0xc6, &header);
        let mut field = words(&[1, 0, 0, 1]);
        field.extend_from_slice(&1u32.to_le_bytes());
        field.extend_from_slice(&2u32.to_le_bytes());
        field.extend_from_slice(&0u32.to_le_bytes());
        field.extend(cell8_text("Group"));
        push(&mut stream, 0xc7, &field);
        push(&mut stream, 0xcd, &cell8_text("Stored"));
        let indices: Vec<u8> = [70_000u32, u32::MAX]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        push(&mut stream, 0xd9, &indices[..3]);
        push(&mut stream, 0x3c, &indices[3..]);
        push(&mut stream, 0xa, &[]);
        let data =
            cache_data_dialect(&stream, "cache", Dialect::Cell8, &mut budget(&limits)).unwrap();
        assert_eq!(
            data.fields[0].discrete_group_maps[0].item_indices,
            [70_000, u32::MAX]
        );
        assert_eq!(
            data.fields[0].discrete_group_maps[0]
                .continuation_offsets
                .len(),
            1
        );
    }

    #[test]
    fn layout_lines_use_axis_width_and_keep_cell8_wide_indices_and_sentinels() {
        let limits = Limits::default();
        let mut header = words(&[0; 22]);
        header[24..26].copy_from_slice(&2u16.to_le_bytes());
        header[40..44].copy_from_slice(&[0xff; 4]);
        let mut stream = Vec::new();
        push(&mut stream, 0xb0, &header);
        let records = record::frame(&stream, false, &limits, Instant::now()).unwrap();
        let mut table = view(
            records[0],
            &stream,
            "Workbook",
            Dialect::Biff8,
            &mut budget(&limits),
        )
        .unwrap();
        let mut data = words(&[1, 0x000d, 1, 0x0800]);
        data.extend_from_slice(&70_000i32.to_le_bytes());
        data.extend_from_slice(&0x7fffi32.to_le_bytes());
        let mut lines = Vec::new();
        push(&mut lines, 0xb5, &data);
        let records = record::frame(&lines, true, &limits, Instant::now()).unwrap();
        layout_lines(
            records[0],
            Dialect::Cell8,
            &mut table,
            false,
            &mut budget(&limits),
        )
        .unwrap();
        assert_eq!(table.layout_lines[0].item_indices, [70_000, 0x7fff]);
        assert_eq!(table.layout_lines[0].displayed_item_count, 1);
        assert_eq!(table.layout_lines[0].repeated_count, 1);
        assert_eq!(table.layout_lines[0].item_type, 13);
        // A truncated variant is left raw, without inventing missing entries.
        data.pop();
        lines.clear();
        push(&mut lines, 0xb5, &data);
        let records = record::frame(&lines, true, &limits, Instant::now()).unwrap();
        layout_lines(
            records[0],
            Dialect::Cell8,
            &mut table,
            false,
            &mut budget(&limits),
        )
        .unwrap();
        assert_eq!(table.layout_lines.len(), 1);
        let limits = Limits {
            max_metadata_items: 0,
            ..limits
        };
        assert!(
            record_metadata(
                Record {
                    id: 0x864,
                    data: &[0x64, 8, 0, 0, 0x11, 0xff],
                    offset: 0,
                    header_size: 4
                },
                Dialect::Biff8,
                None,
                &mut budget(&limits)
            )
            .unwrap_err()
            .to_string()
            .contains("metadata items")
        );
    }

    #[test]
    fn pivot_style_strings_and_presets_are_not_decoded_but_captions_and_raw_bytes_remain() {
        let limits = Limits::default();
        for dialect in [
            Dialect::Biff8,
            Dialect::Biff5(older::CodePage(1252)),
            Dialect::Cell8,
        ] {
            let mut payload = words(&[5, 1, 1, 1, 0, 2, 3, 0, 0, 1, 0, 1]);
            for character in b"ENTPV" {
                if !matches!(dialect, Dialect::Biff5(_)) {
                    payload.push(0);
                }
                payload.push(*character);
                if matches!(dialect, Dialect::Cell8) {
                    payload.push(0);
                }
            }
            let mut stream = Vec::new();
            push(&mut stream, 0xf1, &payload);
            let record = record::frame(
                &stream,
                matches!(dialect, Dialect::Cell8),
                &limits,
                Instant::now(),
            )
            .unwrap()[0];
            let fields = record_metadata(record, dialect, None, &mut budget(&limits))
                .unwrap()
                .unwrap()
                .fields;
            for (key, value) in [
                ("error_caption", "E"),
                ("null_caption", "N"),
                ("tag", "T"),
                ("page_row_count", "2"),
                ("page_column_count", "3"),
            ] {
                assert_eq!(fields[key], value);
            }
            for key in ["page_field_style", "vacated_cell_style", "format_count"] {
                assert!(!fields.contains_key(key));
            }
            assert_eq!(
                evidence(record, &stream, "Workbook", &mut budget(&limits))
                    .unwrap()
                    .raw_hex,
                hex::encode(&stream)
            );
            assert!(
                record_metadata(
                    Record {
                        id: 0xfb,
                        data: &[1, 0, 2, 0],
                        offset: 0,
                        header_size: 4
                    },
                    dialect,
                    None,
                    &mut budget(&limits)
                )
                .unwrap()
                .is_none()
            );
        }
        let mut header = words(&[0; 22]);
        header[38..40].copy_from_slice(&7u16.to_le_bytes());
        header[40..44].fill(0xff);
        let mut stream = Vec::new();
        push(&mut stream, 0xb0, &header);
        let record = record::frame(&stream, false, &limits, Instant::now()).unwrap()[0];
        let table = view(
            record,
            &stream,
            "Workbook",
            Dialect::Biff8,
            &mut budget(&limits),
        )
        .unwrap();
        assert!(
            serde_json::to_value(&table)
                .unwrap()
                .get("autoformat_id")
                .is_none()
        );
        assert_eq!(table.source.raw_hex, hex::encode(&stream));
        let mut extension = vec![0; 14];
        extension[..2].copy_from_slice(&0x810u16.to_le_bytes());
        extension[12..14].copy_from_slice(&7u16.to_le_bytes());
        extension.extend(text("Total"));
        let metadata = record_metadata(
            Record {
                id: 0x810,
                data: &extension,
                offset: 0,
                header_size: 4,
            },
            Dialect::Biff8,
            None,
            &mut budget(&limits),
        )
        .unwrap()
        .unwrap();
        assert_eq!(metadata.fields["grand_total_caption"], "Total");
        assert!(!metadata.fields.contains_key("autoformat_id"));
    }

    fn workbook() -> Workbook {
        Workbook::new(
            SourceFile {
                sha256: FileHash::parse(&"cd".repeat(32)).unwrap(),
                size_bytes: 0,
                file_name: None,
            },
            DetectedFormat::Biff8Spreadsheet,
            ExtractorInfo {
                name: "test".into(),
                version: "test".into(),
                backend: "test".into(),
                backend_version: "test".into(),
            },
        )
    }

    fn cell8_text(text: &str) -> Vec<u8> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut bytes = (units.len() as u16).to_le_bytes().to_vec();
        bytes.push(0); // Cell8 stores UTF-16 even with bit zero cleared.
        bytes.extend(units.into_iter().flat_map(u16::to_le_bytes));
        bytes
    }

    #[test]
    fn biff5_pivot_cache_and_source_use_codepage_bytes_and_older_storage() {
        let limits = Limits::default();
        let mut cache = Vec::new();
        let mut header = 1u32.to_le_bytes().to_vec();
        header.extend(words(&[3, 1, 0, 1, 1, 1, 1, 0xffff]));
        push(&mut cache, 0xc6, &header);
        let mut field = words(&[1, 0xffff, 0xffff, 1, 0, 0, 1, 4]);
        field.extend(b"Caf\xe9");
        push(&mut cache, 0xc7, &field);
        push(&mut cache, 0xcd, &[1, 0, 0x80]);
        push(&mut cache, 0xc8, &[0]);
        push(&mut cache, 0xa, &[]);
        let mut stream = Vec::new();
        push(&mut stream, 0xd5, &words(&[3]));
        push(&mut stream, 0xe3, &words(&[1]));
        push(
            &mut stream,
            0x51,
            &[2, 0, 4, 0, 1, 2, 4, b'S', 0x80, b'r', b'c'],
        );
        let records = record::frame(&stream, false, &limits, Instant::now()).unwrap();
        let streams = BTreeMap::from([
            ("_SX_DB/0003".into(), cache),
            ("_SX_DB_CUR/0003".into(), vec![0x55; 12]),
        ]);
        let mut output = workbook();
        extract_older_globals(
            &records,
            &stream,
            "Book",
            older::CodePage(1252),
            &mut output,
            &mut budget(&limits),
            Some(&streams),
        )
        .unwrap();
        let cache = &output.binary_pivot_caches[0];
        let source = cache.source_reference.as_ref().unwrap();
        assert_eq!(source.range, "B3:C5".parse().unwrap());
        assert_eq!(source.encoded_path, "S€rc");
        let data = cache.data.as_ref().unwrap();
        assert_eq!(data.stream, "_SX_DB/0003");
        assert_eq!(data.fields[0].name, "Café");
        assert_eq!(
            data.fields[0].items[0].value,
            Some(CellValue::String("€".into()))
        );
        assert!(data.rows_decoded);
        assert_eq!(data.rows.len(), 1);
        assert_eq!(data.rows[0].shared_indices[0].item_index, 0);
    }

    #[test]
    fn cell8_pivot_view_retains_wide_rows_item_counts_and_page_selection() {
        let limits = Limits::default();
        let mut header = vec![0u8; 54];
        for (at, value) in [
            (0, 80_000u32),
            (4, 80_100),
            (12, 80_001),
            (16, 80_002),
            (40, 70_000),
        ] {
            header[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        for (at, value) in [(8, 300u16), (10, 301), (30, 1), (36, 1), (50, 2)] {
            header[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        header.extend_from_slice(&cell8_text("피벗")[2..]);
        // The data-caption flag is absent when cchData is zero.
        let mut stream = Vec::new();
        push(&mut stream, 0xb0, &header);
        let mut field = words(&[1, 0, 0]);
        field.extend_from_slice(&70_001u32.to_le_bytes());
        field.extend_from_slice(&0xffffu16.to_le_bytes());
        push(&mut stream, 0xb1, &field);
        let mut item = words(&[0, 0]);
        item.extend_from_slice(&70_000i32.to_le_bytes());
        item.extend(cell8_text("이름"));
        push(&mut stream, 0xb2, &item);
        let mut page = words(&[0]);
        page.extend_from_slice(&70_000u32.to_le_bytes());
        page.extend(words(&[12]));
        push(&mut stream, 0xb6, &page);
        let records = record::frame(&stream, true, &limits, Instant::now()).unwrap();
        let mut sheet = Sheet::new("sheet1", "Sheet", 0, "Workbook");
        extract_sheet(
            &records,
            &stream,
            "Workbook",
            true,
            &mut sheet,
            &mut budget(&limits),
        )
        .unwrap();
        let table = &sheet.binary_pivot_tables[0];
        assert_eq!(table.name.as_deref(), Some("피벗"));
        assert_eq!(table.data_caption.as_deref(), Some(""));
        assert_eq!(table.body.start().row(), 80_001);
        assert_eq!(table.first_header_row, 80_001);
        assert_eq!(table.declared_row_line_count, 70_000);
        assert_eq!(table.fields[0].declared_item_count, 70_001);
        assert_eq!(table.fields[0].items.len(), 1);
        assert_eq!(table.fields[0].items[0].cache_index, 70_000);
        assert_eq!(table.fields[0].items[0].name.as_deref(), Some("이름"));
        assert_eq!(table.page_fields[0].selected_item, 70_000);
    }

    #[test]
    fn cell8_cache_uses_wide_dictionary_counts_but_compact_shared_indices() {
        let limits = Limits::default();
        let mut cache = Vec::new();
        let mut header = 1u32.to_le_bytes().to_vec();
        header.extend(words(&[1, 1, 0, 1, 1, 1, 1]));
        header.extend(cell8_text("사용자"));
        push(&mut cache, 0xc6, &header);
        let mut field = words(&[1, 0xffff, 0xffff, 1]);
        for count in [0u32, 0, 1] {
            field.extend_from_slice(&count.to_le_bytes());
        }
        field.extend(cell8_text("분류"));
        push(&mut cache, 0xc7, &field);
        push(&mut cache, 0xcd, &cell8_text("가"));
        push(&mut cache, 0xc8, &[0]);
        push(&mut cache, 0xa, &[]);
        let data = cache_data_dialect(
            &cache,
            "_SX_DB_CUR/0001",
            Dialect::Cell8,
            &mut budget(&limits),
        )
        .unwrap();
        assert_eq!(data.refreshed_by.as_deref(), Some("사용자"));
        assert_eq!(data.fields[0].name, "분류");
        assert_eq!(
            data.fields[0].items[0].value,
            Some(CellValue::String("가".into()))
        );
        assert_eq!(data.fields[0].declared_unique_item_count, 1);
        assert!(data.rows_decoded);
        assert_eq!(data.rows[0].shared_indices[0].item_index, 0);
        let field_offset = data.fields[0].source.offset as usize;
        cache[field_offset + 4 + 16..field_offset + 4 + 20]
            .copy_from_slice(&70_001u32.to_le_bytes());
        let data = cache_data_dialect(
            &cache,
            "_SX_DB_CUR/0001",
            Dialect::Cell8,
            &mut budget(&limits),
        )
        .unwrap();
        assert_eq!(data.fields[0].declared_shared_item_count, 70_001);
        assert_eq!(data.fields[0].items.len(), 1);
        assert!(!data.rows_decoded);
        let short = Limits {
            max_metadata_items: 2,
            ..limits
        };
        assert!(matches!(
            cache_data_dialect(
                &cache,
                "_SX_DB_CUR/0001",
                Dialect::Cell8,
                &mut budget(&short)
            ),
            Err(PackageError::Limit(_))
        ));
    }
}
