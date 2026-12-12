//! OOXML worksheet decoding and stored cell evidence.

use super::strings::{
    SharedString, count_rich_text, record_rich_text, rich_text, rich_text_evidence,
    rich_text_projection,
};
use super::styles::{
    BaseNumberFormat, NumberFormatIndex, WorkbookStyles, base_number_format,
    resolve_inherited_formats,
};
use super::{
    Budget, Features, StyledBlankRetention, TIME_CHECK_INTERVAL, boolean, can_recover_part,
    cell_metadata, children, clone_raw, copied, copied_option, count_hint, counted_attributes,
    counted_attributes_if, diagnostic, drawing_text, extended_metadata, extensions,
    global_time_error, internal_target, malformed, mark, optional_bool, optional_uint, range,
    recover_optional_part, relationship, relationship_id, remaining_xml_limits, required_attr,
    scalar_text, shared_formulas, sheet_rules, simple_text, singleton, source, spreadsheet,
    standard_relationship, uint, vendor_extensions, xml_part,
};
use super::{canonical_runs::DeferredCells, inventory::inventory_xml};
use crate::address::{AddressError, CellAddress, CellRange, MAX_COLUMNS};
use crate::limits::Limits;
use crate::model::{
    CacheFreshness, CachedResult, Cell, CellStorageType, CellStyle, CellValue, ColumnMetadata,
    Comment, DerivationProvenance, DerivedContent, Diagnostic, FileHash, Formula, FormulaKind,
    Hyperlink, MergedRange, NumberFormatOrigin, RawValue, RowMetadata, Severity, Sheet, StoredCell,
    Styles, UnattachedComment,
};
use crate::package::{Package, PackageError};
use crate::xml::{
    PlainMergeRun, PlainStyledBlank, PlainStyledBlankSpan, ProjectedBlank, XmlError, XmlNode,
    parse_worksheet_with_observer, parse_xml_rows,
};
use std::{borrow::Cow, collections::BTreeSet};

/// A cell's source identity, materialized only when a diagnostic needs it.
#[derive(Clone, Copy)]
struct Citation<'a> {
    hash: &'a FileHash,
    sheet_id: &'a str,
    part: &'a str,
    address: CellAddress,
}

impl Citation<'_> {
    fn warning(
        self,
        diagnostics: &mut Vec<Diagnostic>,
        budget: &mut Budget<'_>,
        code: &str,
        message: &str,
    ) -> Result<(), PackageError> {
        diagnostic(
            diagnostics,
            budget,
            code,
            message,
            self.part,
            Some(source(self.hash, self.sheet_id, self.address)),
            Severity::Warning,
        )
    }
}

fn parse_raw(node: &XmlNode, budget: &mut Budget<'_>) -> Result<RawValue, PackageError> {
    match singleton(node, "v")? {
        None => Ok(RawValue::Missing),
        Some(value) => {
            let text = simple_text(value)?;
            if text.is_empty() {
                Ok(RawValue::Empty)
            } else {
                Ok(RawValue::Text(copied(text, budget)?))
            }
        }
    }
}

fn storage_type(value: Option<&str>) -> CellStorageType {
    match value {
        None | Some("n") => CellStorageType::Number,
        Some("str") => CellStorageType::String,
        Some("s") => CellStorageType::SharedString,
        Some("inlineStr") => CellStorageType::InlineString,
        Some("b") => CellStorageType::Boolean,
        Some("e") => CellStorageType::Error,
        Some("d") => CellStorageType::Date,
        _ => CellStorageType::Unknown,
    }
}

struct CellValueSource<'a> {
    kind: CellStorageType,
    type_attribute: Option<&'a str>,
    raw: &'a RawValue,
    inline: Option<&'a XmlNode>,
    shared_string: Option<&'a SharedString>,
}

fn typed_value(
    value: CellValueSource<'_>,
    budget: &mut Budget<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    features: &mut Features,
    citation: Citation<'_>,
) -> Result<Option<CellValue>, PackageError> {
    let CellValueSource {
        kind,
        type_attribute,
        raw,
        inline,
        shared_string,
    } = value;
    let part = citation.part;
    let text = raw.as_text();
    let value = match kind {
        CellStorageType::InlineString => {
            match inline {
                Some(inline) => {
                    let text = rich_text(inline, budget.limits.max_string_bytes)?;
                    budget.text(&text)?;
                    Some(CellValue::String(text))
                }
                // CT_Cell permits an absent inline string, as in styled blank
                // cells written by Excel/LibreOffice. A stray scalar is kept
                // as unsupported evidence instead of inventing inline text.
                None if text.is_none_or(str::is_empty) => None,
                None => {
                    mark(features, "typed_values", part, true);
                    citation.warning(
                        diagnostics,
                        budget,
                        "inline_string_without_is",
                        "Inline-string cell has a scalar value without an is element; original scalar text is preserved without interpreting it as inline text",
                    )?;
                    Some(CellValue::Unsupported {
                        storage_type: copied_option(type_attribute, budget)?,
                        raw: copied_option(text, budget)?,
                    })
                }
            }
        }
        CellStorageType::String => text
            .map(|text| copied(text, budget).map(CellValue::String))
            .transpose()?,
        CellStorageType::SharedString => shared_string
            .map(|entry| copied(&entry.lexical_text, budget).map(CellValue::String))
            .transpose()?,
        CellStorageType::Number => match text {
            None | Some("") => None,
            Some(text) => match scalar_text(text).parse::<f64>() {
                Ok(number) if number.is_finite() => Some(CellValue::Number(number)),
                _ => {
                    mark(features, "typed_values", part, true);
                    citation.warning(
                        diagnostics,
                        budget,
                        "unsupported_numeric_value",
                        "Numeric text is invalid or non-finite; original text is preserved",
                    )?;
                    Some(CellValue::Unsupported {
                        storage_type: copied_option(type_attribute, budget)?,
                        raw: Some(copied(text, budget)?),
                    })
                }
            },
        },
        CellStorageType::Boolean => match text {
            None | Some("") => None,
            Some(text) => match boolean(scalar_text(text), "cell boolean") {
                Ok(value) => Some(CellValue::Boolean(value)),
                Err(_) => {
                    mark(features, "typed_values", part, true);
                    citation.warning(
                        diagnostics,
                        budget,
                        "invalid_boolean_value",
                        "Boolean text is invalid; the original type and scalar text are retained without coercion",
                    )?;
                    None
                }
            },
        },
        CellStorageType::Error => match text {
            None => None,
            Some(text) => {
                if ![
                    "#NULL!", "#DIV/0!", "#VALUE!", "#REF!", "#NAME?", "#NUM!", "#N/A",
                ]
                .contains(&text)
                {
                    citation.warning(
                        diagnostics,
                        budget,
                        "unknown_error_code",
                        "Unrecognized spreadsheet error text is preserved as an error",
                    )?;
                    mark(features, "typed_values", part, true);
                }
                Some(CellValue::Error(copied(text, budget)?))
            }
        },
        CellStorageType::Date => text
            .map(|text| copied(text, budget).map(CellValue::Date))
            .transpose()?,
        _ => {
            mark(features, "typed_values", part, true);
            citation.warning(
                diagnostics,
                budget,
                "unsupported_cell_storage_type",
                "Unknown cell storage type; original type and value are preserved",
            )?;
            Some(CellValue::Unsupported {
                storage_type: copied_option(type_attribute, budget)?,
                raw: copied_option(text, budget)?,
            })
        }
    };
    Ok(value)
}

struct CellInputs<'a> {
    hash: &'a FileHash,
    strings: &'a [SharedString],
    styles: &'a Styles,
    formats: &'a NumberFormatIndex<'a>,
    omit_default_shared_strings: bool,
}

fn escaped_formula_expression(
    text: &str,
    citation: Citation<'_>,
    budget: &mut Budget<'_>,
) -> Result<Option<DerivedContent>, PackageError> {
    let Some(decoded) = crate::xstring::decoded_if_complete(text) else {
        return Ok(None);
    };
    budget.metadata_item()?;
    budget.text(&decoded)?;
    budget.text(citation.hash.as_str())?;
    budget.text(citation.sheet_id)?;
    Ok(Some(DerivedContent {
        kind: copied("ooxml_formula_expression", budget)?,
        value: serde_json::Value::String(decoded),
        provenance: DerivationProvenance {
            method: copied("ooxml_formula_xstring", budget)?,
            version: Some(copied("1", budget)?),
            sources: vec![source(citation.hash, citation.sheet_id, citation.address)],
            assumptions: vec![copied(
                "SpreadsheetML formula text is decoded once as ST_Xstring. Saved values are not evaluated.",
                budget,
            )?],
        },
    }))
}

fn parse_cell(
    node: &XmlNode,
    citation: Citation<'_>,
    inputs: &CellInputs<'_>,
    budget: &mut Budget<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    features: &mut Features,
    inherited_style: bool,
) -> Result<Cell, PackageError> {
    let part = citation.part;
    let type_attribute = node.attr("t");
    let storage = storage_type(type_attribute);
    let formula_node = singleton(node, "f")?;
    let raw = parse_raw(node, budget)?;
    let inline = if storage == CellStorageType::InlineString {
        singleton(node, "is")?
    } else {
        None
    };
    let shared_string = if storage == CellStorageType::SharedString
        && let RawValue::Text(text) = &raw
    {
        let entry = scalar_text(text)
            .parse::<usize>()
            .map_err(|_| malformed(format!("invalid shared string index {text}")))
            .and_then(|index| {
                inputs.strings.get(index).ok_or_else(|| {
                    malformed(format!(
                        "shared string index {index} is outside {} records",
                        inputs.strings.len()
                    ))
                })
            });
        match entry {
            Ok(value) => Some(value),
            Err(cause) if can_recover_part(&cause, budget) => {
                mark(features, "typed_values", part, true);
                citation.warning(
                    diagnostics,
                    budget,
                    "unavailable_shared_string_value",
                    &cause.to_string(),
                )?;
                None
            }
            Err(cause) => return Err(cause),
        }
    } else {
        None
    };
    let mut typed = typed_value(
        CellValueSource {
            kind: storage,
            type_attribute,
            raw: &raw,
            inline,
            shared_string,
        },
        budget,
        diagnostics,
        features,
        citation,
    )?;
    if formula_node.is_none()
        && matches!(raw, RawValue::Missing)
        && storage == CellStorageType::Number
    {
        typed = Some(CellValue::Blank);
    }
    let source_text = if matches!(
        storage,
        CellStorageType::InlineString | CellStorageType::SharedString
    ) {
        match typed.as_ref() {
            Some(CellValue::String(text)) => Some(copied(text, budget)?),
            _ => None,
        }
    } else {
        None
    };
    if let Some(CellValue::String(text)) = &mut typed {
        let decoded = match storage {
            CellStorageType::InlineString if text.contains("_x") => inline
                .map(|inline| rich_text_projection(inline, budget.limits.max_string_bytes, true))
                .transpose()?,
            CellStorageType::SharedString => {
                shared_string.and_then(|entry| entry.decoded_text.clone())
            }
            CellStorageType::InlineString => None,
            _ => match crate::xstring::decode(text) {
                Cow::Borrowed(_) => None,
                Cow::Owned(decoded) => Some(decoded),
            },
        };
        if let Some(decoded) = decoded.filter(|decoded| *decoded != *text) {
            budget.decoded_text -= text.len() as u64;
            budget.text(&decoded)?;
            *text = decoded;
        }
    }
    let rich_text = match storage {
        CellStorageType::InlineString => inline
            .map(|inline| rich_text_evidence(inline, part, budget.limits.max_string_bytes))
            .transpose()?
            .flatten(),
        CellStorageType::SharedString => {
            if let Some(entry) = shared_string
                && let Some(rich) = entry.rich_text.as_deref()
            {
                count_rich_text(rich, budget)?;
                if !entry.source_nodes_recorded.replace(true) {
                    record_rich_text(rich, budget)?;
                }
                Some(rich.clone())
            } else {
                None
            }
        }
        _ => None,
    }
    .map(Box::new);
    if let Some(rich) = &rich_text {
        if storage == CellStorageType::InlineString {
            count_rich_text(rich, budget)?;
            record_rich_text(rich, budget)?;
        }
        mark(features, "rich_text_formatting", &rich.source_part, false);
        mark(features, "rich_text_formatting", part, false);
    }
    let mut cell = Cell::new(
        citation.address,
        StoredCell {
            storage_type: storage,
            type_attribute: copied_option(type_attribute, budget)?,
            raw_value: raw,
            source_text,
            rich_text,
            value: if formula_node.is_some() {
                None
            } else {
                typed.take()
            },
        },
    );
    cell.metadata = cell_metadata::cell_references(node, budget)?;
    if let Some(formula) = formula_node {
        mark(features, "formulas", part, false);
        mark(features, "formula_metadata", part, false);
        let kind = match formula.attr("t") {
            None | Some("normal") => FormulaKind::Normal,
            Some("shared") => FormulaKind::Shared,
            Some("array") => FormulaKind::Array,
            Some("dataTable") => FormulaKind::DataTable,
            _ => FormulaKind::Unknown,
        };
        if kind == FormulaKind::Unknown {
            mark(features, "formula_metadata", part, true);
            citation.warning(
                diagnostics,
                budget,
                "unknown_formula_type",
                "Unknown formula representation retained without interpretation",
            )?;
        }
        if kind == FormulaKind::Shared && formula.attr("si").is_none() {
            mark(features, "formula_metadata", part, true);
            citation.warning(
                diagnostics,
                budget,
                "shared_formula_missing_index",
                "Shared formula has no si attribute; no expression is invented",
            )?;
        }
        let reference = copied_option(formula.attr("ref"), budget)?;
        let formula_range = reference.as_deref().map(range).transpose()?;
        if cell.stored.storage_type == CellStorageType::InlineString {
            mark(features, "formula_metadata", part, true);
            citation.warning(
                diagnostics,
                budget,
                "formula_inline_string_unsupported",
                "Formula with inline-string storage is inconsistent with supported scalar caches; inline source text is retained and no saved result is invented",
            )?;
            typed = None;
        }
        if matches!(cell.stored.raw_value, RawValue::Missing) {
            typed = None;
        }
        let text = copied(simple_text(formula)?, budget)?;
        let has_expression = matches!(kind, FormulaKind::Normal | FormulaKind::Array)
            || (kind == FormulaKind::Shared && reference.is_some());
        let derived_expression = if budget.derive_formula_text && has_expression {
            escaped_formula_expression(&text, citation, budget)?
        } else {
            None
        };
        cell.formula = Some(Box::new(Formula {
            text,
            kind,
            type_attribute: copied_option(formula.attr("t"), budget)?,
            reference,
            range: formula_range,
            shared_index: optional_uint(formula, "si")?,
            attributes: counted_attributes(formula, budget)?,
            cache: CachedResult {
                raw: clone_raw(&cell.stored.raw_value, budget)?,
                value: typed,
                freshness: CacheFreshness::Unknown,
            },
            derived_expression,
        }));
    }
    let style_attribute = node.attr("s");
    let style_index = match style_attribute.map(|value| uint(value, "s")).transpose() {
        Ok(index) => index,
        Err(_) => {
            mark(features, "number_formats", part, true);
            citation.warning(
                diagnostics,
                budget,
                "invalid_cell_style_attribute",
                "Cell style attribute is invalid; original attribute is retained and no default or inherited number format is assigned",
            )?;
            cell.style = Some(CellStyle {
                style_index_attribute: copied_option(style_attribute, budget)?,
                ..CellStyle::default()
            });
            return Ok(cell);
        }
    };
    let cell_formats = &inputs.styles.cell_formats;
    if style_index.is_some() || (!inherited_style && !cell_formats.is_empty()) {
        let index = style_index.unwrap_or(0);
        let mut result = CellStyle {
            style_index_attribute: if style_index == Some(0) {
                copied_option(
                    style_attribute.filter(|value| scalar_text(value).starts_with('-')),
                    budget,
                )?
            } else {
                None
            },
            style_index,
            ..CellStyle::default()
        };
        if let Some(format) = cell_formats.get(index as usize) {
            result.number_format_id = format.number_format_id;
            result.apply_number_format = format.apply_number_format;
            result.xf_id = format.xf_id;
            if let Some(id) = format.number_format_id {
                if let Some(definition) = inputs.formats.definition(id) {
                    result.number_format_code = Some(copied(&definition.format_code, budget)?);
                    result.number_format_origin = NumberFormatOrigin::Custom;
                } else if id <= 163 {
                    result.number_format_origin = NumberFormatOrigin::BuiltIn;
                } else {
                    mark(features, "number_formats", part, true);
                    citation.warning(
                        diagnostics,
                        budget,
                        "unresolved_number_format",
                        &format!("No global definition for number format {id}"),
                    )?;
                }
            }
        } else {
            mark(features, "number_formats", part, true);
            citation.warning(
                diagnostics,
                budget,
                "unresolved_cell_style",
                &format!(
                    "Cell style {index} is outside {} effective cellXfs records",
                    cell_formats.len()
                ),
            )?;
        }
        cell.style = Some(result);
    }
    Ok(cell)
}

/// Duplicate detection for identifiers that normally arrive in increasing
/// order. Out-of-order input builds an exact set from the earlier ids once.
#[derive(Default)]
struct SeenIds {
    greatest: Option<u32>,
    unordered: Option<BTreeSet<u32>>,
}

impl SeenIds {
    /// `earlier` must yield every id inserted so far.
    fn insert(&mut self, id: u32, earlier: impl FnOnce() -> BTreeSet<u32>) -> bool {
        if let Some(set) = &mut self.unordered {
            return set.insert(id);
        }
        if self.greatest.is_none_or(|greatest| id > greatest) {
            self.greatest = Some(id);
            return true;
        }
        let mut set = earlier();
        let inserted = set.insert(id);
        self.unordered = Some(set);
        inserted
    }
}

enum SheetBlankRetention {
    All,
    Chunks,
    Inventory(u64),
    Range(CellRange),
    RangeWithCounts { range: CellRange, omitted: u64 },
    Canonical(DeferredCells),
}

impl SheetBlankRetention {
    fn projects_values(&self) -> bool {
        matches!(
            self,
            Self::Inventory(_) | Self::Range(_) | Self::RangeWithCounts { .. }
        )
    }

    fn may_omit(&self, address: CellAddress) -> bool {
        match self {
            Self::All => false,
            Self::Range(range) | Self::RangeWithCounts { range, .. } => !range.contains(address),
            Self::Inventory(_) | Self::Canonical(_) | Self::Chunks => true,
        }
    }
}

#[derive(Clone, Copy)]
struct BlankStyle {
    index: u32,
    format_bytes: Option<usize>,
}

#[derive(Clone, Copy)]
enum RowCell<'a> {
    Node(&'a XmlNode),
    Plain(&'a PlainStyledBlank<'a>),
    SpanCell(&'a PlainStyledBlankSpan<'a>, CellAddress),
    CompactSpan(&'a PlainStyledBlankSpan<'a>, BlankStyle),
}

impl<'a> From<&'a XmlNode> for RowCell<'a> {
    #[inline(always)]
    fn from(node: &'a XmlNode) -> Self {
        Self::Node(node)
    }
}

fn projected_row_cells<'a>(
    blanks: &'a [ProjectedBlank<'a>],
    index: u32,
    retention: &SheetBlankRetention,
    inputs: &'a CellInputs<'a>,
) -> impl Iterator<Item = RowCell<'a>> + use<'a> {
    let allow_custom = matches!(retention, SheetBlankRetention::Chunks);
    let (allow_spans, retained_range) = match retention {
        SheetBlankRetention::All => (false, None),
        SheetBlankRetention::Range(range) | SheetBlankRetention::RangeWithCounts { range, .. } => {
            (true, Some(*range))
        }
        _ => (true, None),
    };
    blanks.iter().flat_map(move |blank| {
        let (columns, style) = match blank {
            ProjectedBlank::Single(_) => (0..=0, None),
            ProjectedBlank::Span(span) => {
                let first = span.first.column();
                let last = span.last_column;
                let outside = retained_range.is_none_or(|range| {
                    index < range.start().row()
                        || index > range.end().row()
                        || last < range.start().column()
                        || first > range.end().column()
                });
                let style =
                    (allow_spans && outside && span.first.row() == index && span.style.len() <= 10)
                        .then(|| compact_style(span.style, inputs, allow_custom))
                        .flatten();
                (first..=if style.is_some() { first } else { last }, style)
            }
        };
        columns.map(move |column| match blank {
            ProjectedBlank::Single(blank) => RowCell::Plain(blank),
            ProjectedBlank::Span(span) => style.map_or_else(
                || {
                    let address =
                        CellAddress::new(span.first.row(), column).expect("projected cell address");
                    RowCell::SpanCell(span, address)
                },
                |style| RowCell::CompactSpan(span, style),
            ),
        })
    })
}

fn insert_column_span(columns: &mut [u64], first: u32, last: u32) -> Option<u32> {
    let first = (first - 1) as usize;
    let last = (last - 1) as usize;
    let first_word = first / 64;
    let last_word = last / 64;
    for (offset, word) in columns[first_word..=last_word].iter_mut().enumerate() {
        let index = first_word + offset;
        let mut mask = u64::MAX;
        if index == first_word {
            mask &= u64::MAX << (first % 64);
        }
        if index == last_word {
            mask &= u64::MAX >> (63 - last % 64);
        }
        let duplicate = *word & mask;
        if duplicate != 0 {
            return Some(index as u32 * 64 + duplicate.trailing_zeros() + 1);
        }
        *word |= mask;
    }
    None
}

/// Shared by streamed rows and rows retained in markup compatibility branches.
struct WorksheetRows<'a> {
    inputs: CellInputs<'a>,
    row_ids: SeenIds,
    blank_retention: SheetBlankRetention,
    omitted_unresolved_style: bool,
}

struct RowContext<'a> {
    row: &'a XmlNode,
    index: u32,
    inherited_row_style: bool,
    blank_retention: &'a mut SheetBlankRetention,
    omitted_unresolved_style: &'a mut bool,
}

fn parse_row(
    row: &XmlNode,
    trailing_blanks: &[ProjectedBlank<'_>],
    sheet: &mut Sheet,
    rows: &mut WorksheetRows<'_>,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    // The row index is optional. Its default follows the preceding row in
    // document order, including explicit indices and empty rows.
    let index =
        optional_uint(row, "r")?.unwrap_or_else(|| sheet.rows.last().map_or(1, |row| row.row + 1));
    if index == 0 || index > crate::address::MAX_ROWS {
        return Err(malformed(format!("row index out of bounds {index}")));
    }
    // Every inserted row is pushed to sheet.rows before the next insertion.
    if !rows
        .row_ids
        .insert(index, || sheet.rows.iter().map(|row| row.row).collect())
    {
        return Err(malformed(format!(
            "duplicate row {index} in {}",
            sheet.part
        )));
    }
    let retain_attributes = match &budget.styled_blanks {
        StyledBlankRetention::All
        | StyledBlankRetention::Canonical(_)
        | StyledBlankRetention::Chunks { .. } => true,
        StyledBlankRetention::RangeWithCounts { range, .. } => {
            range.start().row() <= index && index <= range.end().row()
        }
        StyledBlankRetention::Inventory(_) | StyledBlankRetention::Range(_) => false,
    };
    let metadata = RowMetadata {
        row: index,
        hidden: optional_bool(row, "hidden")?.unwrap_or(false),
        style_index: optional_uint(row, "s")?,
        // Style inheritance consults customFormat even outside the requested range.
        attributes: counted_attributes_if(row, budget, |name| {
            retain_attributes || (name.namespace.is_none() && name.local_name == "customFormat")
        })?,
    };
    let inherited_row_style = optional_bool(row, "customFormat")? == Some(true);
    budget.metadata_item()?;
    sheet.rows.push(metadata);
    let blank_retention = match budget.styled_blanks {
        StyledBlankRetention::Chunks { retain_for_hints }
            if sheet.cells.len() < retain_for_hints =>
        {
            &mut SheetBlankRetention::All
        }
        _ => &mut rows.blank_retention,
    };
    let context = RowContext {
        row,
        index,
        inherited_row_style,
        blank_retention,
        omitted_unresolved_style: &mut rows.omitted_unresolved_style,
    };
    let ordinary = children(row, "c");
    if trailing_blanks.is_empty() {
        return parse_row_cells(context, ordinary, sheet, &rows.inputs, budget, features);
    }
    let ordinary = ordinary.map(RowCell::Node);
    let projected = projected_row_cells(
        trailing_blanks,
        index,
        context.blank_retention,
        &rows.inputs,
    );
    parse_row_cells(
        context,
        ordinary.chain(projected),
        sheet,
        &rows.inputs,
        budget,
        features,
    )
}

fn parse_row_cells<'a, T: Into<RowCell<'a>>>(
    context: RowContext<'_>,
    cells: impl Iterator<Item = T>,
    sheet: &mut Sheet,
    inputs: &CellInputs<'_>,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    let RowContext {
        row,
        index,
        inherited_row_style,
        blank_retention,
        omitted_unresolved_style,
    } = context;
    let hash = inputs.hash;
    let mut cell_ids = SeenIds::default();
    // Duplicate detection includes addresses whose records are omitted.
    let mut seen_columns = match blank_retention {
        SheetBlankRetention::All => None,
        _ => Some([0u64; MAX_COLUMNS.div_ceil(64) as usize]),
    };
    let first_cell = sheet.cells.len();
    let mut previous_column = Some(0);
    let mut marked = false;
    let allow_custom = matches!(blank_retention, SheetBlankRetention::Chunks);
    let project_values = blank_retention.projects_values();
    for input in cells {
        let input = input.into();
        if let RowCell::CompactSpan(span, style) = input {
            let first = span.first;
            let last = span.last_column;
            let duplicate = insert_column_span(
                seen_columns.as_mut().expect("projected column tracking"),
                first.column(),
                last,
            );
            budget.cell()?;
            if !marked {
                mark(features, "typed_values", &sheet.part, false);
                marked = true;
            }
            let remaining = duplicate.unwrap_or(last) - first.column();
            if let Some(bytes) = style.format_bytes {
                // Preserve the scalar order when both cell and text limits can fail.
                budget.text_bytes(bytes)?;
                for _ in 0..remaining {
                    budget.cell()?;
                    budget.text_bytes(bytes)?;
                }
            } else {
                budget.span_cells(u64::from(remaining))?;
            }
            if let Some(column) = duplicate {
                let address = CellAddress::new(index, column).expect("projected duplicate address");
                return Err(malformed(format!(
                    "duplicate cell {address} in {}",
                    sheet.part
                )));
            }
            match blank_retention {
                SheetBlankRetention::Canonical(blanks) => {
                    if let std::collections::btree_map::Entry::Vacant(entry) =
                        blanks.prototypes.entry(style.index)
                    {
                        let node = span.to_xml_node(
                            row.namespace().expect("projected spreadsheet row"),
                            first,
                        );
                        entry.insert(parse_cell(
                            &node,
                            Citation {
                                hash,
                                sheet_id: &sheet.id,
                                part: &sheet.part,
                                address: first,
                            },
                            inputs,
                            budget,
                            &mut sheet.diagnostics,
                            features,
                            inherited_row_style,
                        )?);
                    }
                    blanks.push_range(first, last, style.index);
                }
                SheetBlankRetention::Inventory(count)
                | SheetBlankRetention::RangeWithCounts { omitted: count, .. } => {
                    *count += u64::from(last - first.column() + 1);
                }
                _ => (),
            }
            let last_address = CellAddress::new(index, last).expect("projected last address");
            let bounds = CellRange::new(first, last_address).expect("ordered projected columns");
            sheet.observed_bounds = Some(
                sheet
                    .observed_bounds
                    .map_or(bounds, |previous| previous.envelope(bounds)),
            );
            previous_column = Some(last);
            continue;
        }
        budget.cell()?;
        if !marked {
            // Marking is idempotent; each cell of this part would repeat it.
            mark(features, "typed_values", &sheet.part, false);
            marked = true;
        }
        // MS-OI29500 18.3.1.4: an omitted c/@r uses column A, or the
        // column immediately after the preceding cell in this row collection.
        // This is document order, not the greatest column observed so far.
        let (reference, projected_address) = match input {
            RowCell::Node(node) => (node.attr("r"), None),
            RowCell::Plain(blank) => (Some(blank.reference), blank.address),
            RowCell::SpanCell(_, address) => (None, Some(address)),
            RowCell::CompactSpan(..) => unreachable!(),
        };
        let cell_address = match (reference, projected_address) {
            (_, Some(address)) => Some(address),
            (Some(reference), None) => match reference.parse() {
                Ok(address) => Some(address),
                Err(AddressError::OutOfBounds) => {
                    let clipped = CellAddress::parse_clipped(reference)
                        .map_err(|_| malformed(format!("invalid cell address: {reference}")))?;
                    let column = clipped.column();
                    // At or beyond the last column, followers also lie outside
                    // the grid until an explicit reference sets a new column.
                    previous_column = (column < MAX_COLUMNS).then_some(column);
                    None
                }
                Err(_) => return Err(malformed(format!("invalid cell address: {reference}"))),
            },
            (None, None) => previous_column
                .map(|column| CellAddress::new(index, column + 1))
                .transpose()
                .map_err(|_| malformed("implicit cell address exceeds worksheet bounds"))?,
        };
        let Some(cell_address) = cell_address else {
            let message = match reference {
                Some(reference) => format!("Skipped cell {reference} outside worksheet bounds"),
                None => "Skipped implicit cell outside worksheet bounds".into(),
            };
            diagnostic(
                &mut sheet.diagnostics,
                budget,
                "out_of_bounds_cell",
                &message,
                &sheet.part,
                None,
                Severity::Warning,
            )?;
            mark(features, "cells", &sheet.part, true);
            continue;
        };
        previous_column = Some(cell_address.column());
        let explicit = reference.is_some() || projected_address.is_some();
        let blank_style = if explicit && blank_retention.may_omit(cell_address) {
            match input {
                RowCell::Node(node) => compact_blank_style(node, inputs, allow_custom),
                RowCell::Plain(blank) => compact_style(blank.style, inputs, allow_custom),
                RowCell::SpanCell(span, _) => compact_style(span.style, inputs, allow_custom),
                RowCell::CompactSpan(..) => unreachable!(),
            }
        } else {
            None
        };
        let omit_scalar = match input {
            RowCell::Node(node)
                if blank_style.is_none()
                    && project_values
                    && blank_retention.may_omit(cell_address) =>
            {
                charge_omitted_scalar(
                    node,
                    inputs,
                    inherited_row_style,
                    budget,
                    omitted_unresolved_style,
                )?
            }
            _ => false,
        };
        if let Some(bytes) = blank_style.and_then(|style| style.format_bytes) {
            budget.text_bytes(bytes)?;
        }
        let mut parse = || {
            let mut parse_node = |node: &XmlNode| {
                parse_cell(
                    node,
                    Citation {
                        hash,
                        sheet_id: &sheet.id,
                        part: &sheet.part,
                        address: cell_address,
                    },
                    inputs,
                    budget,
                    &mut sheet.diagnostics,
                    features,
                    inherited_row_style,
                )
            };
            match input {
                RowCell::Node(node) => parse_node(node),
                RowCell::Plain(blank) => parse_node(
                    &blank.to_xml_node(row.namespace().expect("projected spreadsheet row")),
                ),
                RowCell::SpanCell(span, address) => parse_node(
                    &span.to_xml_node(row.namespace().expect("projected spreadsheet row"), address),
                ),
                RowCell::CompactSpan(..) => unreachable!(),
            }
        };
        let cell = match (blank_style, &mut *blank_retention) {
            (Some(_), SheetBlankRetention::Chunks) => None,
            (Some(style), SheetBlankRetention::Canonical(blanks)) => {
                if let std::collections::btree_map::Entry::Vacant(entry) =
                    blanks.prototypes.entry(style.index)
                {
                    entry.insert(parse()?);
                }
                blanks.push(cell_address, style.index);
                None
            }
            (
                _,
                SheetBlankRetention::Inventory(count)
                | SheetBlankRetention::RangeWithCounts { omitted: count, .. },
            ) if blank_style.is_some() || omit_scalar => {
                *count += 1;
                None
            }
            (_, SheetBlankRetention::Range(_)) if blank_style.is_some() || omit_scalar => None,
            _ => Some(parse()?),
        };
        if cell_address.row() != index {
            return Err(malformed(format!(
                "cell {cell_address} is outside containing row {index}"
            )));
        }
        let new_address = if let Some(columns) = &mut seen_columns {
            let column = (cell_address.column() - 1) as usize;
            let bit = 1 << (column % 64);
            let word = &mut columns[column / 64];
            let fresh = *word & bit == 0;
            *word |= bit;
            fresh
        } else {
            cell_ids.insert(cell_address.column(), || {
                sheet.cells[first_cell..]
                    .iter()
                    .map(|cell| cell.address.column())
                    .collect()
            })
        };
        if !new_address {
            return Err(malformed(format!(
                "duplicate cell {} in {}",
                cell_address, sheet.part
            )));
        }
        sheet.observed_bounds = Some(match sheet.observed_bounds {
            Some(bounds) => bounds.include(cell_address),
            None => CellRange::single(cell_address),
        });
        if let Some(mut cell) = cell {
            if let SheetBlankRetention::Canonical(deferred) = &mut *blank_retention
                && let Some(remaining) = &mut budget.canonical_numbers_remaining
                && can_omit_parsed_number(&cell, inputs.styles)
            {
                *remaining = remaining.saturating_sub(1);
                // The output cannot fit even without metadata or blank runs.
                // Parsing still accounts for each cell and its exact evidence.
                if *remaining == 0 {
                    continue;
                }
                if budget.canonical_compact_numbers {
                    let Some(unpacked) = deferred.push_number(cell) else {
                        continue;
                    };
                    cell = unpacked;
                }
            }
            if project_values
                && blank_retention.may_omit(cell_address)
                && can_omit_parsed_number(&cell, inputs.styles)
            {
                if let SheetBlankRetention::Inventory(count)
                | SheetBlankRetention::RangeWithCounts { omitted: count, .. } = blank_retention
                {
                    *count += 1;
                }
            } else {
                sheet.cells.push(cell);
            }
        }
    }
    Ok(())
}

fn can_omit_parsed_number(cell: &Cell, styles: &Styles) -> bool {
    if !matches!(cell.stored.value, Some(CellValue::Number(_)))
        || cell.formula.is_some()
        || cell.metadata.is_some()
    {
        return false;
    }
    cell.style.as_ref().is_some_and(|style| {
        (style.number_format_id.is_none()
            || style.number_format_origin != NumberFormatOrigin::Unresolved)
            && style
                .style_index
                .and_then(|index| styles.cell_formats.get(index as usize))
                .is_some_and(|format| {
                    matches!(
                        base_number_format(format, &styles.cell_style_formats),
                        BaseNumberFormat::Direct
                    )
                })
    })
}

fn compact_blank_style(
    node: &XmlNode,
    inputs: &CellInputs<'_>,
    allow_custom: bool,
) -> Option<BlankStyle> {
    // The caller resolved r. Only an explicit style may accompany it.
    if !node.children.is_empty() || !node.text.is_empty() || node.attributes.len() != 2 {
        return None;
    }
    compact_style(node.attr("s")?, inputs, allow_custom)
}

fn compact_style(lexical: &str, inputs: &CellInputs<'_>, allow_custom: bool) -> Option<BlankStyle> {
    let index = scalar_text(lexical).parse::<u32>().ok()?;
    let format = inputs.styles.cell_formats.get(index as usize)?;
    if !matches!(
        base_number_format(format, &inputs.styles.cell_style_formats),
        BaseNumberFormat::Direct
    ) {
        return None;
    }
    let format_bytes = match format.number_format_id {
        None => None,
        Some(id) => match inputs.formats.definition(id) {
            Some(definition) if allow_custom => Some(definition.format_code.len()),
            None if id <= 163 => None,
            _ => return None,
        },
    };
    Some(BlankStyle {
        index,
        format_bytes,
    })
}

fn charge_omitted_scalar(
    node: &XmlNode,
    inputs: &CellInputs<'_>,
    inherited_row_style: bool,
    budget: &mut Budget<'_>,
    omitted_unresolved_style: &mut bool,
) -> Result<bool, PackageError> {
    let [value] = node.children.as_slice() else {
        return Ok(false);
    };
    if value.text.len() > 64
        || value.local_name() != "v"
        || !spreadsheet(value)
        || !value.children.is_empty()
    {
        return Ok(false);
    }
    let kind = node.attr("t");
    if !matches!(kind, None | Some("n" | "s"))
        || node.attr("cm").is_some()
        || node.attr("vm").is_some()
    {
        return Ok(false);
    }
    let lexical_style = match node.attr("s") {
        Some(style) if style.len() <= 16 => style,
        None if kind == Some("s") && inputs.omit_default_shared_strings && !inherited_row_style => {
            "0"
        }
        _ => return Ok(false),
    };
    let Some(index) = super::parse_uint(lexical_style) else {
        return Ok(false);
    };
    let Some(format) = inputs.styles.cell_formats.get(index as usize) else {
        return Ok(false);
    };
    let base = base_number_format(format, &inputs.styles.cell_style_formats);
    let unresolved = matches!(base, BaseNumberFormat::Unresolved);
    let shared_text = if kind == Some("s") {
        if matches!(base, BaseNumberFormat::Inherited(_)) {
            return Ok(false);
        }
        let Some(entry) = scalar_text(&value.text)
            .parse::<usize>()
            .ok()
            .and_then(|index| inputs.strings.get(index))
            .filter(|entry| entry.rich_text.is_none() && entry.decoded_text.is_none())
        else {
            return Ok(false);
        };
        Some(entry.lexical_text.as_str())
    } else {
        if !matches!(base, BaseNumberFormat::Direct)
            || !matches!(scalar_text(&value.text).parse::<f64>(), Ok(number) if number.is_finite())
        {
            return Ok(false);
        }
        None
    };
    let definition = format
        .number_format_id
        .and_then(|id| inputs.formats.definition(id));
    if definition.is_none() && format.number_format_id.is_some_and(|id| id > 163) {
        return Ok(false);
    }
    // Match parse_cell's accounting, including the lexical unsigned zero
    // spelling and custom format text. Only the unneeded allocations differ.
    budget.text(&value.text)?;
    if let Some(text) = shared_text {
        budget.text(text)?; // Typed value.
        budget.text(text)?; // Source spelling.
    }
    if let Some(kind) = kind {
        budget.text(kind)?;
    }
    if index == 0 && scalar_text(lexical_style).starts_with('-') {
        budget.text(lexical_style)?;
    }
    if let Some(definition) = definition {
        budget.text(&definition.format_code)?;
    }
    *omitted_unresolved_style |= unresolved;
    Ok(true)
}

fn worksheet_merge(
    reference: &str,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
) -> Result<Option<CellRange>, PackageError> {
    match reference.parse() {
        Ok(range) => return Ok(Some(range)),
        Err(AddressError::OutOfBounds) => {}
        Err(_) => return Err(malformed(format!("invalid cell range: {reference}"))),
    }
    let invalid = || malformed(format!("invalid cell range: {reference}"));
    let (start, end) = reference.split_once(':').unwrap_or((reference, reference));
    let end = CellAddress::parse_clipped(end).map_err(|_| invalid())?;
    let (code, message, range) = match start.parse() {
        Ok(start) => {
            let range = CellRange::new(start, end).map_err(|_| invalid())?;
            (
                "clipped_merge_range",
                format!("Clipped merge range {reference} to worksheet bounds ({range})"),
                Some(range),
            )
        }
        Err(AddressError::OutOfBounds) if CellAddress::parse_clipped(start).is_ok() => (
            "out_of_bounds_merge",
            format!("Skipped merge range {reference} with an anchor outside worksheet bounds"),
            None,
        ),
        Err(_) => return Err(invalid()),
    };
    diagnostic(
        &mut sheet.diagnostics,
        budget,
        code,
        &message,
        &sheet.part,
        None,
        Severity::Warning,
    )?;
    Ok(range)
}

pub(super) enum SheetRead {
    Available(Vec<String>, Option<extensions::ObservedPart>),
    Unavailable {
        code: &'static str,
        cause: PackageError,
    },
}

pub(super) struct WorkbookInputs<'a> {
    pub(super) strings: &'a [SharedString],
    pub(super) workbook_styles: &'a WorkbookStyles<'a>,
    pub(super) hash: &'a FileHash,
}

pub(super) fn parse_sheet(
    package: &Package,
    sheet: &mut Sheet,
    workbook: WorkbookInputs<'_>,
    budget: &mut Budget<'_>,
    features: &mut Features,
    mut content: Option<&mut crate::content::ContentReader>,
) -> Result<SheetRead, PackageError> {
    let WorkbookInputs {
        strings,
        workbook_styles,
        hash,
    } = workbook;
    let styles = workbook_styles.source;
    budget.check_time()?;
    let recover = budget.snapshot_options.recover_sheets;
    let bytes = match package.read_part_bytes(&sheet.part) {
        Err(cause @ PackageError::MissingPart(_)) if recover => {
            return Ok(SheetRead::Unavailable {
                code: "missing_worksheet_part",
                cause,
            });
        }
        result => result?,
    };
    let prepared = match content
        .as_deref_mut()
        .map(|reader| {
            reader.prepare(
                package,
                &bytes,
                sheet,
                styles,
                crate::content::ScanBudget {
                    limits: budget.limits,
                    previous_cells: budget.cells,
                    started: budget.started,
                },
            )
        })
        .transpose()
    {
        // Retain the canonical XML parser's precise distinction between a
        // malformed worksheet, unsupported XML and a resource limit.
        Err(PackageError::MalformedPackage(_)) if recover => None,
        result => result?.flatten(),
    };
    if let Some(prepared) = &prepared {
        // The compact scan has already validated these records. Account for
        // them even if interpreting the remaining worksheet later fails.
        budget.cells = budget.cells.saturating_add(prepared.omitted);
        Limits::check("cells", budget.cells, budget.limits.max_cells)?;
    }
    let bytes = prepared
        .as_ref()
        .map_or(bytes.as_ref(), |prepared| prepared.bytes.as_slice());
    let mut remaining = remaining_xml_limits(budget)?;
    // A comments part can attach a comment to a cell that would otherwise be omitted.
    let blank_retention = if !matches!(budget.styled_blanks, StyledBlankRetention::All)
        && !package
            .relationships_for(&sheet.part)
            .iter()
            .any(|rel| standard_relationship(rel, "comments"))
    {
        match &budget.styled_blanks {
            StyledBlankRetention::All => SheetBlankRetention::All,
            StyledBlankRetention::Inventory(_) => SheetBlankRetention::Inventory(0),
            StyledBlankRetention::Range(range) => SheetBlankRetention::Range(*range),
            StyledBlankRetention::RangeWithCounts { range, .. } => {
                SheetBlankRetention::RangeWithCounts {
                    range: *range,
                    omitted: 0,
                }
            }
            StyledBlankRetention::Chunks { .. } => SheetBlankRetention::Chunks,
            StyledBlankRetention::Canonical(_) => {
                SheetBlankRetention::Canonical(DeferredCells::default())
            }
        }
    } else {
        SheetBlankRetention::All
    };
    let mut omit_default_shared_strings = false;
    let project_blanks = if prepared.is_none()
        && !matches!(blank_retention, SheetBlankRetention::All)
        && bytes.len() as u64 <= remaining.max_xml_part_bytes
    {
        budget.check_time()?;
        let present = crate::xml::has_adjacent_styled_blanks(bytes);
        // Column definitions can follow sheetData. A UTF-8 document without
        // the literal XML name "style" cannot contain a column style.
        omit_default_shared_strings = blank_retention.projects_values()
            && !strings.is_empty()
            && styles.cell_formats.first().is_some_and(|format| {
                format.number_format_id.unwrap_or(0) == 0
                    && matches!(
                        base_number_format(format, &styles.cell_style_formats),
                        BaseNumberFormat::Direct
                    )
            })
            && workbook_styles.number_formats().definition(0).is_none()
            && std::str::from_utf8(bytes).is_ok_and(|xml| !xml.contains("style"));
        remaining = remaining_xml_limits(budget)?;
        present
    } else {
        false
    };
    let mut rows = WorksheetRows {
        inputs: CellInputs {
            hash,
            strings,
            styles,
            formats: workbook_styles.number_formats(),
            omit_default_shared_strings,
        },
        row_ids: SeenIds::default(),
        blank_retention,
        omitted_unresolved_style: false,
    };
    let mut on_row = |row: &XmlNode, trailing_blanks: &[ProjectedBlank<'_>]| {
        parse_row(row, trailing_blanks, sheet, &mut rows, budget, features)
    };
    // Unchanged original bytes are observed for the package inventory in this
    // same pass; a content projection's rewritten bytes are inventoried later.
    let mut observed = prepared.is_none().then(extensions::ObservedPart::default);
    let mut plain_merges = PlainMergeRun::default();
    let parsed = match observed.as_mut() {
        Some(observed) => {
            let on_node = |node: &XmlNode, ancestors: &[XmlNode]| {
                observed.observe_repeated_rows(node, ancestors);
                Ok(())
            };
            parse_worksheet_with_observer::<PackageError>(
                bytes,
                &remaining,
                project_blanks,
                &mut plain_merges,
                &mut on_row,
                on_node,
            )
        }
        None => parse_xml_rows::<PackageError>(bytes, &remaining, |row| on_row(row, &[])),
    }
    .map_err(|error| global_time_error(error, budget));
    // Finish interpreting the worksheet itself before reading any related part.
    let (document, merge_count) = match parsed.and_then(|document| {
        let merge_count = parse_worksheet_metadata(
            &document.root,
            sheet,
            &mut rows,
            budget,
            features,
            prepared.as_ref(),
            &plain_merges,
        )?;
        singleton(&document.root, "hyperlinks")?;
        Ok((document, merge_count))
    }) {
        Err(
            cause @ (PackageError::Xml(XmlError::Malformed(_)) | PackageError::MalformedPackage(_)),
        ) if recover => {
            return Ok(SheetRead::Unavailable {
                code: "malformed_worksheet_part",
                cause,
            });
        }
        result => result?,
    };
    let root = &document.root;
    let relationships = package.relationships(&sheet.part)?;
    drawing_text::extract(package, root, &relationships, sheet, budget, features)?;
    if let Some(links) = children(root, "hyperlinks").next() {
        for node in children(links, "hyperlink") {
            budget.metadata_item()?;
            let id = relationship_id(node);
            let linked_target = id
                .map(|id| {
                    let rel = relationship(&relationships, id)?;
                    if standard_relationship(rel, "hyperlink") {
                        copied(&rel.target, budget)
                    } else {
                        Err(malformed(format!(
                            "hyperlink {id} has wrong relationship type"
                        )))
                    }
                })
                .transpose();
            let target = match linked_target {
                Ok(target) => target,
                Err(cause) if can_recover_part(&cause, budget) => {
                    mark(features, "hyperlinks", &sheet.part, true);
                    diagnostic(
                        &mut sheet.diagnostics,
                        budget,
                        "unavailable_hyperlink_target",
                        &cause.to_string(),
                        &sheet.part,
                        None,
                        Severity::Warning,
                    )?;
                    None
                }
                Err(cause) => return Err(cause),
            };
            let anchor = match required_attr(node, "ref").and_then(range) {
                Err(PackageError::MalformedPackage(message)) if recover => {
                    mark(features, "hyperlinks", &sheet.part, true);
                    diagnostic(
                        &mut sheet.diagnostics,
                        budget,
                        "invalid_hyperlink_range",
                        &message,
                        &sheet.part,
                        None,
                        Severity::Warning,
                    )?;
                    continue;
                }
                result => result?,
            };
            let link = Hyperlink {
                range: anchor,
                target,
                location: copied_option(node.attr("location"), budget)?,
                display: copied_option(node.attr("display"), budget)?,
                tooltip: copied_option(node.attr("tooltip"), budget)?,
                relationship_id: copied_option(id, budget)?,
            };
            sheet.hyperlinks.push(link);
            mark(features, "hyperlinks", &sheet.part, false);
        }
    }
    let mut comment_parts =
        extended_metadata::extract_sheet(package, root, &relationships, sheet, budget, features)?;
    comment_parts.extend(vendor_extensions::extract_sheet(
        package,
        &document,
        &relationships,
        sheet,
        budget,
        features,
    )?);
    for rel in &relationships {
        if !standard_relationship(rel, "comments") {
            continue;
        }
        let part = match internal_target(rel) {
            Ok(part) => part,
            Err(cause) if can_recover_part(&cause, budget) => {
                diagnostic(
                    &mut sheet.diagnostics,
                    budget,
                    "unavailable_sheet_comments",
                    &cause.to_string(),
                    &sheet.part,
                    None,
                    Severity::Warning,
                )?;
                continue;
            }
            Err(cause) => return Err(cause),
        };
        let parsed = parse_comments(package, part, sheet, budget, features);
        if recover_optional_part(
            parsed,
            part,
            "unavailable_sheet_comments",
            &mut sheet.diagnostics,
            budget,
        )?
        .is_some()
        {
            comment_parts.push(part.to_owned());
            mark(features, "comments", part, false);
        }
    }
    if let (Some(declared), Some(observed)) = (sheet.declared_bounds, sheet.observed_bounds)
        && !declared.contains_range(observed)
    {
        diagnostic(
            &mut sheet.diagnostics,
            budget,
            "declared_bounds_exclude_cells",
            "Declared bounds exclude actual cells; observed bounds use sparse stored records",
            &sheet.part,
            None,
            Severity::Info,
        )?;
    }
    mark(features, "cells", &sheet.part, false);
    mark(features, "visibility", &sheet.part, false);
    // The streaming parser retains raw feature evidence even from discarded
    // rows and unselected MC branches. Inventory it after extraction has marked
    // consumed features, so the package pass need not parse this sheet again.
    inventory_xml(&document, &sheet.part, features, budget);
    if let Some(reader) = content {
        reader.apply(sheet, prepared);
    }
    match (&mut budget.styled_blanks, rows.blank_retention) {
        (StyledBlankRetention::Inventory(counts), SheetBlankRetention::Inventory(count))
        | (
            StyledBlankRetention::RangeWithCounts {
                omitted: counts, ..
            },
            SheetBlankRetention::RangeWithCounts { omitted: count, .. },
        ) if count != 0 => {
            counts.insert(sheet.order, count);
        }
        (StyledBlankRetention::Canonical(sheets), SheetBlankRetention::Canonical(mut deferred)) => {
            if deferred.finish() {
                sheets.insert(sheet.order, deferred);
            }
        }
        _ => {}
    }
    if merge_count != 0
        && let Some(counts) = &mut budget.merge_counts
    {
        counts.insert(sheet.order, merge_count);
    }
    Ok(SheetRead::Available(comment_parts, observed))
}

fn parse_worksheet_metadata(
    root: &XmlNode,
    sheet: &mut Sheet,
    rows: &mut WorksheetRows<'_>,
    budget: &mut Budget<'_>,
    features: &mut Features,
    prepared: Option<&crate::content::PreparedSheet>,
    plain_merges: &PlainMergeRun,
) -> Result<usize, PackageError> {
    budget.check_time()?;
    if root.local_name() != "worksheet" || !spreadsheet(root) {
        return Err(malformed(format!(
            "invalid worksheet root in {}",
            sheet.part
        )));
    }
    if let Some(format) = singleton(root, "sheetFormatPr")? {
        sheet.rows_hidden_by_default = optional_bool(format, "zeroHeight")?.unwrap_or(false);
    }
    if let Some(dimension) = singleton(root, "dimension")? {
        let declared = required_attr(dimension, "ref")?;
        sheet.declared_bounds_raw = Some(copied(declared, budget)?);
        // Bad dimensions never determine enumeration or cause dense allocation.
        match declared.parse::<CellRange>() {
            Ok(bounds) => sheet.declared_bounds = Some(bounds),
            Err(_) => diagnostic(
                &mut sheet.diagnostics,
                budget,
                "invalid_declared_bounds",
                "Declared worksheet dimension is invalid; actual cell records are still extracted",
                &sheet.part,
                None,
                Severity::Info,
            )?,
        }
    }
    // The streaming helper retains unusual MC-wrapped rows in metadata rather
    // than silently dropping them; consume these effective rows once here.
    if let Some(data) = singleton(root, "sheetData")? {
        for row in children(data, "row") {
            parse_row(row, &[], sheet, rows, budget, features)?;
        }
    }
    let inputs = &rows.inputs;
    let hash = inputs.hash;
    if let Some(prepared) = prepared {
        sheet.observed_bounds = prepared.observed_bounds;
        if prepared.omitted != 0 {
            mark(features, "typed_values", &sheet.part, false);
        }
    }
    // parse_row rejects duplicate coordinates and row indices. Reorder in
    // place to avoid a second cell-sized buffer for out-of-order worksheets.
    sheet.cells.sort_unstable_by_key(|cell| cell.address);
    sheet.rows.sort_unstable_by_key(|row| row.row);
    let mut checkpoints = 0u64;
    crate::formula_metadata::validate(&sheet.cells, |finding| {
        if checkpoints.is_multiple_of(TIME_CHECK_INTERVAL) {
            budget.check_time()?;
        }
        checkpoints += 1;
        if let Some(finding) = finding {
            mark(features, "formula_metadata", &sheet.part, true);
            diagnostic(
                &mut sheet.diagnostics,
                budget,
                finding.code,
                finding.message,
                &sheet.part,
                Some(source(hash, &sheet.id, finding.address)),
                Severity::Warning,
            )?;
        }
        Ok::<(), PackageError>(())
    })?;
    if budget.derive_formula_text {
        shared_formulas::derive(sheet, hash, budget, features)?;
    }
    for columns in children(root, "cols") {
        for node in children(columns, "col") {
            let first = uint(required_attr(node, "min")?, "first column")?;
            let last = uint(required_attr(node, "max")?, "last column")?;
            if first == 0 || first > last || last > crate::address::MAX_COLUMNS {
                return Err(malformed("invalid column bounds"));
            }
            let metadata = ColumnMetadata {
                first,
                last,
                hidden: optional_bool(node, "hidden")?.unwrap_or(false),
                style_index: optional_uint(node, "style")?,
                attributes: counted_attributes(node, budget)?,
            };
            budget.metadata_item()?;
            sheet.columns.push(metadata);
        }
    }
    resolve_inherited_formats(
        sheet,
        inputs.styles,
        inputs.formats,
        budget,
        features,
        rows.omitted_unresolved_style,
    )?;
    let mut merge_count = 0;
    if let Some(merges) = singleton(root, "mergeCells")? {
        let retain_merges = budget.merge_counts.is_none();
        let mut count = 0;
        for node in children(merges, "mergeCell") {
            budget.metadata_item()?;
            count += 1;
            if let Some(range) = worksheet_merge(required_attr(node, "ref")?, sheet, budget)? {
                if retain_merges {
                    sheet.merges.push(MergedRange::new(range));
                }
                merge_count += 1;
            }
            for &range in plain_merges.after(node) {
                budget.metadata_item()?;
                count += 1;
                if retain_merges {
                    sheet.merges.push(MergedRange::new(range));
                }
                merge_count += 1;
            }
        }
        count_hint(merges, count, &sheet.part, budget, &mut sheet.diagnostics)?;
        if count != 0 {
            mark(features, "merged_ranges", &sheet.part, count != merge_count);
        }
    }
    sheet_rules::extract(root, sheet, budget, features)?;
    Ok(merge_count)
}

fn parse_comments(
    package: &Package,
    part: &str,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    let document = xml_part(package, part, budget)?;
    if document.root.local_name() != "comments" || !spreadsheet(&document.root) {
        return Err(malformed(format!("invalid comments root in {part}")));
    }
    let authors: Vec<_> = singleton(&document.root, "authors")?
        .map(|authors| children(authors, "author").collect())
        .unwrap_or_default();
    if let Some(list) = singleton(&document.root, "commentList")? {
        for node in children(list, "comment") {
            let comment_range = range(required_attr(node, "ref")?)?;
            if !comment_range.is_single() {
                return Err(malformed(
                    "comment ref is a non-singleton range; no anchor is guessed",
                ));
            }
            let address = comment_range.start();
            let author = match optional_uint(node, "authorId")? {
                None => None,
                Some(id) => match authors.get(id as usize) {
                    Some(author) => Some(copied(simple_text(author)?, budget)?),
                    None if budget.snapshot_options.recover_sheets => {
                        diagnostic(
                            &mut sheet.diagnostics,
                            budget,
                            "invalid_comment_author",
                            "Comment author id is out of bounds; retained the comment text",
                            part,
                            None,
                            Severity::Warning,
                        )?;
                        None
                    }
                    None => return Err(malformed("comment author id out of bounds")),
                },
            };
            let text =
                singleton(node, "text")?.ok_or_else(|| malformed("comment has no text element"))?;
            let rich_evidence = rich_text_evidence(text, part, budget.limits.max_string_bytes)?;
            if let Some(rich) = &rich_evidence {
                count_rich_text(rich, budget)?;
                record_rich_text(rich, budget)?;
                mark(features, "rich_text_formatting", part, false);
            }
            let text = rich_text(text, budget.limits.max_string_bytes)?;
            budget.text(&text)?;
            let comment = Comment {
                author,
                text,
                rich_text: rich_evidence,
                source_part: copied(part, budget)?,
            };
            budget.metadata_item()?;
            match sheet
                .cells
                .binary_search_by_key(&address, |cell| cell.address)
            {
                Ok(index) => sheet.cells[index].comments.push(comment),
                Err(_) => sheet
                    .unattached_comments
                    .push(UnattachedComment { address, comment }),
            }
        }
    }
    Ok(())
}
