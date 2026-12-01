//! Saved BIFF8 and Cell8 data validation, with source tokens and bounded formula decoding.

use super::{
    Budget,
    record::{Record, exact, malformed, read_u16, read_u32},
    strings,
};
use crate::{
    address::{CellAddress, CellRange},
    model::{
        BinaryRecordEvidence, BinaryRuleFormula, DataValidation, DataValidations, RuleRanges, Sheet,
    },
    package::PackageError,
};
use std::collections::BTreeMap;

/// Reference-form expressions use the first saved target rectangle's start
/// as their explicit origin, in both Cell8 and BIFF8.
pub(super) fn decode_formulas(
    sheet: &mut Sheet,
    context: &super::formula::FormulaContext<'_>,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    use super::formula::RuleFormulaKind;
    if let Some(group) = &mut sheet.data_validations {
        for rule in &mut group.rules {
            let Some(reference) = rule.references.ranges.first() else {
                continue;
            };
            let origin = reference.start();
            let context = super::formula::FormulaContext { origin, ..*context };
            attr(
                &mut rule.attributes,
                "binary_formula_reference_origin",
                origin,
                budget,
            )?;
            let list = rule.validation_type.as_deref() == Some("list");
            for (index, formula) in [&mut rule.binary_formula1, &mut rule.binary_formula2]
                .into_iter()
                .enumerate()
            {
                if let Some(formula) = formula {
                    decode_formula(
                        formula,
                        &context,
                        RuleFormulaKind::Validation {
                            list_formula1: list && index == 0,
                        },
                        &mut rule.attributes,
                        &format!("binary_formula_{index}_decode_error"),
                        budget,
                    )?;
                }
            }
        }
    }
    Ok(())
}

fn decode_formula(
    formula: &mut BinaryRuleFormula,
    context: &super::formula::FormulaContext<'_>,
    kind: super::formula::RuleFormulaKind,
    attributes: &mut BTreeMap<String, String>,
    error_key: &str,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    budget.time()?;
    if formula.token_bytes_hex.is_empty() {
        return Ok(());
    }
    let tokens = hex::decode(&formula.token_bytes_hex)
        .map_err(|_| malformed("invalid retained rule formula token hex"))?;
    match super::formula::decode_rule_with_context(&tokens, &[], context, kind) {
        Ok(decoded) => {
            budget.text(&decoded.expression)?;
            formula.decoded_formula = Some(decoded.expression);
        }
        Err(message) => {
            formula.decoded_formula = None;
            attr(attributes, error_key, message, budget)?;
        }
    }
    Ok(())
}

pub(super) fn extract(
    records: &[Record<'_>],
    stream: &[u8],
    stream_name: &str,
    cell8: bool,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    let mut nested_depth = 0usize;
    let mut index = 0usize;
    while index < records.len() {
        budget.time()?;
        let first = records[index];
        if nested_depth > 0 {
            match first.id {
                0x0809 => nested_depth += 1,
                0x000a => nested_depth -= 1,
                _ => {}
            }
            index += 1;
            continue;
        }
        if first.id == 0x0809 {
            nested_depth = 1;
            index += 1;
            continue;
        }
        if !matches!(first.id, 0x01b2 | 0x01be) {
            index += 1;
            continue;
        }
        let chain = rule_chain(records, index, cell8, budget)?;
        index += chain.len();
        let payload = joined_payload(chain, budget)?;
        let record = Record {
            data: &payload,
            ..first
        };
        match record.id {
            0x01b2 => {
                if sheet.data_validations.is_some() {
                    return Err(malformed("duplicate DVal in worksheet"));
                }
                let mut header = validation_header(record, stream, stream_name, budget)?;
                header.binary_additional_sources =
                    chain_evidence(&chain[1..], stream, stream_name, budget)?;
                sheet.data_validations = Some(header);
            }
            0x01be => {
                let validations = sheet
                    .data_validations
                    .as_mut()
                    .ok_or_else(|| malformed("Dv has no preceding DVal"))?;
                let mut rule = validation_rule(record, chain, stream, stream_name, cell8, budget)?;
                rule.binary_additional_sources =
                    chain_evidence(&chain[1..], stream, stream_name, budget)?;
                for formula in [&mut rule.binary_formula1, &mut rule.binary_formula2]
                    .into_iter()
                    .flatten()
                {
                    formula.binary_additional_sources =
                        chain_evidence(&chain[1..], stream, stream_name, budget)?;
                }
                validations.rules.push(rule);
            }
            _ => unreachable!(),
        }
    }
    if let Some(validations) = &sheet.data_validations {
        if validations.declared_count != Some(validations.rules.len() as u32) {
            return Err(malformed("DVal count does not match its Dv records"));
        }
    }
    Ok(())
}

fn rule_chain<'a, 'b>(
    records: &'b [Record<'a>],
    index: usize,
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<&'b [Record<'a>], PackageError> {
    let continuation = 0x003c;
    let mut end = index + 1;
    while records
        .get(end)
        .is_some_and(|record| record.id == continuation)
    {
        budget.time()?;
        if cell8 {
            return Err(super::unsupported(
                "Cell8 rule continuation layout is not established",
            ));
        }
        end += 1;
    }
    if records
        .get(end)
        .is_some_and(|record| matches!(record.id, 0x003c | 0x087f) && record.id != continuation)
    {
        return Err(malformed(
            "rule has an incompatible continuation record type",
        ));
    }
    Ok(&records[index..end])
}

fn joined_payload(
    records: &[Record<'_>],
    budget: &mut Budget<'_>,
) -> Result<Vec<u8>, PackageError> {
    let mut size = 0usize;
    for record in records {
        size = size
            .checked_add(record.data.len())
            .ok_or_else(|| malformed("rule continuation size overflow"))?;
        crate::limits::Limits::check(
            "legacy logical rule bytes",
            size as u64,
            budget.limits.max_part_bytes,
        )?;
    }
    let mut bytes = Vec::with_capacity(size);
    for record in records {
        budget.time()?;
        bytes.extend_from_slice(record.data);
    }
    Ok(bytes)
}

fn chain_evidence(
    records: &[Record<'_>],
    stream: &[u8],
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<Vec<BinaryRecordEvidence>, PackageError> {
    records
        .iter()
        .map(|record| evidence(*record, stream, stream_name, budget))
        .collect()
}

fn evidence(
    record: Record<'_>,
    stream: &[u8],
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<BinaryRecordEvidence, PackageError> {
    budget.metadata_item()?;
    budget.text(stream_name)?;
    let low = read_u16(stream, record.offset + 2)?;
    let physical_size = if record.header_size() == 6 {
        usize::from(low & 0x7fff) | (usize::from(read_u16(stream, record.offset + 4)?) << 15)
    } else {
        usize::from(low)
    };
    let end = record
        .offset
        .checked_add(record.header_size())
        .and_then(|n| n.checked_add(physical_size))
        .ok_or_else(|| malformed("rule source offset overflow"))?;
    let bytes = stream
        .get(record.offset..end)
        .ok_or_else(|| malformed("rule source lies outside stream"))?;
    Ok(BinaryRecordEvidence {
        stream: stream_name.to_owned(),
        offset: record.offset as u64,
        record_id: record.id,
        raw_hex: budget.hex(bytes)?,
        raw_offset: None,
    })
}

fn attr(
    attributes: &mut BTreeMap<String, String>,
    key: &str,
    value: impl ToString,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    budget.metadata_item()?;
    let value = value.to_string();
    budget.text(key)?;
    budget.text(&value)?;
    attributes.insert(key.to_owned(), value);
    Ok(())
}

fn range(bytes: &[u8], at: usize, cell8: bool) -> Result<CellRange, PackageError> {
    let width = if cell8 { 4 } else { 2 };
    let first_row = if cell8 {
        read_u32(bytes, at)?
    } else {
        u32::from(read_u16(bytes, at)?)
    };
    let last_row = if cell8 {
        read_u32(bytes, at + width)?
    } else {
        u32::from(read_u16(bytes, at + width)?)
    };
    let first_column = u32::from(read_u16(bytes, at + width * 2)?);
    let last_column = u32::from(read_u16(bytes, at + width * 2 + 2)?);
    if first_column >= if cell8 { 16384 } else { 256 }
        || last_column >= if cell8 { 16384 } else { 256 }
    {
        return Err(malformed("BIFF8 rule column outside its grid"));
    }
    CellRange::new(
        CellAddress::from_zero_based(first_row, first_column)
            .map_err(|_| malformed("invalid rule range start"))?,
        CellAddress::from_zero_based(last_row, last_column)
            .map_err(|_| malformed("invalid rule range end"))?,
    )
    .map_err(|_| malformed("reversed rule range"))
}

fn ranges(
    bytes: &[u8],
    at: usize,
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<RuleRanges, PackageError> {
    let count = usize::from(read_u16(bytes, at)?);
    if count == 0 {
        return Err(malformed("rule range list is empty"));
    }
    let expected = at
        .checked_add(2)
        .and_then(|n| n.checked_add(count * if cell8 { 12 } else { 8 }))
        .ok_or_else(|| malformed("rule ranges size overflow"))?;
    exact(bytes, expected, "rule range list")?;
    let mut ranges = Vec::new();
    for index in 0..count {
        budget.metadata_item()?;
        ranges.push(range(
            bytes,
            at + 2 + index * if cell8 { 12 } else { 8 },
            cell8,
        )?);
    }
    Ok(RuleRanges {
        sqref: None,
        ranges,
        invalid_references: Vec::new(),
    })
}

fn binary_formula(
    tokens: &[u8],
    record: Record<'_>,
    stream: &[u8],
    stream_name: &str,
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<BinaryRuleFormula, PackageError> {
    budget.metadata_item()?;
    // This deliberately narrow decoder excludes every reference/name token;
    // no uncertain rule origin is used to manufacture an A1 expression.
    let decoded_formula = if cell8 {
        None
    } else {
        super::formula::decode_rule_constants(tokens).ok()
    };
    if let Some(expression) = &decoded_formula {
        budget.text(expression)?;
    }
    Ok(BinaryRuleFormula {
        token_bytes_hex: budget.hex(tokens)?,
        extra_bytes_hex: None,
        decoded_formula,
        source_record: evidence(record, stream, stream_name, budget)?,
        binary_additional_sources: Vec::new(),
    })
}

fn comparison(value: u32) -> Option<&'static str> {
    [
        "between",
        "notBetween",
        "equal",
        "notEqual",
        "greaterThan",
        "lessThan",
        "greaterThanOrEqual",
        "lessThanOrEqual",
    ]
    .get(value as usize)
    .copied()
}

fn validation_header(
    record: Record<'_>,
    stream: &[u8],
    stream_name: &str,
    budget: &mut Budget<'_>,
) -> Result<DataValidations, PackageError> {
    budget.metadata_item()?;
    exact(record.data, 18, "DVal")?;
    let flags = read_u16(record.data, 0)?;
    let mut attributes = BTreeMap::new();
    attr(
        &mut attributes,
        "biff_flags",
        format!("0x{flags:04x}"),
        budget,
    )?;
    attr(
        &mut attributes,
        "biff_input_window_closed",
        flags & 1 != 0,
        budget,
    )?;
    attr(
        &mut attributes,
        "biff_dropdown_object_id",
        read_u32(record.data, 10)? as i32,
        budget,
    )?;
    budget.text(stream_name)?;
    Ok(DataValidations {
        source_part: stream_name.to_owned(),
        disable_prompts: None,
        x_window: Some(read_u32(record.data, 2)?),
        y_window: Some(read_u32(record.data, 6)?),
        declared_count: Some(read_u32(record.data, 14)?),
        attributes,
        rules: Vec::new(),
        other_elements: Vec::new(),
        binary_source: Some(evidence(record, stream, stream_name, budget)?),
        binary_additional_sources: Vec::new(),
    })
}

fn validation_rule(
    record: Record<'_>,
    chain: &[Record<'_>],
    stream: &[u8],
    stream_name: &str,
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<DataValidation, PackageError> {
    budget.metadata_item()?;
    let bytes = record.data;
    let flags = read_u32(bytes, 0)?;
    let kind = flags & 15;
    let mut chunks = strings::Chunks::new(chain.iter().map(|record| record.data).collect());
    chunks.dword()?;
    // Keep NUL placeholder strings and empty strings exactly as saved. They
    // must not become an absent prompt/error value in the source model.
    let prompt_title = chunks.string(cell8, false, false, budget)?;
    let error_title = chunks.string(cell8, false, false, budget)?;
    let prompt = chunks.string(cell8, false, false, budget)?;
    let error = chunks.string(cell8, false, false, budget)?;
    let mut at = bytes.len() - chunks.remaining();
    let first = validation_formula(bytes, &mut at, record, stream, stream_name, cell8, budget)?;
    let second = validation_formula(bytes, &mut at, record, stream, stream_name, cell8, budget)?;
    let references = ranges(bytes, at, cell8, budget)?;
    let mut attributes = BTreeMap::new();
    attr(
        &mut attributes,
        "biff_flags",
        format!("0x{flags:08x}"),
        budget,
    )?;
    attr(&mut attributes, "biff_validation_type", kind, budget)?;
    attr(
        &mut attributes,
        "biff_error_style",
        (flags >> 4) & 7,
        budget,
    )?;
    attr(
        &mut attributes,
        "biff_string_list_formula",
        flags & 0x80 != 0,
        budget,
    )?;
    attr(
        &mut attributes,
        "biff_ime_mode",
        (flags >> 10) & 255,
        budget,
    )?;
    attr(
        &mut attributes,
        "biff_comparison_operator",
        (flags >> 20) & 15,
        budget,
    )?;
    Ok(DataValidation {
        references,
        validation_type: [
            "none",
            "whole",
            "decimal",
            "list",
            "date",
            "time",
            "textLength",
            "custom",
        ]
        .get(kind as usize)
        .map(|v| (*v).to_owned()),
        operator: if matches!(kind, 0 | 3 | 7) {
            None
        } else {
            comparison((flags >> 20) & 15).map(str::to_owned)
        },
        error_style: ["stop", "warning", "information"]
            .get(((flags >> 4) & 7) as usize)
            .map(|v| (*v).to_owned()),
        ime_mode: match (flags >> 10) & 255 {
            0 => Some("noControl"),
            1 => Some("on"),
            2 => Some("off"),
            4 => Some("hiragana"),
            5 => Some("fullKatakana"),
            6 => Some("halfKatakana"),
            7 => Some("fullAlpha"),
            8 => Some("halfAlpha"),
            9 => Some("fullHangul"),
            10 => Some("halfHangul"),
            _ => None,
        }
        .map(str::to_owned),
        allow_blank: Some(flags & 0x100 != 0),
        show_drop_down: if kind == 3 {
            Some(flags & 0x200 != 0)
        } else {
            None
        },
        show_input_message: Some(flags & 0x40000 != 0),
        show_error_message: Some(flags & 0x80000 != 0),
        prompt_title: Some(prompt_title),
        error_title: Some(error_title),
        prompt: Some(prompt),
        error: Some(error),
        formula1: None,
        formula2: None,
        attributes,
        other_elements: Vec::new(),
        binary_formula1: Some(first),
        binary_formula2: Some(second),
        binary_source: Some(evidence(record, stream, stream_name, budget)?),
        binary_additional_sources: Vec::new(),
    })
}

fn validation_formula(
    bytes: &[u8],
    at: &mut usize,
    record: Record<'_>,
    stream: &[u8],
    stream_name: &str,
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<BinaryRuleFormula, PackageError> {
    let count = usize::from(read_u16(bytes, *at)?);
    // The next two bytes are undefined, not part of rgce; complete source
    // evidence retains them without assuming the common 0x3fe0 value.
    read_u16(bytes, *at + 2)?;
    let start = *at + 4;
    let end = start
        .checked_add(count)
        .ok_or_else(|| malformed("Dv formula length overflow"))?;
    let tokens = bytes
        .get(start..end)
        .ok_or_else(|| malformed("truncated Dv formula"))?;
    *at = end;
    binary_formula(tokens, record, stream, stream_name, cell8, budget)
}
