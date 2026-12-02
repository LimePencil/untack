use super::{
    Budget, CellRetention, SheetCells, SheetFeatureCounts, auto_filters, charge_discarded_cell,
    comments, coordinate, data_tables, drawing_text, encrypted_filepass, error_value, formula,
    formula_groups, group_coverage, hyperlinks, insert_cell, modern_substream_end, native_tables,
    physical_cell, pivots,
    record::{Record, exact, malformed, read_f64, read_u16, read_u32},
    rk_number, row_repeats, scalar_number, sheet_rules, strings, unsupported,
};
use crate::{
    address::{CellAddress, CellRange},
    limits::Limits,
    model::{
        CacheFreshness, CachedResult, CellStorageType, CellValue, ColumnMetadata,
        DerivationProvenance, DerivedContent, Diagnostic, Formula, FormulaKind, MergedRange,
        RawValue, RowMetadata, Severity, Sheet, StoredCell, Styles,
    },
    package::PackageError,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct SheetSources<'a> {
    pub(super) stream: &'a [u8],
    pub(super) stream_name: &'a str,
    pub(super) shared: &'a strings::SharedStrings,
    pub(super) styles: &'a Styles,
    pub(super) recover_value_columns: bool,
    pub(super) cell_retention: Option<CellRetention>,
}

enum FormulaSequence {
    NoFormula,
    Last(CellAddress),
    AwaitingString(CellAddress),
}

#[derive(Default)]
struct WorksheetRecordFeatures {
    validations: bool,
    pivots: bool,
    comments: bool,
    hyperlinks: bool,
    formula_records_possible: bool,
}

impl WorksheetRecordFeatures {
    fn detect(
        records: &[Record<'_>],
        mut check_time: impl FnMut() -> Result<(), PackageError>,
    ) -> Result<Self, PackageError> {
        let mut features = Self::default();
        // This scan reads only record IDs and sets flags. Check before the
        // first record, then bound uninterrupted scan work to 1024 records.
        for (index, record) in records.iter().enumerate() {
            if index % 1024 == 0 {
                check_time()?;
            }
            match record.id {
                0x01b2 | 0x01be => features.validations = true,
                0x00b0 => features.pivots = true,
                0x001c | 0x005d | 0x01b6 => features.comments = true,
                0x01b8 | 0x0800 => features.hyperlinks = true,
                0x0006 | 0x0221 | 0x04bc | 0x0236 => features.formula_records_possible = true,
                _ => continue,
            }
            if features.validations && features.pivots && features.comments && features.hyperlinks {
                // The remaining records were not inspected for formula
                // headers, which must be checked even without a FORMULA.
                features.formula_records_possible = true;
                break;
            }
        }
        if !records.is_empty() {
            check_time()?;
        }
        Ok(features)
    }
}

fn single_cell_record(id: u16) -> bool {
    matches!(
        id,
        0x00fd | 0x0204 | 0x0203 | 0x027e | 0x0205 | 0x0201 | 0x0006 | 0x00d6
    )
}

fn cells_are_in_order(
    records: &[Record<'_>],
    cell8: bool,
    budget: &Budget<'_>,
) -> Result<bool, PackageError> {
    let mut previous = None;
    for (index, record) in records.iter().enumerate() {
        if index % 1024 == 0 {
            budget.time()?;
        }
        let multiple = matches!(record.id, 0x00bd | 0x00be);
        if !multiple && !single_cell_record(record.id) {
            continue;
        }
        let Ok((first, _, _)) = coordinate(record.data, cell8) else {
            return Ok(false);
        };
        if previous.is_some_and(|last| last >= first) {
            return Ok(false);
        }
        previous = if multiple {
            let last_column = u32::from(u16::from_le_bytes(*record.data.last_chunk().unwrap())) + 1;
            if last_column < first.column() {
                return Ok(false);
            }
            let Ok(last) = CellAddress::new(first.row(), last_column) else {
                return Ok(false);
            };
            Some(last)
        } else {
            Some(first)
        };
    }
    Ok(true)
}

fn duplicate_addresses(
    records: &[Record<'_>],
    cell8: bool,
    retention: CellRetention,
    budget: &Budget<'_>,
) -> Result<Option<Vec<CellAddress>>, PackageError> {
    let mut addresses = Vec::new();
    let remaining = budget.limits.max_cells.saturating_sub(budget.cells);
    for (index, record) in records.iter().enumerate() {
        if index % 1024 == 0 {
            budget.time()?;
        }
        let multiple = matches!(record.id, 0x00bd | 0x00be);
        if !multiple && !single_cell_record(record.id) {
            continue;
        }
        let Ok((first, _, header)) = coordinate(record.data, cell8) else {
            return Ok(None);
        };
        let last = if multiple {
            let last_column = u32::from(u16::from_le_bytes(*record.data.last_chunk().unwrap())) + 1;
            let Ok(last) = CellAddress::new(first.row(), last_column) else {
                return Ok(None);
            };
            let stride = if record.id == 0x00bd { 6 } else { 2 };
            if last < first
                || (!cell8 && last_column > 256)
                || record.data.len()
                    != header + (last_column - first.column() + 1) as usize * stride
            {
                return Ok(None);
            }
            last
        } else {
            first
        };
        if matches!(retention, CellRetention::Range(range) if range.contains(first) && range.contains(last))
        {
            continue;
        }
        let count = last.column() - first.column() + 1;
        if addresses.len() as u64 + u64::from(count) > remaining {
            return Ok(None);
        }
        addresses.extend(
            (first.column()..=last.column())
                .map(|column| CellAddress::new(first.row(), column).unwrap()),
        );
    }
    addresses.sort_unstable();
    budget.time()?;
    let mut duplicates = Vec::new();
    for pair in addresses.windows(2) {
        if pair[0] == pair[1] && duplicates.last() != Some(&pair[0]) {
            duplicates.push(pair[0]);
        }
    }
    Ok(Some(duplicates))
}

struct RetainedCells {
    scope: CellRetention,
    duplicates: Vec<CellAddress>,
    comment_addresses: BTreeSet<CellAddress>,
    omitted: u64,
}

impl RetainedCells {
    fn can_omit(&self, address: CellAddress) -> bool {
        !matches!(self.scope, CellRetention::Range(range) if range.contains(address))
            && !self.comment_addresses.contains(&address)
            && self.duplicates.binary_search(&address).is_err()
    }

    fn omit(&mut self, address: CellAddress, sheet: &mut Sheet) {
        sheet.observed_bounds = Some(
            sheet
                .observed_bounds
                .map_or(CellRange::single(address), |bounds| bounds.include(address)),
        );
        self.omitted += 1;
    }
}

pub(super) fn parse_sheet(
    records: &[Record<'_>],
    sources: SheetSources<'_>,
    formula_context: &formula::FormulaContext<'_>,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    unknown: &mut BTreeMap<u16, u64>,
) -> Result<SheetFeatureCounts, PackageError> {
    let SheetSources {
        stream,
        stream_name,
        shared,
        styles,
        recover_value_columns,
        cell_retention,
    } = sources;
    let cell8 = formula_context.cell8;
    let features = WorksheetRecordFeatures::detect(records, || budget.time())?;
    if features.validations {
        sheet_rules::extract(records, stream, stream_name, cell8, sheet, budget)?;
        sheet_rules::decode_formulas(
            sheet,
            &formula::FormulaContext {
                repeat_names: None,
                repeat_links: None,
                ..*formula_context
            },
            budget,
        )?;
    }
    if features.pivots {
        pivots::extract_sheet(records, stream, stream_name, cell8, sheet, budget)?;
    }
    let extracted_comments = if features.comments {
        comments::extract(records, cell8, stream_name, budget)?
    } else {
        comments::ExtractedComments::default()
    };
    let has_repeats = cell8 && records.iter().any(|record| record.id == 0xb002);
    let (groups, tables) = if cell8 || features.formula_records_possible {
        (
            formula_groups::extract(records, cell8, cell8, budget)?,
            data_tables::extract(records, cell8, cell8, budget)?,
        )
    } else {
        Default::default()
    };
    let extracted_links = if features.hyperlinks {
        hyperlinks::extract(records, cell8, stream_name, budget)?
    } else {
        hyperlinks::ExtractedHyperlinks::default()
    };
    let check_arrays = cell8 && groups.has_incomplete_arrays();
    let check_tables = cell8 && tables.has_incomplete_tables();
    let later_cell_checks = has_repeats
        || check_arrays
        || check_tables
        || groups.has_unlinked()
        || tables.has_unlinked();
    let ordered = !later_cell_checks && cells_are_in_order(records, cell8, budget)?;
    let mut cells = SheetCells::new(!ordered);
    let mut retention = if let Some(scope) = cell_retention
        && (!cell8 || matches!(scope, CellRetention::Range(_)))
        && !later_cell_checks
        && !recover_value_columns
        && let Some(duplicates) = if ordered {
            Some(Vec::new())
        } else {
            duplicate_addresses(records, cell8, scope, budget)?
        } {
        Some(RetainedCells {
            scope,
            duplicates,
            comment_addresses: extracted_comments
                .comments
                .iter()
                .map(|note| note.address)
                .collect(),
            omitted: 0,
        })
    } else {
        None
    };
    // Physical offsets survive repeated copies, including chains.
    let mut repeat_sources = row_repeats::SourceContext::default();
    let mut formula_sequence = FormulaSequence::NoFormula;
    let mut drawing_text_locations = Vec::new();
    let mut custom_view_start = None;
    let mut custom_view_filter_ranges = Some(Vec::new());
    let mut consumed_until = 0;
    let mut invalid_cell_columns = 0u64;
    for (record_index, record) in records.iter().enumerate() {
        budget.time()?;
        if record_index < consumed_until {
            continue;
        }
        let record = *record;
        let b = record.data;
        if record.id == 0x0809 {
            let nested_end_index = modern_substream_end(records, record_index)
                .ok_or_else(|| malformed("nested substream has no EOF"))?;
            let nested_end = records[nested_end_index].byte_range().end;
            let mut diagnostic = Diagnostic::new(
                "legacy_nested_substream_source",
                Severity::Warning,
                format!(
                    "Nested BOF type 0x{:04x} at Workbook bytes {}..{nested_end} is skipped without interpreting its records as worksheet cells",
                    read_u16(b, 2)?,
                    record.offset,
                ),
            );
            diagnostic.part = Some(stream_name.into());
            budget.text(&diagnostic.message)?;
            sheet.diagnostics.push(diagnostic);
            consumed_until = nested_end_index + 1;
            continue;
        }
        if matches!(formula_sequence, FormulaSequence::AwaitingString(_))
            && !matches!(record.id, 0x0207 | 0x003c | 0x0221 | 0x04bc | 0x0236)
        {
            return Err(malformed(
                "formula string cache is missing its STRING record",
            ));
        }
        match record.id {
            0x002f => return Err(encrypted_filepass()),
            0x01b6
                if cell8
                    && !extracted_comments
                        .consumed_txo_offsets
                        .contains(&record.offset) =>
            {
                let drawing = drawing_text::parse_cell8_txo(b, stream_name, budget)?;
                for paragraph in &drawing.paragraphs {
                    budget.text(paragraph)?;
                }
                sheet.drawing_text.push(drawing);
                let mut diagnostic = Diagnostic::new(
                    "legacy_drawing_text_source",
                    Severity::Info,
                    format!(
                        "Drawing text decoded from TXO record at Workbook byte {}; geometry and object identity are unresolved",
                        record.offset
                    ),
                );
                diagnostic.part = Some(stream_name.into());
                drawing_text_locations.push(drawing_text::TextLocation {
                    txo_offset: record.offset,
                    diagnostic_index: sheet.diagnostics.len(),
                });
                sheet.diagnostics.push(diagnostic);
            }
            0x01b6 if !cell8 => {
                if drawing_text::extract_biff8(records, record_index, stream_name, sheet, budget)? {
                    drawing_text_locations.push(drawing_text::TextLocation {
                        txo_offset: record.offset,
                        diagnostic_index: sheet.diagnostics.len() - 1,
                    });
                }
            }
            0x0200 => {
                if !cell8 && b.len() == 16 {
                    // POI DimensionsRecord documents precisely this two-byte
                    // extension for original bug61045 files. It does not alter
                    // the established row/column field offsets.
                    let mut diagnostic = Diagnostic::new(
                        "legacy_dimensions_extra_bytes",
                        Severity::Warning,
                        format!(
                            "DIMENSIONS at Workbook byte {} has two additional opaque bytes; bound fields use their established offsets; raw_hex={}",
                            record.offset,
                            budget.hex(b)?
                        ),
                    );
                    diagnostic.part = Some(stream_name.into());
                    budget.text(&diagnostic.message)?;
                    sheet.diagnostics.push(diagnostic);
                } else {
                    exact(b, 14, "DIMENSIONS")?;
                }
                let rf = read_u32(b, 0)?;
                let rl = read_u32(b, 4)?;
                let cf = read_u16(b, 8)? as u32;
                let cl = read_u16(b, 10)? as u32;
                sheet.declared_bounds_raw = Some(format!(
                    "row_first={rf};row_limit={rl};column_first={cf};column_limit={cl}"
                ));
                if rl > rf && cl > cf {
                    sheet.declared_bounds =
                        CellAddress::from_zero_based(rf, cf).ok().and_then(|a| {
                            CellAddress::from_zero_based(rl - 1, cl - 1)
                                .ok()
                                .and_then(|z| CellRange::new(a, z).ok())
                        });
                }
            }
            0x00d6 if cell8 => {
                return Err(unsupported(
                    "Cell8 RSTRING layout is not established by the native reader",
                ));
            }
            id if single_cell_record(id) => {
                // Value records outside column IV cannot refer to a BIFF8 cell.
                // Keep going after a misplaced value; formula records and their
                // associated STRING records still go through the state machine.
                if recover_value_columns
                    && !cell8
                    && record.id != 0x0006
                    && b.len() >= 6
                    && read_u16(b, 2)? >= 256
                {
                    invalid_cell_columns += 1;
                    continue;
                }
                let (address, xf, h) = coordinate(b, cell8)?;
                if has_repeats {
                    repeat_sources.active_row = Some(address.row());
                }
                let disposable = if matches!(record.id, 0x0203 | 0x027e)
                    || (!cell8 && matches!(record.id, 0x00fd | 0x0204 | 0x0201 | 0x00d6))
                {
                    retention
                        .as_mut()
                        .filter(|retention| retention.can_omit(address))
                } else {
                    None
                };
                let mut stored = StoredCell::default();
                let mut formula_data = None;
                match record.id {
                    0x0204 | 0x00d6 => {
                        let text = if record.id == 0x00d6 {
                            let decoded =
                                strings::rstring_evidence(&b[h..], Some(stream_name), budget)?;

                            if decoded.unresolved_runs {
                                let message = format!(
                                    "RSTRING {address} at Workbook byte {} retains its text, but some saved formatting or phonetic metadata is unsupported",
                                    record.offset
                                );
                                budget.text(&message)?;
                                let mut diagnostic = Diagnostic::new(
                                    "legacy_rich_string_formatting_unresolved",
                                    Severity::Warning,
                                    message,
                                );
                                budget.text(stream_name)?;
                                diagnostic.part = Some(stream_name.into());
                                sheet.diagnostics.push(diagnostic);
                            }
                            stored.rich_text = decoded.rich_text.map(Box::new);
                            decoded.text
                        } else {
                            let (text, remainder) = strings::label(
                                b.get(h..).ok_or_else(|| malformed("short LABEL record"))?,
                                cell8,
                                budget,
                            )?;
                            if !remainder.is_empty() {
                                let mut diagnostic = Diagnostic::new(
                                    "legacy_label_trailing_bytes",
                                    Severity::Warning,
                                    format!(
                                        "LABEL {address} at Workbook byte {} contains {} opaque bytes after its declared characters; complete record evidence is retained; trailing_hex={}",
                                        record.offset,
                                        remainder.len(),
                                        budget.hex(remainder)?
                                    ),
                                );
                                diagnostic.part = Some(stream_name.into());
                                budget.text(&diagnostic.message)?;
                                sheet.diagnostics.push(diagnostic);
                            }
                            text
                        };
                        budget.text(&text)?;
                        stored = StoredCell {
                            storage_type: CellStorageType::String,
                            raw_value: RawValue::Missing,
                            source_text: Some(text.clone()),
                            value: Some(CellValue::String(text)),
                            rich_text: stored.rich_text.take(),
                            ..Default::default()
                        };
                    }
                    0x00fd => {
                        exact(b, h + 4, "LABELSST")?;
                        let index = read_u32(b, h)? as usize;
                        if disposable.is_none() || !shared.charge_plain_cell(index, budget)? {
                            stored = shared.stored_cell(index, budget)?;
                        }
                    }
                    0x0203 | 0x027e => {
                        exact(
                            b,
                            h + if record.id == 0x0203 { 8 } else { 4 },
                            "numeric cell",
                        )?;
                        let n = if record.id == 0x0203 {
                            read_f64(b, h)?
                        } else {
                            rk_number(b, h)?
                        };
                        if disposable.is_none() {
                            let (raw, value) = scalar_number(n);
                            stored.raw_value = raw;
                            stored.value = Some(value);
                        }
                    }
                    0x0205 => {
                        let value = match b.len().checked_sub(h) {
                            Some(2) => b[h] as u16,
                            Some(3) if !cell8 => {
                                let mut diagnostic = Diagnostic::new(
                                    "legacy_boolerr_wide_value",
                                    Severity::Info,
                                    format!(
                                        "BOOLERR {address} at Workbook byte {} uses the compatible two-byte value layout; complete record evidence is retained",
                                        record.offset
                                    ),
                                );
                                diagnostic.part = Some(stream_name.into());
                                budget.text(&diagnostic.message)?;
                                sheet.diagnostics.push(diagnostic);
                                read_u16(b, h)?
                            }
                            _ => return Err(malformed("BOOLERR has an unexpected value layout")),
                        };
                        stored.raw_value = RawValue::Text(value.to_string());
                        match b[b.len() - 1] {
                            0 => {
                                stored.storage_type = CellStorageType::Boolean;
                                stored.value = Some(CellValue::Boolean(value != 0));
                            }
                            1 => {
                                stored.storage_type = CellStorageType::Error;
                                stored.value = Some(if let Ok(value) = u8::try_from(value) {
                                    error_value(value)
                                } else {
                                    CellValue::Unsupported {
                                        storage_type: Some("binary_error".into()),
                                        raw: Some(value.to_string()),
                                    }
                                });
                            }
                            _ => return Err(malformed("invalid BOOLERR selector")),
                        };
                    }
                    0x0201 => {
                        exact(b, h, "BLANK")?;
                        stored.storage_type = CellStorageType::Blank;
                        stored.value = Some(CellValue::Blank);
                    }
                    0x0006 => {
                        formula_sequence = FormulaSequence::Last(address);
                        let fixed = h + 16;
                        if b.len() < fixed {
                            return Err(malformed("short FORMULA record"));
                        }
                        let cce = read_u16(b, h + 14)? as usize;
                        let tokens = b
                            .get(
                                fixed
                                    ..fixed
                                        .checked_add(cce)
                                        .ok_or_else(|| malformed("formula token size overflow"))?,
                            )
                            .ok_or_else(|| malformed("truncated FORMULA token stream"))?;
                        let cache_bytes = &b[h..h + 8];
                        let mut cache = CachedResult::default();
                        if cache_bytes[6..8] == [255, 255] {
                            match cache_bytes[0] {
                                0 => formula_sequence = FormulaSequence::AwaitingString(address),
                                1 => {
                                    cache.raw = RawValue::Text(cache_bytes[2].to_string());
                                    cache.value = Some(CellValue::Boolean(cache_bytes[2] != 0));
                                }
                                2 => {
                                    cache.value = Some(error_value(cache_bytes[2]));
                                    cache.raw = RawValue::Text(match &cache.value {
                                        Some(CellValue::Error(e)) => e.clone(),
                                        _ => cache_bytes[2].to_string(),
                                    });
                                }
                                3 => {
                                    cache.raw = RawValue::Empty;
                                    cache.value = Some(CellValue::String(String::new()));
                                }
                                _ => return Err(malformed("unknown FORMULA cache selector")),
                            }
                        } else {
                            let (raw, value) = scalar_number(read_f64(cache_bytes, 0)?);
                            cache.raw = raw;
                            cache.value = Some(value);
                        }
                        let mut attributes = BTreeMap::new();
                        attributes.insert("binary_tokens_hex".into(), budget.hex(tokens)?);
                        attributes.insert("binary_cache_hex".into(), budget.hex(cache_bytes)?);
                        attributes.insert("binary_flags".into(), read_u16(b, h + 8)?.to_string());
                        attributes.insert("binary_record_offset".into(), record.offset.to_string());
                        if fixed + cce < b.len() {
                            attributes
                                .insert("binary_extra_hex".into(), budget.hex(&b[fixed + cce..])?);
                        }
                        if let Some(anchor) = groups.unlinked_anchor(address) {
                            let target = anchor.to_string();
                            budget.text(&target)?;
                            attributes.insert("binary_unlinked_group_anchor".into(), target);
                        }
                        let unlinked_table = tables.unlinked_anchor(address);
                        if let Some(anchor) = unlinked_table {
                            let target = anchor.to_string();
                            budget.text(&target)?;
                            attributes.insert("binary_unlinked_table_anchor".into(), target);
                        }
                        let binding = groups.binding(address);
                        let table = tables.binding(address);
                        if let Some(table) = table {
                            attributes
                                .insert("binary_table_anchor".into(), table.anchor.to_string());
                            attributes.insert(
                                "binary_table_record_offset".into(),
                                table.record_offset.to_string(),
                            );
                            attributes.insert(
                                "binary_table_record_id".into(),
                                format!("0x{:04x}", table.record_id),
                            );
                            attributes.insert(
                                "binary_table_members".into(),
                                table.member_count.to_string(),
                            );
                            if address == table.anchor {
                                attributes
                                    .insert("binary_table_flags".into(), table.flags.to_string());
                                attributes.insert(
                                    "binary_table_two_variable".into(),
                                    table.two_variable().to_string(),
                                );
                                attributes.insert(
                                    "binary_table_always_calc".into(),
                                    table.always_calc().to_string(),
                                );
                                attributes.insert(
                                    "binary_table_row_input_deleted".into(),
                                    table.row_input_deleted().to_string(),
                                );
                                attributes.insert(
                                    "binary_table_column_input_deleted".into(),
                                    table.column_input_deleted().to_string(),
                                );
                                for (key, input) in [
                                    ("binary_table_row_input", table.row_input),
                                    ("binary_table_column_input", table.column_input),
                                ] {
                                    if let Some(input) = input {
                                        attributes.insert(key.into(), input.to_string());
                                    }
                                }
                                attributes.insert(
                                    "binary_formula_metadata_0x0236_hex".into(),
                                    budget.hex(table.raw_metadata)?,
                                );
                            }
                        }
                        let context = formula::FormulaContext {
                            origin: binding.as_ref().map_or(address, |b| b.expression_origin),
                            ..*formula_context
                        };
                        let decoded = match &binding {
                            Some(binding) => {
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
                                    if !group.extra.is_empty() {
                                        attributes.insert(
                                            "binary_group_extra_hex".into(),
                                            budget.hex(group.extra)?,
                                        );
                                    }
                                    attributes.insert(
                                        "binary_group_flags".into(),
                                        group.flags.to_string(),
                                    );
                                    if let Some(uses) = group.declared_uses {
                                        attributes.insert(
                                            "binary_group_declared_uses".into(),
                                            uses.to_string(),
                                        );
                                    }
                                }
                                match group.kind {
                                    formula_groups::GroupKind::Shared => {
                                        formula::decode_shared_with_context(
                                            group.tokens,
                                            group.extra,
                                            &context,
                                        )
                                    }
                                    formula_groups::GroupKind::Array => {
                                        formula::decode_array_with_context(
                                            group.tokens,
                                            group.extra,
                                            &context,
                                        )
                                    }
                                }
                            }
                            None if table.is_some() => Err("Data-table reference decoded as structural metadata; no authored expression is stored in PtgTbl".into()),
                            None => {
                                formula::decode_with_context(tokens, &b[fixed + cce..], &context)
                            }
                        };
                        let derived = match decoded {
                            Ok(decoded) => {
                                if has_repeats {
                                    let source = match &binding {
                                        Some(binding) => match binding.group.kind {
                                            formula_groups::GroupKind::Shared => {
                                                formula::RepeatedSharedExpression::from_group(
                                                    binding.group.tokens,
                                                    binding.group.extra,
                                                )
                                                .map(row_repeats::FormulaSource::Shared)
                                            }
                                            formula_groups::GroupKind::Array => {
                                                formula::repeated_array_text(
                                                    binding.group.tokens,
                                                    binding.group.extra,
                                                )
                                                .then_some(row_repeats::FormulaSource::Array)
                                            }
                                        },
                                        None if decoded.ordinary_repeat_text
                                            && table.is_none()
                                            && read_u16(b, h + 8)? & !0x0003 == 0 =>
                                        {
                                            Some(row_repeats::FormulaSource::Ordinary)
                                        }
                                        None => None,
                                    };
                                    if let Some(source) = source {
                                        budget.metadata_item()?;
                                        repeat_sources
                                            .formulas
                                            .insert(record.offset as u64, source);
                                    }
                                }
                                if decoded.qualified_self_names {
                                    attributes.insert("name_qualification_assumption".into(),
                                        "Canonical workbook index [0] selects this workbook's global NAME and avoids sheet-local name shadowing; original authored spelling is unavailable".into());
                                }
                                if decoded.extra_bytes_used > 0 {
                                    attributes.insert(
                                        "binary_formula_extra_bytes_used".into(),
                                        decoded.extra_bytes_used.to_string(),
                                    );
                                }
                                let mut assumptions = vec!["Expression reconstructed from original binary tokens; original spelling and whitespace are unavailable".into()];
                                if decoded.native_import {
                                    assumptions.push(formula::NATIVE_IMPORT_ASSUMPTION.into());
                                }
                                if decoded.native_structured_error {
                                    assumptions.push(formula::STRUCTURED_ERROR_ASSUMPTION.into());
                                }
                                if decoded.qualified_self_names {
                                    assumptions.push("Canonical workbook index [0] selects this workbook's global NAME and avoids sheet-local name shadowing; no workbook filename is invented".into());
                                }
                                let text = decoded.expression;
                                budget.text(&text)?;
                                Some(DerivedContent {
                                    kind: "binary_formula_expression".into(),
                                    value: serde_json::Value::String(text),
                                    provenance: DerivationProvenance {
                                        method: if decoded.native_import {
                                            "cell8_native_import_token_decode"
                                        } else if decoded.native_structured_error {
                                            "cell8_structured_reference_error_token_decode"
                                        } else {
                                            "legacy_postfix_token_decode"
                                        }
                                        .into(),
                                        version: Some("1".into()),
                                        sources: Vec::new(),
                                        assumptions,
                                    },
                                })
                            }
                            Err(reason) => {
                                attributes.insert("expression_decode_error".into(), reason);
                                None
                            }
                        };
                        formula_data = Some(Formula {
                            text: String::new(),
                            kind: if let Some(binding) = &binding {
                                match binding.group.kind {
                                    formula_groups::GroupKind::Shared => FormulaKind::Shared,
                                    formula_groups::GroupKind::Array => FormulaKind::Array,
                                }
                            } else if table.is_some() {
                                FormulaKind::DataTable
                            } else if tokens.first() == Some(&1) || unlinked_table.is_some() {
                                FormulaKind::Unknown
                            } else {
                                FormulaKind::Normal
                            },
                            type_attribute: Some("binary_postfix".into()),
                            reference: binding
                                .as_ref()
                                .map(|b| b.group.range.to_string())
                                .or_else(|| table.map(|t| t.range.to_string())),
                            range: binding
                                .as_ref()
                                .map(|b| b.group.range)
                                .or_else(|| table.map(|t| t.range)),
                            attributes,
                            cache,
                            derived_expression: derived,
                            ..Default::default()
                        });
                    }
                    _ => unreachable!(),
                }
                if let Some(retention) = disposable
                    && stored.rich_text.is_none()
                {
                    charge_discarded_cell(record, stream, stream_name, xf, styles, budget, None)?;
                    retention.omit(address, sheet);
                    continue;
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
                cell.formula = formula_data.map(Box::new);
                insert_cell(&mut cells, cell, cell8, stream, sheet, budget)?;
            }
            0x00bd | 0x00be => {
                let width = if cell8 { 4 } else { 2 };
                let row = if cell8 {
                    read_u32(b, 0)?
                } else {
                    read_u16(b, 0)? as u32
                };
                let first = read_u16(b, width)?;
                let last = read_u16(
                    b,
                    b.len()
                        .checked_sub(2)
                        .ok_or_else(|| malformed("short multi-cell record"))?,
                )?;
                if first > last {
                    return Err(malformed("reversed multi-cell columns"));
                }
                let stride = if record.id == 0x00bd { 6 } else { 2 };
                let count = (last - first) as usize + 1;
                exact(b, width + 4 + count * stride, "multi-cell record")?;
                for (n, col) in (first..=last).enumerate() {
                    if !cell8 && col >= 256 {
                        return Err(malformed("BIFF8 column out of range"));
                    }
                    let address = CellAddress::from_zero_based(row, col as u32)
                        .map_err(|_| malformed("multi-cell coordinate out of range"))?;
                    let at = width + 2 + n * stride;
                    let xf = read_u16(b, at)?;
                    let number = (record.id == 0x00bd)
                        .then(|| rk_number(b, at + 2))
                        .transpose()?;
                    if (number.is_some() || !cell8)
                        && let Some(retention) = retention
                            .as_mut()
                            .filter(|retention| retention.can_omit(address))
                    {
                        charge_discarded_cell(
                            record,
                            stream,
                            stream_name,
                            xf,
                            styles,
                            budget,
                            Some(at..at + stride),
                        )?;
                        retention.omit(address, sheet);
                        continue;
                    }
                    let stored = if let Some(number) = number {
                        let (raw, value) = scalar_number(number);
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
                        xf,
                        stored,
                        styles,
                        budget,
                        Some(at..at + stride),
                    )?;
                    insert_cell(&mut cells, cell, cell8, stream, sheet, budget)?;
                }
                if has_repeats {
                    repeat_sources.active_row = Some(row + 1);
                }
            }
            0x0207 => {
                let FormulaSequence::AwaitingString(address) = formula_sequence else {
                    return Err(malformed("orphan STRING record"));
                };
                consumed_until = attach_formula_string(
                    records,
                    record_index,
                    cell8,
                    address,
                    &mut cells,
                    budget,
                )?;
                formula_sequence = FormulaSequence::Last(address);
            }
            0x0221 | 0x04bc | 0x0236 => {
                let address = match formula_sequence {
                    FormulaSequence::NoFormula => {
                        return Err(malformed(
                            "formula metadata record has no preceding formula",
                        ));
                    }
                    FormulaSequence::Last(address) | FormulaSequence::AwaitingString(address) => {
                        address
                    }
                };
                let formula = cells
                    .get_mut(&address)
                    .and_then(|c| c.formula.as_mut())
                    .ok_or_else(|| malformed("missing formula for auxiliary metadata"))?;
                // TABLE raw bytes were already retained once on its verified
                // anchor; do not charge/copy them again in this ordinary pass.
                if record.id != 0x0236 {
                    formula.attributes.insert(
                        format!("binary_formula_metadata_0x{:04x}_hex", record.id),
                        budget.hex(b)?,
                    );
                }
            }
            0x00e5 => {
                let count = read_u16(b, 0)? as usize;
                let stride = if cell8 { 12 } else { 8 };
                exact(b, 2 + count * stride, "MERGEDCELLS")?;
                Limits::check(
                    "merged ranges",
                    sheet.merges.len() as u64 + count as u64,
                    budget.limits.max_cells,
                )?;
                for n in 0..count {
                    let p = 2 + n * stride;
                    let (rf, rl, cf, cl) = if cell8 {
                        (
                            read_u32(b, p)?,
                            read_u32(b, p + 4)?,
                            read_u16(b, p + 8)? as u32,
                            read_u16(b, p + 10)? as u32,
                        )
                    } else {
                        (
                            read_u16(b, p)? as u32,
                            read_u16(b, p + 2)? as u32,
                            read_u16(b, p + 4)? as u32,
                            read_u16(b, p + 6)? as u32,
                        )
                    };
                    let a = CellAddress::from_zero_based(rf, cf)
                        .map_err(|_| malformed("merged range coordinate out of range"))?;
                    let z = CellAddress::from_zero_based(rl, cl)
                        .map_err(|_| malformed("merged range coordinate out of range"))?;
                    let range =
                        CellRange::new(a, z).map_err(|_| malformed("reversed merged range"))?;
                    sheet.merges.push(MergedRange::new(range));
                }
            }
            0xb002 if cell8 => {
                let SheetCells::Indexed(cells) = &mut cells else {
                    unreachable!("repeated rows require indexed cells");
                };
                row_repeats::expand(
                    record,
                    stream,
                    stream_name,
                    cells,
                    sheet,
                    budget,
                    &mut repeat_sources,
                )?;
            }
            0x0208 => {
                let width = if cell8 { 4 } else { 2 };
                if b.len() < width + 14 {
                    return Err(malformed("short ROW record"));
                }
                let row = if cell8 {
                    read_u32(b, 0)?
                } else {
                    read_u16(b, 0)? as u32
                };
                if row >= crate::address::MAX_ROWS {
                    return Err(malformed("row metadata out of range"));
                }
                if has_repeats {
                    repeat_sources.active_row = Some(row + 1);
                }
                let flags = read_u32(b, width + 10)?;
                sheet.rows.push(RowMetadata {
                    row: row + 1,
                    hidden: flags & 0x20 != 0,
                    style_index: if flags & 0x80 != 0 {
                        Some((flags >> 16) & 0xfff)
                    } else {
                        None
                    },
                    attributes: BTreeMap::new(),
                });
                Limits::check(
                    "row metadata records",
                    sheet.rows.len() as u64,
                    budget.limits.max_cells,
                )?;
            }
            // Both IDs carry the same five u16 COLINFO fields.
            id if id == 0x007d || (cell8 && id == 0xb00e) => {
                if b.len() < 10 {
                    return Err(malformed("short COLINFO record"));
                }
                let first = read_u16(b, 0)? as u32;
                let last = read_u16(b, 2)? as u32;
                let flags = read_u16(b, 8)?;
                if first > last || last >= crate::address::MAX_COLUMNS {
                    return Err(malformed("column metadata out of range"));
                }
                sheet.columns.push(ColumnMetadata {
                    first: first + 1,
                    last: last + 1,
                    hidden: flags & 1 != 0,
                    style_index: Some(read_u16(b, 6)? as u32),
                    attributes: BTreeMap::new(),
                });
                Limits::check(
                    "column metadata records",
                    sheet.columns.len() as u64,
                    budget.limits.max_cells,
                )?;
            }
            0xb00a if cell8 => {
                sheet.native_table_records.push(native_tables::decode(
                    record,
                    stream,
                    stream_name,
                    budget,
                )?);
            }
            // A custom view can contain its own AUTOFILTER collection.
            0x01aa => {
                if custom_view_start
                    .replace(sheet.binary_auto_filter_records.len())
                    .is_some()
                {
                    custom_view_filter_ranges = None;
                }
            }
            0x01ab => {
                let end = sheet.binary_auto_filter_records.len();
                if let Some(start) = custom_view_start.take() {
                    if let Some(ranges) = &mut custom_view_filter_ranges
                        && start < end
                    {
                        ranges.push(start..end);
                    }
                } else {
                    custom_view_filter_ranges = None;
                }
            }
            id if auto_filters::supported(id, cell8) => {
                sheet.binary_auto_filter_records.push(auto_filters::decode(
                    record,
                    stream,
                    stream_name,
                    cell8,
                    budget,
                )?);
            }
            _ => {
                if record.id >= 0xa000 {
                    *unknown.entry(record.id).or_default() += 1;
                }
            }
        }
    }
    if matches!(formula_sequence, FormulaSequence::AwaitingString(_)) {
        return Err(malformed("unresolved formula STRING cache"));
    }
    if let SheetCells::Indexed(index) = &cells {
        groups.validate_unlinked(index, sheet, budget)?;
        tables.validate_unlinked(index, sheet, budget)?;
        let mut repeated = BTreeMap::<CellAddress, u64>::new();
        if has_repeats && (check_arrays || check_tables) {
            for cell in index.values() {
                budget.time()?;
                if let Some(formula) = &cell.formula
                    && let Some(range) = formula.range
                    && matches!(formula.kind, FormulaKind::Array | FormulaKind::DataTable)
                    && formula
                        .attributes
                        .contains_key(row_repeats::SOURCE_FORMULA_KIND)
                {
                    let count = match repeated.entry(range.start()) {
                        std::collections::btree_map::Entry::Vacant(entry) => {
                            budget.metadata_item()?;
                            entry.insert(0)
                        }
                        std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    };
                    *count += 1;
                }
            }
        }
        let mut coverage = group_coverage::Cell8Coverage::new(index, has_repeats);
        if check_arrays {
            groups.validate_cell8_coverage(&mut coverage, &repeated, sheet, budget)?;
        }
        if check_tables {
            tables.validate_cell8_coverage(&mut coverage, &repeated, sheet, budget)?;
        }
    }
    for comment in extracted_comments.comments {
        if let Some(cell) = cells.get_mut(&comment.address) {
            cell.comments.push(comment.comment);
        } else {
            sheet.unattached_comments.push(comment);
        }
    }
    sheet.diagnostics.extend(extracted_comments.diagnostics);
    sheet.hyperlinks.extend(extracted_links.hyperlinks);
    sheet.diagnostics.extend(extracted_links.diagnostics);
    if invalid_cell_columns != 0 {
        let message =
            format!("Skipped {invalid_cell_columns} BIFF8 value records outside column IV");
        budget.text(&message)?;
        sheet.diagnostics.push(Diagnostic::new(
            "legacy_out_of_bounds_cell",
            Severity::Warning,
            message,
        ));
    }
    sheet.cells = cells.into_ordered();
    for cell in &sheet.cells {
        sheet.observed_bounds = Some(
            sheet
                .observed_bounds
                .map_or(CellRange::single(cell.address), |r| r.include(cell.address)),
        );
    }
    Ok(SheetFeatureCounts {
        omitted_cells: retention.map_or(0, |retention| retention.omitted),
        notes: extracted_comments.observed_notes,
        unsupported_notes: extracted_comments.unsupported_notes,
        links: extracted_links.observed_links,
        unsupported_links: extracted_links.unsupported_links,
        tooltips: extracted_links.observed_tooltips,
        unsupported_tooltips: extracted_links.unsupported_tooltips,
        drawing_text_locations,
        custom_view_filter_ranges: custom_view_filter_ranges
            .filter(|_| custom_view_start.is_none()),
    })
}

fn attach_formula_string(
    records: &[Record<'_>],
    record_index: usize,
    cell8: bool,
    address: CellAddress,
    cells: &mut SheetCells,
    budget: &mut Budget<'_>,
) -> Result<usize, PackageError> {
    let b = records[record_index].data;
    if !cell8 && read_u16(b, 0)? > 32767 {
        return Err(malformed("BIFF8 formula STRING exceeds 32767 characters"));
    }
    let mut end = record_index + 1;
    while end < records.len() && records[end].id == 0x003c {
        budget.time()?;
        end += 1;
    }
    if cell8 && end > record_index + 1 {
        return Err(unsupported(
            "Cell8 formula STRING CONTINUE layout has not been verified",
        ));
    }
    let mut chunks =
        strings::Chunks::new(records[record_index..end].iter().map(|r| r.data).collect());
    let text = chunks.string(cell8, false, false, budget)?;
    if chunks.remaining() != 0 {
        return Err(malformed("trailing bytes after formula STRING chain"));
    }
    let formula = cells
        .get_mut(&address)
        .and_then(|c| c.formula.as_mut())
        .ok_or_else(|| malformed("missing formula for STRING record"))?;
    formula.cache = CachedResult {
        raw: RawValue::from_present_text(&text),
        value: Some(CellValue::String(text)),
        freshness: CacheFreshness::Unknown,
    };
    formula
        .attributes
        .insert("binary_string_record_hex".into(), budget.hex(b)?);
    for continuation in &records[record_index + 1..end] {
        formula.attributes.insert(
            format!("binary_string_continue_at_{}_hex", continuation.offset),
            budget.hex(continuation.data)?,
        );
    }
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_scan_checks_the_periodic_checkpoint_and_short_tail() {
        let record = Record {
            id: 0x0208,
            offset: 0,
            header_size: 4,
            data: &[],
        };
        let records = vec![record; 1025];
        for (len, expected_checks) in [(0, 0), (1, 2), (1024, 2), (1025, 3)] {
            let mut checks = 0;
            WorksheetRecordFeatures::detect(&records[..len], || {
                checks += 1;
                Ok(())
            })
            .unwrap();
            assert_eq!(checks, expected_checks, "scan with {len} records");
        }

        let mut checks = 0;
        let result = WorksheetRecordFeatures::detect(&records, || {
            checks += 1;
            Limits::check("processing milliseconds", checks, 1).map_err(PackageError::from)
        });
        assert!(matches!(result, Err(PackageError::Limit(error)) if error.actual == 2));
        assert_eq!(checks, 2);
    }

    #[test]
    fn feature_scan_checks_before_returning_after_early_exit() {
        let records = [0x01b2, 0x00b0, 0x001c, 0x01b8].map(|id| Record {
            id,
            offset: 0,
            header_size: 4,
            data: &[],
        });
        let mut checks = 0;
        let result = WorksheetRecordFeatures::detect(&records, || {
            checks += 1;
            Limits::check("processing milliseconds", checks, 1).map_err(PackageError::from)
        });
        assert!(matches!(result, Err(PackageError::Limit(error)) if error.actual == 2));
        assert_eq!(checks, 2);
    }

    #[test]
    fn formula_preflight_treats_early_exit_as_unknown() {
        let limits = Limits::default();
        let budget = Budget {
            limits: &limits,
            started: std::time::Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        let may_have_formulas = |ids: &[u16]| {
            let records: Vec<_> = ids
                .iter()
                .enumerate()
                .map(|(index, &id)| Record {
                    id,
                    offset: index * 4,
                    header_size: 4,
                    data: &[],
                })
                .collect();
            WorksheetRecordFeatures::detect(&records, || budget.time())
                .unwrap()
                .formula_records_possible
        };
        assert!(!may_have_formulas(&[0x00be, 0x0203, 0x0208]));
        for id in [0x0006, 0x0221, 0x04bc, 0x0236] {
            assert!(may_have_formulas(&[0x0208, id, 0x00be]), "record {id:#06x}");
        }
        // These optional feature records finish the original scan early.
        // Even though the FORMULA lies after it, keep both formula passes.
        assert!(may_have_formulas(&[0x01b2, 0x00b0, 0x001c, 0x01b8, 0x0006]));
    }
}
