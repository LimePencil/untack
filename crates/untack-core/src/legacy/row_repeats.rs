//! Cell8 compressed row intervals. Source bytes keep their physical coordinates.
use super::*;
use formula::RepeatedSharedExpression;
use serde::Serialize;
use std::io::{self, Write};

pub(super) const TEXT_METHOD: &str = "cell8_repeated_ordinary_a1_token_decode";
const TEXT_ASSUMPTION: &str = "Canonical ordinary A1 text reconstructed from unchanged physical formula tokens at a repeated destination; stored Ref/Area coordinates and dollar flags are retained without rebasing. This is not evaluation or a calculation-origin claim; repetition records remain in cell.derived.";

pub(super) const SHARED_TEXT_METHOD: &str = "cell8_repeated_shared_a1_token_decode";
const SHARED_TEXT_ASSUMPTION: &str = "Canonical shared formula text uses the requested cell coordinate for display. The saved result and FORMULA record come from the physical source row; the shared header identifies those source tokens.";

pub(super) const ARRAY_TEXT_METHOD: &str = "cell8_repeated_array_token_decode";
const ARRAY_TEXT_ASSUMPTION: &str = "Canonical array text uses the saved group anchor for references. The physical source row supplies the saved result and FORMULA record. Text does not establish destination group membership.";

pub(super) enum FormulaSource<'a> {
    Ordinary,
    Array,
    Shared(RepeatedSharedExpression<'a>),
}
type FormulaSources<'a> = BTreeMap<u64, FormulaSource<'a>>;

#[derive(Default)]
pub(super) struct SourceContext<'a> {
    pub active_row: Option<u32>,
    pub formulas: FormulaSources<'a>,
}

#[derive(Clone, Copy)]
enum RepeatedText<'a> {
    Withhold,
    KeepProvenance,
    AddProvenance,
    Array,
    Shared(RepeatedSharedExpression<'a>),
}

struct CopyPlan<'a> {
    address: CellAddress,
    usage: (u64, u64),
    text: RepeatedText<'a>,
}

fn repeated_text<'a>(cell: &Cell, sources: &FormulaSources<'a>) -> RepeatedText<'a> {
    let Some(source) = &cell.binary_source else {
        return RepeatedText::Withhold;
    };
    if source.record_id != 6 {
        return RepeatedText::Withhold;
    }
    match sources.get(&source.offset) {
        Some(FormulaSource::Array)
            if cell
                .formula
                .as_ref()
                .and_then(|formula| formula.derived_expression.as_ref())
                .is_some_and(|expression| expression.provenance.method == ARRAY_TEXT_METHOD) =>
        {
            RepeatedText::KeepProvenance
        }
        Some(FormulaSource::Array) => RepeatedText::Array,
        Some(FormulaSource::Shared(expression)) => RepeatedText::Shared(*expression),
        Some(FormulaSource::Ordinary)
            if let Some(formula) = &cell.formula
                && formula.kind == FormulaKind::Normal
                && let Some(derived) = &formula.derived_expression
                && !formula.attributes.keys().any(|key| {
                    membership_attribute(key) || key.starts_with("binary_repeat_source_")
                }) =>
        {
            if derived.provenance.method == TEXT_METHOD {
                RepeatedText::KeepProvenance
            } else {
                RepeatedText::AddProvenance
            }
        }
        _ => RepeatedText::Withhold,
    }
}

fn group_projection(
    expression: String,
    method: &str,
    assumption: &str,
    budget: &mut Budget<'_>,
) -> Result<DerivedContent, PackageError> {
    for field in [expression.as_str(), method, "1", assumption] {
        Limits::check(
            "individual string bytes",
            field.len() as u64,
            budget.limits.max_string_bytes,
        )?;
    }
    let derived = DerivedContent {
        kind: "binary_formula_expression".into(),
        value: serde_json::Value::String(expression),
        provenance: DerivationProvenance {
            method: method.into(),
            version: Some("1".into()),
            sources: Vec::new(),
            assumptions: vec![assumption.into()],
        },
    };
    charge_copy(copy_usage(&derived)?, budget)?;
    Ok(derived)
}

fn array_text(source: &Cell) -> Option<String> {
    let formula = source.formula.as_ref()?;
    if formula.kind == FormulaKind::Array && formula.range.is_some() {
        return formula.derived_expression_text().map(str::to_owned);
    }
    None
}

// Count a conservative serialized upper bound before allocating a retained copy.
// No intermediate JSON tree/string is built. Counting structural bytes also
// bounds otherwise cheap-looking expansions of empty cells and metadata maps.
#[derive(Default)]
struct CopySize {
    bytes: u64,
}
impl Write for CopySize {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes = self
            .bytes
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| io::Error::other("row copy size overflow"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[derive(Default)]
struct CopyStructures {
    items: u64,
}
impl serde_json::ser::Formatter for &mut CopyStructures {
    fn begin_object<W: ?Sized + Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.items += 1;
        writer.write_all(b"{")
    }
    fn begin_array_value<W: ?Sized + Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.items += 1;
        if first {
            Ok(())
        } else {
            writer.write_all(b",")
        }
    }
}
fn copy_usage(value: &impl Serialize) -> Result<(u64, u64), PackageError> {
    let mut size = CopySize::default();
    let mut structures = CopyStructures::default();
    value
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut size,
            &mut structures,
        ))
        .map_err(|_| malformed("cannot measure repeated row copy"))?;
    Ok((size.bytes, structures.items))
}
fn charge_copy(usage: (u64, u64), budget: &mut Budget<'_>) -> Result<(), PackageError> {
    budget.text_bytes = budget
        .text_bytes
        .checked_add(usage.0)
        .ok_or_else(|| malformed("row copy text counter overflow"))?;
    Limits::check(
        "decoded model text bytes",
        budget.text_bytes,
        budget.limits.max_decoded_text_bytes,
    )?;
    budget.metadata_items = budget
        .metadata_items
        .checked_add(usage.1)
        .ok_or_else(|| malformed("row copy metadata counter overflow"))?;
    Limits::check(
        "metadata items",
        budget.metadata_items,
        budget.limits.max_metadata_items,
    )?;
    budget.time()
}

fn source_membership_kind(formula: &Formula) -> Option<&'static str> {
    match formula.kind {
        FormulaKind::Shared => Some("shared"),
        FormulaKind::Array => Some("array"),
        FormulaKind::DataTable => Some("data_table"),
        _ => None,
    }
}

fn membership_attribute(key: &str) -> bool {
    key.starts_with("binary_group_") || key.starts_with("binary_table_")
}

pub(super) const SOURCE_FORMULA_KIND: &str = "binary_repeat_source_formula_kind";

fn retain_source_membership(formula: &mut Formula, destination: CellAddress) {
    let Some(kind) = source_membership_kind(formula) else {
        return;
    };
    let in_group = matches!(formula.kind, FormulaKind::Array | FormulaKind::DataTable)
        && formula
            .range
            .is_some_and(|range| range.contains(destination));
    if !formula.attributes.contains_key(SOURCE_FORMULA_KIND) {
        // These attributes describe the original FORMULA and its linked header.
        // A repeat chain keeps the same physical source.
        formula.attributes = std::mem::take(&mut formula.attributes)
            .into_iter()
            .map(|(key, value)| {
                let key = if membership_attribute(&key) {
                    key.replacen("binary_", "binary_repeat_source_", 1)
                } else {
                    key
                };
                (key, value)
            })
            .collect();
        formula
            .attributes
            .insert(SOURCE_FORMULA_KIND.into(), kind.into());
        if let Some(reference) = &formula.reference {
            formula.attributes.insert(
                "binary_repeat_source_formula_reference".into(),
                reference.clone(),
            );
        }
        if let Some(range) = formula.range {
            formula.attributes.insert(
                "binary_repeat_source_formula_range".into(),
                range.to_string(),
            );
        }
    }
    if !in_group {
        formula.kind = FormulaKind::Unknown;
        formula.reference = None;
        formula.range = None;
    }
}

pub(super) fn expand(
    record: Record<'_>,
    stream: &[u8],
    stream_name: &str,
    cells: &mut BTreeMap<CellAddress, Cell>,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    sources: &mut SourceContext<'_>,
) -> Result<(), PackageError> {
    exact(record.data, 8, "Cell8 row repetition")?;
    let first = read_u32(record.data, 0)?;
    let last = read_u32(record.data, 4)?;
    if first > last || last >= crate::address::MAX_ROWS {
        return Err(malformed("Cell8 row repetition range is invalid"));
    }
    if first == last {
        return Ok(());
    }
    let source_row = first + 1;
    let end_row = last + 1;
    let start = CellAddress::new(source_row, 1).unwrap();
    let end = CellAddress::new(source_row, crate::address::MAX_COLUMNS).unwrap();
    let destination_start = CellAddress::new(source_row + 1, 1).unwrap();
    let destination_end = CellAddress::new(end_row, crate::address::MAX_COLUMNS).unwrap();
    if cells
        .range(destination_start..=destination_end)
        .next()
        .is_some()
        || sheet
            .rows
            .iter()
            .any(|row| source_row < row.row && row.row <= end_row)
    {
        return Err(malformed(
            "Cell8 row repetition overlaps stored destination rows",
        ));
    }
    if sources.active_row != Some(source_row) {
        budget.metadata_item()?;
        let message = format!(
            "Cell8 row repetition at Workbook byte {} names inactive source row {source_row} through row {end_row}; raw_hex={}",
            record.offset,
            hex::encode(&stream[record.byte_range()])
        );
        budget.text(&message)?;
        budget.text(stream_name)?;
        let mut diagnostic = Diagnostic::new(INACTIVE_ROW_REPEAT, Severity::Warning, message);
        diagnostic.part = Some(stream_name.into());
        sheet.diagnostics.push(diagnostic);
        return Ok(());
    }
    let addresses: Vec<_> = cells
        .range(start..=end)
        .map(|(address, _)| *address)
        .collect();
    let source_metadata = sheet.rows.iter().rposition(|row| row.row == source_row);
    let count = u64::from(last - first);
    Limits::check(
        "cells",
        budget
            .cells
            .saturating_add(count.saturating_mul(addresses.len() as u64)),
        budget.limits.max_cells,
    )?;
    if source_metadata.is_some() {
        Limits::check(
            "row metadata records",
            sheet.rows.len() as u64 + count,
            budget.limits.max_cells,
        )?;
    }
    let raw = &stream[record.byte_range()];
    let evidence = DerivedContent {
        kind: "binary_row_repetition".into(),
        value: serde_json::json!({
            "source_row": source_row, "last_row": end_row,
            "stream": stream_name, "offset": record.offset, "record_id": record.id,
            "raw_hex": budget.hex(raw)?,
        }),
        provenance: DerivationProvenance {
            method: "cell8_stored_row_repetition".into(), version: Some("1".into()),
            sources: Vec::new(),
            assumptions: vec!["The inclusive interval reuses the source row's stored cells; original cell bytes retain their source coordinates".into()],
        },
    };
    let plans: Vec<_> = addresses
        .into_iter()
        .map(|address| {
            let source = &cells[&address];
            let text = repeated_text(source, &sources.formulas);
            let text_usage = if matches!(text, RepeatedText::AddProvenance) {
                // Count the added strings/structure before cloning; the existing
                // source expression itself is already included in copy_usage.
                for string in [TEXT_METHOD, "1", TEXT_ASSUMPTION] {
                    Limits::check(
                        "individual string bytes",
                        string.len() as u64,
                        budget.limits.max_string_bytes,
                    )?;
                }
                copy_usage(&(TEXT_METHOD, "1", TEXT_ASSUMPTION))?
            } else {
                (0, 0)
            };
            // Extra fixed allowance covers the destination address and formula notice.
            let membership_bytes = source
                .formula
                .as_ref()
                .filter(|formula| {
                    source_membership_kind(formula).is_some()
                        && !formula.attributes.contains_key(SOURCE_FORMULA_KIND)
                })
                .map_or(0, |formula| {
                    // Three source-membership keys and longer names for the
                    // source group/table attributes, charged before cloning.
                    256 + 14
                        * formula
                            .attributes
                            .keys()
                            .filter(|key| membership_attribute(key))
                            .count() as u64
                });
            let (bytes, items) = copy_usage(&(source, &evidence))?;
            Ok(CopyPlan {
                address,
                usage: (
                    bytes + 256 + membership_bytes + text_usage.0,
                    items + 1 + text_usage.1,
                ),
                text,
            })
        })
        .collect::<Result<_, PackageError>>()?;
    let mut metadata = source_metadata.map(|index| sheet.rows[index].clone());
    let metadata_usage = if let Some(row) = &mut metadata {
        row.attributes
            .insert("binary_repeat_source_row".into(), source_row.to_string());
        row.attributes.insert(
            "binary_repeat_record_offset".into(),
            record.offset.to_string(),
        );
        row.attributes
            .insert("binary_repeat_record_hex".into(), hex::encode(raw));
        Some(copy_usage(row)?)
    } else {
        None
    };
    for row in source_row + 1..=end_row {
        budget.time()?;
        if let (Some(metadata), Some(usage)) = (&metadata, metadata_usage) {
            charge_copy(usage, budget)?;
            let mut repeated = metadata.clone();
            repeated.row = row;
            sheet.rows.push(repeated);
        }
        for plan in &plans {
            budget.cell()?;
            charge_copy(plan.usage, budget)?;
            let address = CellAddress::new(row, plan.address.column()).unwrap();
            let source = &cells[&plan.address];
            let projection = match plan.text {
                RepeatedText::Shared(expression) => expression.render(address).map(|text| {
                    group_projection(text, SHARED_TEXT_METHOD, SHARED_TEXT_ASSUMPTION, budget)
                }),
                RepeatedText::Array => array_text(source).map(|text| {
                    group_projection(text, ARRAY_TEXT_METHOD, ARRAY_TEXT_ASSUMPTION, budget)
                }),
                _ => None,
            }
            .transpose()?;
            let mut cell = source.clone();
            cell.address = address;
            if let Some(formula) = &mut cell.formula {
                retain_source_membership(formula, cell.address);
                match (plan.text, projection) {
                    (RepeatedText::KeepProvenance, _) => {}
                    (RepeatedText::AddProvenance, _) => {
                        let derived = formula.derived_expression.as_mut().unwrap();
                        derived.provenance.method = TEXT_METHOD.into();
                        derived.provenance.version = Some("1".into());
                        derived.provenance.assumptions.push(TEXT_ASSUMPTION.into());
                    }
                    (RepeatedText::Shared(_) | RepeatedText::Array, Some(derived)) => {
                        formula.derived_expression = Some(derived);
                        formula.attributes.remove("expression_decode_error");
                    }
                    (RepeatedText::Withhold | RepeatedText::Shared(_) | RepeatedText::Array, _) => {
                        formula.derived_expression = None;
                        formula.attributes.insert("expression_decode_error".into(),
                            "Cell8 repeated-row formula location semantics are unresolved; original tokens and saved cache are retained".into());
                    }
                }
            }
            cell.derived.push(evidence.clone());
            cells.insert(cell.address, cell);
        }
    }
    sources.active_row = Some(end_row);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_formula_source_membership_is_budgeted_before_cloning() {
        let mut source = Cell::new(CellAddress::new(1, 1).unwrap(), StoredCell::default());
        source.formula = Some(Box::new(Formula {
            kind: FormulaKind::Shared,
            reference: Some("A1:A2".into()),
            range: Some("A1:A2".parse().unwrap()),
            attributes: BTreeMap::from([
                ("binary_group_anchor".into(), "A1".into()),
                ("binary_group_tokens_hex".into(), "1e0100".into()),
                ("binary_group_record_id".into(), "0x04bc".into()),
                ("binary_group_record_offset".into(), "100".into()),
                ("binary_group_members".into(), "1".into()),
                ("binary_group_flags".into(), "256".into()),
                ("binary_group_declared_uses".into(), "1".into()),
            ]),
            ..Default::default()
        }));
        let raw = [0x02, 0xb0, 8, 0, 0, 0, 0, 0, 1, 0, 0, 0];
        let record = Record {
            id: 0xb002,
            offset: 0,
            header_size: 4,
            data: &raw[4..],
        };
        let run = |limits: &Limits| {
            let mut cells = BTreeMap::from([(source.address, source.clone())]);
            let mut sheet = Sheet::new("s", "s", 0, "Workbook");
            let mut budget = Budget {
                limits,
                started: Instant::now(),
                text_bytes: 0,
                cells: 1,
                metadata_items: 0,
            };
            let result = expand(
                record,
                &raw,
                "Workbook",
                &mut cells,
                &mut sheet,
                &mut budget,
                &mut SourceContext {
                    active_row: Some(1),
                    ..Default::default()
                },
            );
            (result, cells, budget.text_bytes, budget.metadata_items)
        };
        let (result, cells, bytes, items) = run(&Limits::default());
        result.unwrap();
        let repeated = &cells[&CellAddress::new(2, 1).unwrap()];
        assert_eq!(
            repeated.formula.as_ref().unwrap().kind,
            FormulaKind::Unknown
        );
        assert!(bytes >= serde_json::to_vec(repeated).unwrap().len() as u64);
        for limits in [
            Limits {
                max_decoded_text_bytes: bytes - 1,
                ..Limits::default()
            },
            Limits {
                max_metadata_items: items - 1,
                ..Limits::default()
            },
        ] {
            let (result, cells, _, _) = run(&limits);
            assert!(result.is_err());
            assert_eq!(cells.len(), 1);
            assert_eq!(cells[&source.address], source);
        }
    }

    #[test]
    fn repeated_rich_text_copies_charge_text_and_nested_metadata_before_cloning() {
        let source = Cell::new(
            CellAddress::new(1, 1).unwrap(),
            StoredCell {
                storage_type: CellStorageType::String,
                value: Some(CellValue::String("repeat 漢字".into())),
                rich_text: Some(Box::new(RichText {
                    source_part: "Workbook".into(),
                    binary_metadata: vec![RichTextProperty {
                        name: "binary_string_source".into(),
                        attributes: BTreeMap::from([("source_hex".into(), "abcd".repeat(100))]),
                        ..Default::default()
                    }],
                    runs: vec![RichTextRun {
                        source_text: "repeat 漢字".into(),
                        text: "repeat 漢字".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                })),
                ..Default::default()
            },
        );
        let raw = [0x02, 0xb0, 8, 0, 0, 0, 0, 0, 2, 0, 0, 0];
        let record = Record {
            id: 0xb002,
            offset: 0,
            header_size: 4,
            data: &raw[4..],
        };
        let run = |limits: &Limits| {
            let mut cells = BTreeMap::from([(source.address, source.clone())]);
            let mut sheet = Sheet::new("s", "s", 0, "Workbook");
            let mut budget = Budget {
                limits,
                started: Instant::now(),
                text_bytes: 0,
                cells: 1,
                metadata_items: 0,
            };
            let result = expand(
                record,
                &raw,
                "Workbook",
                &mut cells,
                &mut sheet,
                &mut budget,
                &mut SourceContext {
                    active_row: Some(1),
                    ..Default::default()
                },
            );
            (result, cells, budget.text_bytes, budget.metadata_items)
        };
        let (result, cells, bytes, items) = run(&Limits::default());
        result.unwrap();
        assert_eq!(cells.len(), 3);
        assert_eq!(
            cells[&CellAddress::new(3, 1).unwrap()].stored.rich_text,
            source.stored.rich_text
        );
        assert!(bytes > 800);
        assert!(items > 4);
        for limits in [
            Limits {
                max_decoded_text_bytes: bytes - 1,
                ..Limits::default()
            },
            Limits {
                max_metadata_items: items - 1,
                ..Limits::default()
            },
        ] {
            let (result, cells, _, _) = run(&limits);
            assert!(result.is_err());
            assert!(cells.len() < 3);
        }
    }
}
