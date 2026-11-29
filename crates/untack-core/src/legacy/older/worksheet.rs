use super::super::{
    Budget, coordinate, data_tables, error_value, formula, formula_groups, physical_cell,
    record::{Record, exact, malformed, read_f64, read_u16, read_u32},
    rk_number, scalar_number,
};
use super::{CodePage, Version, is_bof, substream_end};
use crate::{
    address::{CellAddress, CellRange},
    model::{
        CachedResult, Cell, CellStorageType, CellStyle, CellValue, ColumnMetadata,
        DerivationProvenance, DerivedContent, Diagnostic, Formula, FormulaKind, NumberFormatOrigin,
        RawValue, RowMetadata, Severity, Sheet, StoredCell, Styles,
    },
    package::PackageError,
};
use std::collections::BTreeMap;

#[allow(clippy::too_many_arguments)]
pub(super) fn parse_sheet(
    records: &[Record<'_>],
    stream: &[u8],
    stream_name: &str,
    version: Version,
    codepage: CodePage,
    formula_context: &formula::FormulaContext<'_>,
    styles: &Styles,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    unsupported_records: &mut BTreeMap<u16, u64>,
) -> Result<(), PackageError> {
    let extracted_comments =
        super::super::comments::extract_older(records, stream_name, codepage, budget)?;
    let groups = formula_groups::extract_older(records, version.formula_version(), budget)?;
    let tables = data_tables::extract_older(records, version.formula_version(), budget)?;
    let mut cells = BTreeMap::<CellAddress, Cell>::new();
    let mut pending = None;
    let mut nested = 0usize;
    let mut ixfe = None;
    for (record_index, record) in records.iter().enumerate() {
        budget.time()?;
        let record = *record;
        let b = record.data;
        if pending.is_some()
            && !matches!(
                record.id,
                0x0007 | 0x0207 | 0x0021 | 0x0221 | 0x04bc | 0x0236 | 0x0036 | 0x0037
            )
        {
            return Err(malformed(
                "older formula string cache is missing its adjacent STRING record",
            ));
        }
        if is_bof(record.id) {
            if nested == 0 {
                let end = substream_end(records, record_index)?;
                let byte_end = records[end].byte_range().end;
                let mut diagnostic = Diagnostic::new(
                    "legacy_nested_substream_source",
                    Severity::Warning,
                    format!(
                        "Nested BOF type 0x{:04x} at Workbook bytes {}..{byte_end} is skipped without interpreting chart caches as worksheet cells",
                        read_u16(b, 2)?,
                        record.offset,
                    ),
                );
                diagnostic.part = Some(stream_name.into());
                budget.text(&diagnostic.message)?;
                sheet.diagnostics.push(diagnostic);
            }
            nested += 1;
            continue;
        }
        if record.id == 0x000a && nested > 0 {
            nested -= 1;
            continue;
        }
        if nested > 0 {
            *unsupported_records.entry(record.id).or_default() += 1;
            continue;
        }
        match record.id {
            0x0000 | 0x0200 => {
                // Some BIFF5 writers still use record id 0x0000 with the
                // BIFF3/5 ten-byte DIMENSION layout.
                if !matches!(b.len(), 8 | 10) {
                    return Err(malformed("invalid older BIFF DIMENSION length"));
                }
                let rf = read_u16(b, 0)? as u32;
                let rl = read_u16(b, 2)? as u32;
                let cf = read_u16(b, 4)? as u32;
                let cl = read_u16(b, 6)? as u32;
                sheet.declared_bounds_raw = Some(format!(
                    "row_first={rf};row_limit={rl};column_first={cf};column_limit={cl}"
                ));
                if rl > rf && cl > cf {
                    sheet.declared_bounds = Some(
                        CellRange::new(address(rf, cf)?, address(rl - 1, cl - 1)?)
                            .map_err(|_| malformed("invalid declared bounds"))?,
                    );
                }
            }
            0x0044 => {
                exact(b, 2, "IXFE")?;
                ixfe = Some(read_u16(b, 0)?);
            }
            0x0001..=0x0006 | 0x0201 | 0x0203..=0x0206 | 0x0406 | 0x027e | 0x00d6 => {
                let biff2 = matches!(record.id, 0x0001..=0x0005)
                    || (record.id == 0x0006 && version == Version::Two);
                let (address, xf, h) = if biff2 {
                    let xf = *b
                        .get(4)
                        .ok_or_else(|| malformed("short BIFF2 cell attributes"))?
                        & 0x3f;
                    (
                        address(read_u16(b, 0)? as u32, read_u16(b, 2)? as u32)?,
                        if xf == 63 {
                            ixfe.ok_or_else(|| malformed("BIFF2 cell XF 63 has no IXFE"))?
                        } else {
                            xf as u16
                        },
                        7,
                    )
                } else {
                    coordinate(b, false)?
                };
                let mut stored = StoredCell::default();
                let mut formula = None;
                match record.id {
                    0x0001 | 0x0201 => {
                        exact(b, h, "BLANK")?;
                        stored.storage_type = CellStorageType::Blank;
                        stored.value = Some(CellValue::Blank);
                    }
                    0x0002 | 0x0003 | 0x0203 | 0x027e => {
                        let number = match record.id {
                            0x0002 => {
                                exact(b, h + 2, "INTEGER")?;
                                read_u16(b, h)? as f64
                            }
                            0x027e => {
                                exact(b, h + 4, "RK")?;
                                rk_number(b, h)?
                            }
                            _ => {
                                exact(b, h + 8, "NUMBER")?;
                                read_f64(b, h)?
                            }
                        };
                        let (raw, value) = scalar_number(number);
                        stored.raw_value = raw;
                        stored.value = Some(value);
                    }
                    0x0004 | 0x0204 | 0x00d6 => {
                        let (text, end) = codepage.counted(b, h, !biff2, budget)?;
                        let mut rich_text = None;
                        if record.id == 0x00d6 {
                            let count = *b
                                .get(end)
                                .ok_or_else(|| malformed("missing RSTRING run count"))?
                                as usize;
                            exact(b, end + 1 + count * 2, "BIFF5 RSTRING")?;
                            let raw_start = h + if biff2 { 1 } else { 2 };
                            let (rich, unresolved) = super::super::strings::older_rich_text(
                                &text,
                                &b[raw_start..end],
                                &b[end + 1..],
                                stream_name,
                                budget,
                            )?;
                            rich_text = rich.map(Box::new);
                            if unresolved {
                                budget.text(stream_name)?;
                                let message = format!(
                                    "Older RSTRING at Workbook byte {} retains raw run/font metadata; Unicode boundaries remain unresolved",
                                    record.offset
                                );
                                budget.text(&message)?;
                                let mut diagnostic = Diagnostic::new(
                                    "legacy_rich_string_formatting_unresolved",
                                    Severity::Warning,
                                    message,
                                );
                                diagnostic.part = Some(stream_name.into());
                                sheet.diagnostics.push(diagnostic);
                            }
                        } else {
                            exact(b, end, "LABEL")?;
                        }
                        budget.text(&text)?;
                        stored = StoredCell {
                            storage_type: CellStorageType::String,
                            source_text: Some(text.clone()),
                            value: Some(CellValue::String(text)),
                            rich_text,
                            ..Default::default()
                        };
                    }
                    0x0005 | 0x0205 => {
                        exact(b, h + 2, "BOOLERR")?;
                        stored.raw_value = RawValue::Text(b[h].to_string());
                        match b[h + 1] {
                            0 => {
                                stored.storage_type = CellStorageType::Boolean;
                                stored.value = Some(CellValue::Boolean(b[h] != 0));
                            }
                            1 => {
                                stored.storage_type = CellStorageType::Error;
                                stored.value = Some(error_value(b[h]));
                            }
                            _ => return Err(malformed("invalid BOOLERR selector")),
                        }
                    }
                    _ => {
                        let length_at = if biff2 {
                            16
                        } else if version.workbook() {
                            20
                        } else {
                            16
                        };
                        let count_width = if biff2 { 1 } else { 2 };
                        let length = if biff2 {
                            *b.get(length_at)
                                .ok_or_else(|| malformed("short BIFF2 FORMULA"))?
                                as usize
                        } else {
                            read_u16(b, length_at)? as usize
                        };
                        let token_at = length_at + count_width;
                        let tokens = b
                            .get(token_at..token_at + length)
                            .ok_or_else(|| malformed("truncated older FORMULA token array"))?;
                        let cache_bytes = b
                            .get(h..h + 8)
                            .ok_or_else(|| malformed("short FORMULA cache"))?;
                        let mut cache = CachedResult::missing();
                        if cache_bytes[6..] == [0xff, 0xff] {
                            match cache_bytes[0] {
                                0 => {
                                    if pending.replace(address).is_some() {
                                        return Err(malformed(
                                            "missing older FORMULA STRING result",
                                        ));
                                    }
                                }
                                1 => {
                                    cache.raw = RawValue::Text(cache_bytes[2].to_string());
                                    cache.value = Some(CellValue::Boolean(cache_bytes[2] != 0));
                                }
                                2 => {
                                    cache.raw = RawValue::Text(cache_bytes[2].to_string());
                                    cache.value = Some(error_value(cache_bytes[2]));
                                }
                                3 => {
                                    cache.raw = RawValue::Empty;
                                    cache.value = Some(CellValue::String(String::new()));
                                }
                                _ => return Err(malformed("invalid older FORMULA cache selector")),
                            }
                        } else {
                            let (raw, value) = scalar_number(read_f64(cache_bytes, 0)?);
                            cache.raw = raw;
                            cache.value = Some(value);
                        }
                        let mut attributes = BTreeMap::new();
                        attributes.insert("binary_tokens_hex".into(), budget.hex(tokens)?);
                        attributes.insert("binary_cache_hex".into(), budget.hex(cache_bytes)?);
                        attributes.insert("binary_record_offset".into(), record.offset.to_string());
                        attributes.insert(
                            "binary_flags".into(),
                            if biff2 {
                                b[15].to_string()
                            } else {
                                read_u16(b, 14)?.to_string()
                            },
                        );
                        if token_at + length < b.len() {
                            attributes.insert(
                                "binary_extra_hex".into(),
                                budget.hex(&b[token_at + length..])?,
                            );
                        }
                        let binding = groups.binding(address);
                        let group_range = binding.as_ref().map(|binding| binding.group.range);
                        let group_kind = binding.as_ref().map(|binding| binding.group.kind);
                        let table = tables.binding(address);
                        let context = formula::FormulaContext {
                            origin: binding
                                .as_ref()
                                .map_or(address, |binding| binding.expression_origin),
                            ..*formula_context
                        };
                        let (decode_tokens, decode_extra, decode_mode) = if let Some(binding) =
                            &binding
                        {
                            let group = binding.group;
                            attributes.insert(
                                "binary_group_record_offset".into(),
                                group.record_offset.to_string(),
                            );
                            attributes.insert(
                                "binary_group_record_id".into(),
                                format!("0x{:04x}", group.record_id),
                            );
                            attributes
                                .insert("binary_group_anchor".into(), group.anchor.to_string());
                            attributes.insert(
                                "binary_group_members".into(),
                                group.member_count.to_string(),
                            );
                            if address == group.anchor {
                                attributes.insert(
                                    "binary_group_tokens_hex".into(),
                                    budget.hex(group.tokens)?,
                                );
                                attributes.insert(
                                    "binary_group_metadata_hex".into(),
                                    budget.hex(group.raw_metadata)?,
                                );
                                attributes.insert(
                                    "binary_group_extra_hex".into(),
                                    budget.hex(group.extra)?,
                                );
                                attributes
                                    .insert("binary_group_flags".into(), group.flags.to_string());
                                if let Some(uses) = group.declared_uses {
                                    attributes.insert(
                                        "binary_group_declared_uses".into(),
                                        uses.to_string(),
                                    );
                                }
                            }
                            (
                                group.tokens,
                                group.extra,
                                match group.kind {
                                    formula_groups::GroupKind::Shared => {
                                        formula::OlderFormulaMode::Shared
                                    }
                                    formula_groups::GroupKind::Array => {
                                        formula::OlderFormulaMode::Array
                                    }
                                },
                            )
                        } else {
                            (
                                tokens,
                                &b[token_at + length..],
                                formula::OlderFormulaMode::Cell,
                            )
                        };
                        if let Some(table) = table {
                            attributes.insert(
                                "binary_table_record_offset".into(),
                                table.record_offset.to_string(),
                            );
                            attributes.insert(
                                "binary_table_record_id".into(),
                                format!("0x{:04x}", table.record_id),
                            );
                            attributes
                                .insert("binary_table_anchor".into(), table.anchor.to_string());
                            attributes.insert(
                                "binary_table_members".into(),
                                table.member_count.to_string(),
                            );
                            attributes.insert(
                                "binary_table_two_variable".into(),
                                table.two_variable().to_string(),
                            );
                            attributes
                                .insert("binary_table_flags".into(), table.raw_flags.to_string());
                            attributes.insert(
                                "binary_table_row_input_deleted".into(),
                                table.row_input_deleted().to_string(),
                            );
                            attributes.insert(
                                "binary_table_column_input_deleted".into(),
                                table.column_input_deleted().to_string(),
                            );
                            if let Some(input) = table.row_input {
                                attributes
                                    .insert("binary_table_row_input".into(), input.to_string());
                            }
                            if let Some(input) = table.column_input {
                                attributes
                                    .insert("binary_table_column_input".into(), input.to_string());
                            }
                            if address == table.anchor {
                                attributes.insert(
                                    "binary_table_metadata_hex".into(),
                                    budget.hex(table.raw_metadata)?,
                                );
                            }
                        }
                        let decoded = if table.is_some() {
                            Err("Data-table reference decoded as structural metadata; no authored expression is stored in PtgTbl".into())
                        } else {
                            formula::decode_older_mode(
                                decode_tokens,
                                decode_extra,
                                &context,
                                version.formula_version(),
                                decode_mode,
                                &mut |bytes| {
                                    codepage
                                        .decode(bytes, budget)
                                        .map_err(|error| error.to_string())
                                },
                            )
                        };
                        let derived_expression = match decoded {
                            Ok(decoded) => {
                                if decoded.qualified_self_names {
                                    attributes.insert("name_qualification_assumption".into(),
                                        "Canonical workbook index [0] selects this workbook's global NAME and avoids sheet-local name shadowing; original authored spelling is unavailable".into());
                                }
                                budget.text(&decoded.expression)?;
                                attributes.insert(
                                    "binary_formula_extra_bytes_used".into(),
                                    decoded.extra_bytes_used.to_string(),
                                );
                                let mut assumptions = vec!["Expression reconstructed from original version-specific binary tokens; original spelling and whitespace are unavailable".into()];
                                if decoded.qualified_self_names {
                                    assumptions.push("Canonical workbook index [0] selects this workbook's global NAME and avoids sheet-local name shadowing; no workbook filename is invented".into());
                                }
                                Some(DerivedContent {
                                    kind: "binary_formula_expression".into(),
                                    value: serde_json::Value::String(decoded.expression),
                                    provenance: DerivationProvenance {
                                        method: "legacy_postfix_token_decode".into(),
                                        version: Some("1".into()),
                                        sources: Vec::new(),
                                        assumptions,
                                    },
                                })
                            }
                            Err(error) => {
                                budget.text(&error)?;
                                attributes.insert("expression_decode_error".into(), error);
                                None
                            }
                        };
                        stored.storage_type = CellStorageType::Unknown;
                        formula = Some(Formula {
                            cache,
                            attributes,
                            derived_expression,
                            kind: match group_kind {
                                Some(formula_groups::GroupKind::Shared) => FormulaKind::Shared,
                                Some(formula_groups::GroupKind::Array) => FormulaKind::Array,
                                None if table.is_some() => FormulaKind::DataTable,
                                None => FormulaKind::Normal,
                            },
                            reference: group_range
                                .or_else(|| table.map(|table| table.range))
                                .map(|range| range.to_string()),
                            range: group_range.or_else(|| table.map(|table| table.range)),
                            ..Default::default()
                        });
                    }
                }
                let mut cell = physical_cell(
                    record,
                    stream,
                    stream_name,
                    address,
                    xf,
                    stored,
                    styles,
                    budget,
                    None,
                )?;
                if biff2 && styles.cell_formats.is_empty() {
                    let format = (b[5] & 0x3f) as u32;
                    let custom = styles.number_formats.iter().find(|item| item.id == format);
                    if let Some(custom) = custom {
                        budget.text(&custom.format_code)?;
                    }
                    cell.style = Some(CellStyle {
                        style_index: None,
                        number_format_id: Some(format),
                        number_format_code: custom.map(|item| item.format_code.clone()),
                        number_format_origin: if custom.is_some() {
                            NumberFormatOrigin::Custom
                        } else {
                            NumberFormatOrigin::Unresolved
                        },
                        ..Default::default()
                    });
                }
                cell.formula = formula.map(Box::new);
                if cells.insert(address, cell).is_some() {
                    return Err(malformed("duplicate older BIFF physical cell coordinate"));
                }
            }
            0x00bd | 0x00be => {
                if b.len() < 6 {
                    return Err(malformed("short older BIFF multi-cell record"));
                }
                let row = read_u16(b, 0)? as u32;
                let first = read_u16(b, 2)? as u32;
                let last = read_u16(b, b.len() - 2)? as u32;
                if last < first || last >= 256 {
                    return Err(malformed("invalid multi-cell columns"));
                }
                let width = if record.id == 0x00bd { 6 } else { 2 };
                exact(
                    b,
                    6 + (last - first + 1) as usize * width,
                    "multi-cell record",
                )?;
                for col in first..=last {
                    let at = 4 + (col - first) as usize * width;
                    let address = address(row, col)?;
                    let stored = if record.id == 0x00bd {
                        let (raw, value) = scalar_number(rk_number(b, at + 2)?);
                        StoredCell {
                            raw_value: raw,
                            value: Some(value),
                            ..Default::default()
                        }
                    } else {
                        StoredCell {
                            storage_type: CellStorageType::Blank,
                            value: Some(CellValue::Blank),
                            ..Default::default()
                        }
                    };
                    let cell = physical_cell(
                        record,
                        stream,
                        stream_name,
                        address,
                        read_u16(b, at)?,
                        stored,
                        styles,
                        budget,
                        Some(at..at + width),
                    )?;
                    if cells.insert(address, cell).is_some() {
                        return Err(malformed("duplicate older BIFF physical cell coordinate"));
                    }
                }
            }
            0x0007 | 0x0207 => {
                let address = pending
                    .take()
                    .ok_or_else(|| malformed("older STRING has no preceding formula"))?;
                let (text, end) = codepage.counted(b, 0, version != Version::Two, budget)?;
                exact(b, end, "STRING")?;
                budget.text(&text)?;
                let formula = cells
                    .get_mut(&address)
                    .and_then(|cell| cell.formula.as_mut())
                    .ok_or_else(|| malformed("STRING formula is absent"))?;
                formula.cache.raw = RawValue::from_present_text(text.clone());
                formula.cache.value = Some(CellValue::String(text));
                formula.attributes.insert(
                    "binary_string_record_offset".into(),
                    record.offset.to_string(),
                );
                formula.attributes.insert(
                    "binary_string_record_hex".into(),
                    budget.hex(&stream[record.byte_range()])?,
                );
            }
            0x0208 => {
                budget.metadata_item()?;
                exact(b, 16, "ROW")?;
                let flags = read_u32(b, 12)?;
                let mut attributes = BTreeMap::new();
                let flags_text = flags.to_string();
                budget.text(&flags_text)?;
                attributes.insert("binary_flags".into(), flags_text);
                sheet.rows.push(RowMetadata {
                    row: read_u16(b, 0)? as u32 + 1,
                    hidden: flags & 0x20 != 0,
                    style_index: (flags & 0x80 != 0).then_some((flags >> 16) & 0x0fff),
                    attributes,
                });
            }
            0x007d => {
                budget.metadata_item()?;
                if b.len() < 10 {
                    return Err(malformed("short COLINFO"));
                }
                let first = read_u16(b, 0)? as u32;
                let last = read_u16(b, 2)? as u32;
                if first > last || last > 256 {
                    return Err(malformed("invalid COLINFO columns"));
                }
                if first < 256 {
                    sheet.columns.push(ColumnMetadata {
                        first: first + 1,
                        last: last.min(255) + 1,
                        hidden: read_u16(b, 8)? & 1 != 0,
                        style_index: Some(read_u16(b, 6)? as u32),
                        attributes: BTreeMap::new(),
                    });
                }
            }
            // These are decoded above, or carry indexing/view/printing state
            // outside this reader's declared scalar scope.
            0x001e | 0x041e | 0x0043 | 0x0243 | 0x0443 | 0x00e0 | 0x0042 | 0x0022 | 0x0018
            | 0x0218 | 0x001c => {}
            _ => {
                *unsupported_records.entry(record.id).or_default() += 1;
            }
        }
    }
    if pending.is_some() {
        return Err(malformed("missing older FORMULA STRING result"));
    }
    for note in extracted_comments.comments {
        if let Some(cell) = cells.get_mut(&note.address) {
            cell.comments.push(note.comment);
        } else {
            sheet.unattached_comments.push(note);
        }
    }
    sheet.diagnostics.extend(extracted_comments.diagnostics);
    sheet.cells = cells.into_values().collect();
    for cell in &sheet.cells {
        sheet.observed_bounds = Some(sheet.observed_bounds.map_or_else(
            || CellRange::single(cell.address),
            |bounds| bounds.include(cell.address),
        ));
    }
    Ok(())
}

fn address(row: u32, column: u32) -> Result<CellAddress, PackageError> {
    if row >= 65536 || column >= 256 {
        return Err(malformed("older BIFF cell coordinate out of range"));
    }
    CellAddress::from_zero_based(row, column)
        .map_err(|_| malformed("invalid older BIFF coordinate"))
}
