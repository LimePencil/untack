//! SpreadsheetML number format parsing and style inheritance.

use super::{
    Budget, Features, TIME_CHECK_INTERVAL, WorkbookResource, children, copied, count_hint,
    diagnostic, malformed, mark, optional_bool, optional_uint, required_attr, scalar_text,
    singleton, uint,
};
use crate::model::{
    CellFormat, CellStyle, Diagnostic, EffectiveNumberFormat, NumberFormatDefinition,
    NumberFormatOrigin, Severity, Sheet, Styles,
};
use crate::package::{Package, PackageError};
use crate::xml::XmlNode;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

fn number_format_attributes(
    node: &XmlNode,
    budget: &mut Budget<'_>,
) -> Result<BTreeMap<String, String>, PackageError> {
    let mut result = BTreeMap::new();
    for attribute in &node.attributes {
        if attribute.name.namespace.is_none()
            && matches!(
                attribute.name.local_name.as_str(),
                "numFmtId" | "xfId" | "applyNumberFormat"
            )
        {
            result.insert(
                copied(&attribute.name.local_name, budget)?,
                copied(&attribute.value, budget)?,
            );
        }
    }
    Ok(result)
}

pub(super) fn parse_styles(
    package: &Package,
    resource: WorkbookResource<'_>,
    budget: &mut Budget<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<Option<Styles>, PackageError> {
    let part = resource.part;
    let (document, pending) = super::inventory::read_observed_xml(
        package,
        part,
        budget,
        super::inventory::Capture::Styles,
    )?;
    if !resource.matches_root(&document.root, "styleSheet", "styles")? {
        return Ok(None);
    }
    let mut result = Styles::default();
    if let Some(formats) = singleton(&document.root, "numFmts")? {
        let mut ids = BTreeSet::new();
        for format in children(formats, "numFmt") {
            let id = uint(required_attr(format, "numFmtId")?, "number format id")?;
            if !ids.insert(id) {
                return Err(malformed(format!(
                    "duplicate global number format id {id} in {part}"
                )));
            }
            let code = required_attr(format, "formatCode")?;
            budget.metadata_item()?;
            result.number_formats.push(NumberFormatDefinition {
                id,
                format_code: copied(code, budget)?,
                decoded_code: None,
                source_part: copied(part, budget)?,
            });
        }
        count_hint(
            formats,
            result.number_formats.len(),
            part,
            budget,
            diagnostics,
        )?;
    }
    for (name, records, index_error) in [
        ("cellXfs", &mut result.cell_formats, "style index overflow"),
        (
            "cellStyleXfs",
            &mut result.cell_style_formats,
            "base style index overflow",
        ),
    ] {
        let Some(formats) = singleton(&document.root, name)? else {
            continue;
        };
        for (index, format) in children(formats, "xf").enumerate() {
            let index = u32::try_from(index).map_err(|_| malformed(index_error))?;
            let number_format_id = optional_uint(format, "numFmtId")?;
            let apply_number_format = optional_bool(format, "applyNumberFormat")?;
            let xf_id = optional_uint(format, "xfId")?;
            budget.metadata_item()?;
            records.push(CellFormat {
                index,
                number_format_id,
                apply_number_format,
                xf_id,
                attributes: number_format_attributes(format, budget)?,
            });
        }
        count_hint(formats, records.len(), part, budget, diagnostics)?;
    }
    budget.observed_xml_parts.remember(part, document, pending);
    Ok(Some(result))
}

pub(super) struct WorkbookStyles<'a> {
    pub(super) source: &'a Styles,
    number_formats: OnceCell<NumberFormatIndex<'a>>,
}

impl<'a> WorkbookStyles<'a> {
    pub(super) fn new(source: &'a Styles) -> Self {
        Self {
            source,
            number_formats: OnceCell::new(),
        }
    }

    pub(super) fn number_formats(&self) -> &NumberFormatIndex<'a> {
        self.number_formats
            .get_or_init(|| NumberFormatIndex::new(self.source))
    }
}

/// First definition for each custom number format id, equivalent to a
/// first-match linear search of `Styles::number_formats`.
pub(super) struct NumberFormatIndex<'a>(BTreeMap<u32, &'a NumberFormatDefinition>);

impl<'a> NumberFormatIndex<'a> {
    fn new(styles: &'a Styles) -> Self {
        let mut first = BTreeMap::new();
        for format in &styles.number_formats {
            first.entry(format.id).or_insert(format);
        }
        Self(first)
    }

    pub(super) fn definition(&self, id: u32) -> Option<&'a NumberFormatDefinition> {
        self.0.get(&id).copied()
    }
}

pub(crate) enum BaseNumberFormat<'a> {
    Direct,
    Inherited(&'a CellFormat),
    Unresolved,
}

pub(crate) fn base_number_format<'a>(
    format: &CellFormat,
    base_formats: &'a [CellFormat],
) -> BaseNumberFormat<'a> {
    let Some(base_index) = format.xf_id else {
        return BaseNumberFormat::Direct;
    };
    let Some(base) = base_formats.get(base_index as usize) else {
        return BaseNumberFormat::Unresolved;
    };
    if format.apply_number_format.is_none()
        && format.number_format_id.is_some()
        && base.number_format_id.unwrap_or(0) != 0
        && base.number_format_id != format.number_format_id
    {
        return BaseNumberFormat::Unresolved;
    }
    if format.apply_number_format == Some(false)
        || (format.number_format_id.is_none() && format.apply_number_format != Some(true))
    {
        BaseNumberFormat::Inherited(base)
    } else {
        BaseNumberFormat::Direct
    }
}

#[derive(Clone, Copy)]
enum ColumnStyle {
    Unspecified,
    Index(u32),
    Conflicting,
}

/// Preserve raw cell style fields; attach an explicit interpretation only where
/// row/column/base inheritance is involved. Conflicting omitted application flags
/// remain unresolved rather than assuming native application behavior.
pub(super) fn resolve_inherited_formats(
    sheet: &mut Sheet,
    styles: &Styles,
    formats: &NumberFormatIndex<'_>,
    budget: &mut Budget<'_>,
    features: &mut Features,
    mut unresolved: bool,
) -> Result<(), PackageError> {
    let mut columns = vec![ColumnStyle::Unspecified; crate::address::MAX_COLUMNS as usize + 1];
    for col in &sheet.columns {
        if let Some(index) = col.style_index {
            let slots = &mut columns[col.first as usize..=col.last as usize];
            for chunk in slots.chunks_mut(TIME_CHECK_INTERVAL as usize) {
                budget.check_time()?;
                for slot in chunk {
                    *slot = match *slot {
                        ColumnStyle::Unspecified => ColumnStyle::Index(index),
                        ColumnStyle::Index(old) if old == index => *slot,
                        ColumnStyle::Index(_) | ColumnStyle::Conflicting => {
                            ColumnStyle::Conflicting
                        }
                    };
                }
            }
        }
    }
    let mut inherited = false;
    for (position, cell) in sheet.cells.iter_mut().enumerate() {
        if (position as u64).is_multiple_of(TIME_CHECK_INTERVAL) {
            budget.check_time()?;
        }
        if cell.style.as_ref().is_some_and(|style| {
            style.style_index_attribute.is_some() && style.style_index.is_none()
        }) {
            unresolved = true;
            continue;
        }
        let direct = cell.style.as_ref().and_then(|style| style.style_index);
        // Explicit styles without base inheritance are already fully resolved
        // by parse_cell; row/column defaults cannot override them.
        if direct
            .and_then(|index| styles.cell_formats.get(index as usize))
            .is_some_and(|format| format.xf_id.is_none())
        {
            continue;
        }
        // A direct style takes precedence, so only undirected cells need
        // their row's customFormat style.
        let row_style = || {
            sheet
                .rows
                .binary_search_by_key(&cell.address.row(), |r| r.row)
                .ok()
                .map(|i| &sheet.rows[i])
                .filter(|r| {
                    r.attributes.get("customFormat").is_some_and(|v| {
                        scalar_text(v) == "1" || scalar_text(v).eq_ignore_ascii_case("true")
                    })
                })
                .map(|r| r.style_index.unwrap_or(0))
        };
        let column = cell.address.column() as usize;
        let (index, origin) = if let Some(index) = direct {
            (index, "cell")
        } else if let Some(index) = row_style() {
            (index, "row")
        } else {
            match columns[column] {
                ColumnStyle::Unspecified => (0, "default"),
                ColumnStyle::Index(index) => (index, "column"),
                ColumnStyle::Conflicting => {
                    cell.style = None;
                    unresolved = true;
                    continue;
                }
            }
        };
        let Some(format) = styles.cell_formats.get(index as usize) else {
            if matches!(origin, "row" | "column") {
                cell.style = None;
                unresolved = true;
            }
            continue;
        };
        let (effective_format, base_xf_id) =
            match base_number_format(format, &styles.cell_style_formats) {
                BaseNumberFormat::Direct if matches!(origin, "row" | "column") => (format, None),
                BaseNumberFormat::Direct => continue,
                BaseNumberFormat::Inherited(base) => (base, format.xf_id),
                BaseNumberFormat::Unresolved => {
                    unresolved = true;
                    if matches!(origin, "row" | "column") {
                        cell.style = None;
                    }
                    continue;
                }
            };
        inherited = true;
        let (id, definition) = if effective_format.apply_number_format == Some(false) {
            (0, None)
        } else {
            let id = effective_format.number_format_id.unwrap_or(0);
            (id, formats.definition(id))
        };
        let number_format_origin = if definition.is_some() {
            NumberFormatOrigin::Custom
        } else if id <= 163 {
            NumberFormatOrigin::BuiltIn
        } else {
            unresolved = true;
            NumberFormatOrigin::Unresolved
        };
        let code = definition
            .map(|d| copied(&d.format_code, budget))
            .transpose()?;
        let effective = EffectiveNumberFormat {
            style_index: index,
            source: copied(origin, budget)?,
            base_xf_id,
            number_format_id: id,
            number_format_code: code,
            number_format_origin,
        };
        let style = cell.style.get_or_insert_with(CellStyle::default);
        style.effective_number_format = Some(Box::new(effective));
    }
    if inherited || unresolved {
        mark(features, "style_inheritance", &sheet.part, unresolved);
    }
    if unresolved {
        diagnostic(
            &mut sheet.diagnostics,
            budget,
            "base_style_inheritance",
            "Some inherited formats have invalid references, overlapping column styles, or ambiguous application flags; these remain unresolved",
            &sheet.part,
            None,
            Severity::Warning,
        )?;
    }
    Ok(())
}
