//! Excel 2002/2003 XML Spreadsheet stored evidence. The original Microsoft
//! Office 2003 reference describes sparse Index/Span and merge semantics, R1C1
//! Formula attributes, typed Data, and point-based row/column dimensions:
//! <https://m8y.org/Microsoft_Office_2003_XML_Reference_Schemas/Help/html/spreadsheetml_HV01151864.htm>
//!
//! The XML tree, excluding decorative formatting, is retained as source evidence. This
//! reader does not execute formulas, retrieve hyperlinks, or render styles.

use super::*;
use sha2::{Digest, Sha256};
use std::borrow::Cow;

const SS: &str = "urn:schemas-microsoft-com:office:spreadsheet";
const EXCEL: &str = "urn:schemas-microsoft-com:office:excel";
const OFFICE: &str = "urn:schemas-microsoft-com:office:office";
const PART: &str = "workbook.xml";

/// A conservative content probe. The exact root is validated by `extract`;
/// neither a file suffix nor an arbitrary XML declaration establishes format.
pub(super) fn matches(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    if bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff") {
        let little = bytes.starts_with(b"\xff\xfe");
        let encoded: Vec<u8> = SS
            .encode_utf16()
            .flat_map(|unit| {
                if little {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                }
            })
            .collect();
        return bytes.windows(encoded.len()).any(|window| window == encoded);
    }
    bytes.iter().find(|byte| !byte.is_ascii_whitespace()) == Some(&b'<')
        && bytes
            .windows(SS.len())
            .any(|window| window == SS.as_bytes())
}

fn children_ss<'a>(node: &'a XmlNode, name: &'a str) -> impl Iterator<Item = &'a XmlNode> {
    node.children_ns(SS, name)
}

fn one_ss<'a>(node: &'a XmlNode, name: &str) -> Result<Option<&'a XmlNode>, PackageError> {
    let mut matches = node.children.iter().filter(|node| node.is(SS, name));
    let first = matches.next();
    if matches.next().is_some() {
        return Err(malformed(format!("duplicate SpreadsheetML2003 {name}")));
    }
    Ok(first)
}

fn attr<'a>(node: &'a XmlNode, name: &str) -> Option<&'a str> {
    node.attr_ns(SS, name)
}

fn legacy_uint(value: &str, context: &str) -> Result<u32, PackageError> {
    scalar_text(value)
        .parse()
        .map_err(|_| malformed(format!("invalid {context}: {value}")))
}

fn uint_attr(node: &XmlNode, name: &str, default: u32) -> Result<u32, PackageError> {
    attr(node, name)
        .map(|value| legacy_uint(value, name))
        .transpose()
        .map(|value| value.unwrap_or(default))
}

fn positive(node: &XmlNode, name: &str, default: u32) -> Result<u32, PackageError> {
    let value = uint_attr(node, name, default)?;
    if value == 0 {
        Err(malformed(format!(
            "SpreadsheetML2003 {name} must be positive"
        )))
    } else {
        Ok(value)
    }
}

fn bool_attr(node: &XmlNode, name: &str) -> Result<bool, PackageError> {
    attr(node, name)
        .map(|value| boolean(scalar_text(value), name))
        .transpose()
        .map(|value| value.unwrap_or(false))
}

/// The shared XML parser accepts strict UTF-8/UTF-16. Decode other declared
/// legacy encodings strictly before parsing, replacing only the temporary
/// declaration's encoding name; source hashes always identify original bytes.
fn parser_bytes<'a>(bytes: &'a [u8], budget: &Budget<'_>) -> Result<Cow<'a, [u8]>, PackageError> {
    Limits::check(
        "XML part bytes",
        bytes.len() as u64,
        budget.limits.max_xml_part_bytes,
    )?;
    if bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff") {
        return Ok(Cow::Borrowed(bytes));
    }
    let no_bom = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    if !no_bom.starts_with(b"<?xml") {
        return Ok(Cow::Borrowed(bytes));
    }
    let declaration_end = no_bom
        .windows(2)
        .position(|pair| pair == b"?>")
        .ok_or_else(|| malformed("unclosed XML declaration"))?
        + 2;
    let mut reader = quick_xml::Reader::from_reader(&no_bom[..declaration_end]);
    let quick_xml::events::Event::Decl(declaration) = reader
        .read_event()
        .map_err(|error| malformed(error.to_string()))?
    else {
        return Ok(Cow::Borrowed(bytes));
    };
    let Some(label) = declaration.encoding() else {
        return Ok(Cow::Borrowed(bytes));
    };
    let label = label.map_err(|error| malformed(error.to_string()))?;
    if ["UTF-8", "US-ASCII", "UTF-16", "UTF-16LE", "UTF-16BE"]
        .iter()
        .any(|candidate| label.eq_ignore_ascii_case(candidate))
    {
        return Ok(Cow::Borrowed(bytes));
    }
    let decoded =
        if label.eq_ignore_ascii_case("iso-8859-1") || label.eq_ignore_ascii_case("latin1") {
            // XML ISO-8859-1 includes C1 controls; WHATWG's Windows-1252 alias
            // would silently change those source characters.
            let size = no_bom
                .len()
                .checked_add(no_bom.iter().filter(|byte| **byte >= 0x80).count())
                .ok_or_else(|| malformed("XML transcoding size overflow"))?;
            Limits::check(
                "XML part bytes",
                size as u64,
                budget.limits.max_xml_part_bytes,
            )?;
            let mut text = String::with_capacity(size);
            text.extend(no_bom.iter().map(|byte| char::from(*byte)));
            Cow::Owned(text)
        } else {
            let encoding = encoding_rs::Encoding::for_label(label.as_bytes())
                .ok_or_else(|| malformed("unsupported SpreadsheetML2003 encoding declaration"))?;
            encoding
                .decode_without_bom_handling_and_without_replacement(no_bom)
                .ok_or_else(|| malformed("invalid bytes for declared SpreadsheetML2003 encoding"))?
        };
    Limits::check(
        "XML part bytes",
        decoded.len() as u64,
        budget.limits.max_xml_part_bytes,
    )?;
    // Encoding labels are ASCII and occur within the declaration, so byte
    // indices preceding and following the name survive this transcoding.
    let end = decoded
        .find("?>")
        .ok_or_else(|| malformed("unclosed transcoded XML declaration"))?;
    let label = label.as_ref();
    let declaration = &decoded[..end];
    let start = declaration
        .find(label)
        .ok_or_else(|| malformed("missing XML encoding name"))?;
    let final_size = decoded
        .len()
        .checked_sub(label.len())
        .and_then(|n| n.checked_add(5))
        .ok_or_else(|| malformed("XML transcoding size overflow"))?;
    Limits::check(
        "XML part bytes",
        final_size as u64,
        budget.limits.max_xml_part_bytes,
    )?;
    let mut output = String::with_capacity(final_size);
    output.push_str(&decoded[..start]);
    output.push_str("UTF-8");
    output.push_str(&decoded[start + label.len()..]);
    budget.check_time()?;
    Ok(Cow::Owned(output.into_bytes()))
}

fn warning(
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
    code: &str,
    message: &str,
) -> Result<(), PackageError> {
    budget.metadata_item()?;
    workbook.extraction_status = ExtractionStatus::Partial;
    diagnostic(
        &mut workbook.diagnostics,
        budget,
        code,
        message,
        PART,
        None,
        Severity::Warning,
    )
}

struct StyleMap {
    ids: BTreeMap<String, u32>,
    default: Option<u32>,
}

fn styles(
    root: &XmlNode,
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
) -> Result<StyleMap, PackageError> {
    let mut ids = BTreeMap::new();
    let Some(collection) = one_ss(root, "Styles")? else {
        return Ok(StyleMap { ids, default: None });
    };
    for node in children_ss(collection, "Style") {
        budget.metadata_item()?;
        let id = attr(node, "ID").ok_or_else(|| malformed("SpreadsheetML2003 Style lacks ID"))?;
        let index = u32::try_from(workbook.styles.cell_formats.len())
            .map_err(|_| malformed("too many styles"))?;
        if ids.insert(copied(id, budget)?, index).is_some() {
            return Err(malformed("duplicate SpreadsheetML2003 Style ID"));
        }
        let number_format = one_ss(node, "NumberFormat")?;
        let number_format_id =
            if let Some(code) = number_format.and_then(|node| attr(node, "Format")) {
                budget.metadata_item()?;
                // SpreadsheetML2003 uses string style IDs and literal format codes,
                // not OOXML numFmt IDs. This deterministic internal ID only joins
                // the two backend-independent style projections.
                let id = 164_u32
                    .checked_add(index)
                    .ok_or_else(|| malformed("too many number formats"))?;
                workbook.styles.number_formats.push(NumberFormatDefinition {
                    id,
                    format_code: copied(code, budget)?,
                    decoded_code: None,
                    source_part: copied(PART, budget)?,
                });
                Some(id)
            } else {
                None
            };
        workbook.styles.cell_formats.push(CellFormat {
            index,
            number_format_id,
            apply_number_format: number_format.map(|_| true),
            xf_id: None,
            attributes: counted_attributes(node, budget)?,
        });
    }
    let default = ids.get("Default").copied();
    for node in children_ss(collection, "Style") {
        let index = ids[attr(node, "ID").expect("validated")];
        let parent = if let Some(parent) = attr(node, "Parent") {
            let resolved = ids.get(parent).copied();
            if resolved.is_none() {
                warning(
                    workbook,
                    budget,
                    "xml2003_unknown_parent_style",
                    "A saved parent style ID is unresolved; source style attributes remain retained",
                )?;
            }
            resolved
        } else {
            default.filter(|default| *default != index)
        };
        workbook.styles.cell_formats[index as usize].xf_id = parent;
    }
    Ok(StyleMap { ids, default })
}

fn style_index(id: Option<&str>, map: &StyleMap) -> Option<u32> {
    id.and_then(|id| map.ids.get(id).copied())
}

fn cell_style(
    index: Option<u32>,
    explicit: bool,
    source: &str,
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
) -> Result<Option<CellStyle>, PackageError> {
    let Some(index) = index else {
        return Ok(None);
    };
    budget.metadata_item()?;
    let mut seen = BTreeSet::new();
    let mut current = Some(index);
    let mut format_id = None;
    while let Some(parent) = current {
        budget.check_time()?;
        if !seen.insert(parent) {
            warning(
                workbook,
                budget,
                "xml2003_style_cycle",
                "Saved style parent IDs form a cycle; no number format is guessed",
            )?;
            break;
        }
        let format = &workbook.styles.cell_formats[parent as usize];
        if format.number_format_id.is_some() {
            format_id = format.number_format_id;
            break;
        }
        // An explicit empty NumberFormat has schema-default General. Its
        // absence of a literal code must not inherit a parent's custom code.
        // Preserve it in raw XML rather than inventing a stored format string.
        if format.apply_number_format == Some(true) {
            break;
        }
        current = format.xf_id;
    }
    let code = format_id
        .and_then(|id| {
            workbook
                .styles
                .number_formats
                .iter()
                .find(|format| format.id == id)
        })
        .map(|format| copied(&format.format_code, budget))
        .transpose()?;
    let mut style = CellStyle {
        style_index: explicit.then_some(index),
        number_format_id: format_id,
        number_format_code: code,
        number_format_origin: if format_id.is_some() {
            NumberFormatOrigin::Custom
        } else {
            NumberFormatOrigin::Unresolved
        },
        xf_id: workbook.styles.cell_formats[index as usize].xf_id,
        apply_number_format: format_id.map(|_| true),
        ..CellStyle::default()
    };
    if let Some(id) = format_id {
        budget.metadata_item()?;
        style.effective_number_format = Some(Box::new(EffectiveNumberFormat {
            style_index: index,
            source: copied(source, budget)?,
            base_xf_id: style.xf_id,
            number_format_id: id,
            number_format_code: copied_option(style.number_format_code.as_deref(), budget)?,
            number_format_origin: NumberFormatOrigin::Custom,
        }));
    }
    Ok(Some(style))
}

fn stored_data(
    node: Option<&XmlNode>,
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
) -> Result<StoredCell, PackageError> {
    let Some(node) = node else {
        return Ok(StoredCell {
            storage_type: CellStorageType::Blank,
            value: Some(CellValue::Blank),
            ..StoredCell::default()
        });
    };
    let text = bounded_text(node, budget)?;
    let type_attribute = copied_option(attr(node, "Type"), budget)?;
    let raw_value = RawValue::from_present_text(copied(&text, budget)?);
    let scalar = scalar_text(&text);
    let (storage_type, mut value) = match type_attribute.as_deref() {
        Some("String") => (
            CellStorageType::String,
            Some(CellValue::String(copied(&text, budget)?)),
        ),
        Some("Number") => (
            CellStorageType::Number,
            scalar
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .map(CellValue::Number),
        ),
        Some("Boolean") => (
            CellStorageType::Boolean,
            match scalar {
                "1" | "true" => Some(CellValue::Boolean(true)),
                "0" | "false" => Some(CellValue::Boolean(false)),
                _ => None,
            },
        ),
        Some("DateTime") => (
            CellStorageType::Date,
            Some(CellValue::Date(copied(&text, budget)?)),
        ),
        Some("Error") => (
            CellStorageType::Error,
            Some(CellValue::Error(copied(&text, budget)?)),
        ),
        _ => (CellStorageType::Unknown, None),
    };
    if storage_type != CellStorageType::String && !node.children.is_empty() {
        value = None;
    }
    let value = if value.is_none() {
        warning(
            workbook,
            budget,
            "xml2003_unsupported_cell_value",
            "A Data type or scalar is unsupported; exact saved text and type remain retained",
        )?;
        Some(CellValue::Unsupported {
            storage_type: copied_option(type_attribute.as_deref(), budget)?,
            raw: Some(copied(&text, budget)?),
        })
    } else {
        value
    };
    Ok(StoredCell {
        storage_type,
        type_attribute,
        raw_value,
        source_text: (storage_type == CellStorageType::String)
            .then(|| copied(&text, budget))
            .transpose()?,
        rich_text: None,
        value,
    })
}

fn names(
    node: &XmlNode,
    scope: NameScope,
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    if let Some(names) = one_ss(node, "Names")? {
        for node in children_ss(names, "NamedRange") {
            budget.metadata_item()?;
            match &scope {
                NameScope::Sheet { sheet_id } => budget.text(sheet_id)?,
                NameScope::Unresolved { local_sheet_id } => budget.text(local_sheet_id)?,
                NameScope::Workbook => {}
            }
            workbook.defined_names.push(DefinedName {
                name: copied(
                    attr(node, "Name").ok_or_else(|| malformed("NamedRange lacks Name"))?,
                    budget,
                )?,
                definition: copied(
                    attr(node, "RefersTo").ok_or_else(|| malformed("NamedRange lacks RefersTo"))?,
                    budget,
                )?,
                scope: scope.clone(),
                hidden: bool_attr(node, "Hidden")?,
                attributes: counted_attributes(node, budget)?,
                resolved_ranges: Vec::new(),
            });
        }
    }
    Ok(())
}

fn coordinate(relative: u32, origin: u32) -> Result<u32, PackageError> {
    origin
        .checked_add(relative)
        .and_then(|n| n.checked_sub(1))
        .ok_or_else(|| malformed("SpreadsheetML2003 coordinate overflow"))
}

fn worksheet(
    node: &XmlNode,
    order: u32,
    map: &StyleMap,
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
) -> Result<Sheet, PackageError> {
    budget.metadata_item()?;
    let mut sheet = Sheet::new(
        format!("xml2003-sheet-{}", order + 1),
        copied(
            attr(node, "Name").ok_or_else(|| malformed("Worksheet lacks Name"))?,
            budget,
        )?,
        order,
        PART,
    );
    budget.text(&sheet.id)?;
    budget.text(&sheet.part)?;
    let selected = budget.includes_sheet(order);
    if selected {
        names(
            node,
            NameScope::Sheet {
                sheet_id: copied(&sheet.id, budget)?,
            },
            workbook,
            budget,
        )?;
    }
    if let Some(options) = node
        .children
        .iter()
        .find(|node| node.is(EXCEL, "WorksheetOptions"))
    {
        if let Some(visible) = options
            .children
            .iter()
            .find(|node| node.is(EXCEL, "Visible"))
        {
            sheet.visibility = match scalar_text(simple_text(visible)?) {
                "SheetHidden" => SheetVisibility::Hidden,
                "SheetVeryHidden" => SheetVisibility::VeryHidden,
                "SheetVisible" => SheetVisibility::Visible,
                _ => {
                    warning(
                        workbook,
                        budget,
                        "xml2003_unknown_visibility",
                        "Unknown saved worksheet visibility remains in original XML",
                    )?;
                    SheetVisibility::Visible
                }
            };
        }
    }
    if !selected {
        return Ok(sheet);
    }
    // Excel's documented behavior is to consume the first Table. Other tables
    // remain in the complete source tree, without merging their grids.
    let mut tables = children_ss(node, "Table");
    let Some(table) = tables.next() else {
        return Ok(sheet);
    };
    if tables.next().is_some() {
        warning(
            workbook,
            budget,
            "xml2003_multiple_tables",
            "Only the first Table supplies cells, following Excel's documented behavior; all tables remain in source XML",
        )?;
    }
    // The published 2003 XSD makes these two Table attributes unqualified,
    // unlike the explicitly qualified ss:Index and ss:Span attributes.
    let top = table
        .attr("TopCell")
        .map(|value| legacy_uint(value, "TopCell"))
        .transpose()?
        .unwrap_or(1);
    let left = table
        .attr("LeftCell")
        .map(|value| legacy_uint(value, "LeftCell"))
        .transpose()?
        .unwrap_or(1);
    CellAddress::new(top, left).map_err(|error| malformed(error.to_string()))?;
    let table_style = attr(table, "StyleID");
    let mut column_next = 1_u32;
    let mut column_styles = Vec::new();
    for column in children_ss(table, "Column") {
        budget.metadata_item()?;
        let relative = positive(column, "Index", column_next)?;
        if relative < column_next {
            return Err(malformed(
                "SpreadsheetML2003 columns overlap or move backwards",
            ));
        }
        let span = uint_attr(column, "Span", 0)?;
        let last_relative = relative
            .checked_add(span)
            .ok_or_else(|| malformed("column span overflow"))?;
        let first = coordinate(relative, left)?;
        let last = coordinate(last_relative, left)?;
        CellAddress::new(top, last).map_err(|error| malformed(error.to_string()))?;
        sheet.columns.push(ColumnMetadata {
            first,
            last,
            hidden: bool_attr(column, "Hidden")?,
            style_index: style_index(attr(column, "StyleID"), map),
            attributes: counted_attributes(column, budget)?,
        });
        column_styles.push(attr(column, "StyleID"));
        column_next = last_relative
            .checked_add(1)
            .ok_or_else(|| malformed("column index overflow"))?;
    }
    let mut row_next = 1_u32;
    let mut active_merges: Vec<CellRange> = Vec::new();
    for row in children_ss(table, "Row") {
        budget.metadata_item()?;
        let relative = positive(row, "Index", row_next)?;
        if relative < row_next {
            return Err(malformed(
                "SpreadsheetML2003 rows overlap or move backwards",
            ));
        }
        let row_number = coordinate(relative, top)?;
        CellAddress::new(row_number, left).map_err(|error| malformed(error.to_string()))?;
        active_merges.retain(|range| range.end().row() >= row_number);
        let span = uint_attr(row, "Span", 0)?;
        if span != 0 {
            // Row spans describe repeated row formatting, never cell records.
            warning(
                workbook,
                budget,
                "xml2003_row_span",
                "Repeated row formatting is retained as source Span; no repeated cells are created",
            )?;
        }
        sheet.rows.push(RowMetadata {
            row: row_number,
            hidden: bool_attr(row, "Hidden")?,
            style_index: style_index(attr(row, "StyleID"), map),
            attributes: counted_attributes(row, budget)?,
        });
        let mut column_next = 1_u32;
        for node in children_ss(row, "Cell") {
            budget.cell()?;
            let relative_column = positive(node, "Index", column_next)?;
            if relative_column < column_next {
                return Err(malformed(
                    "SpreadsheetML2003 cells overlap or move backwards",
                ));
            }
            let column_number = coordinate(relative_column, left)?;
            let address = CellAddress::new(row_number, column_number)
                .map_err(|error| malformed(error.to_string()))?;
            if active_merges.iter().any(|range| range.contains(address)) {
                return Err(malformed(
                    "SpreadsheetML2003 cell lies inside a previous merge or duplicates a cell",
                ));
            }
            let data = one_ss(node, "Data")?;
            let mut cell = Cell::new(address, stored_data(data, workbook, budget)?);
            if let Some(expression) = attr(node, "Formula") {
                budget.metadata_item()?;
                let reference = copied_option(attr(node, "ArrayRange"), budget)?;
                cell.formula = Some(Box::new(Formula {
                    text: copied(expression, budget)?,
                    kind: if reference.is_some() {
                        FormulaKind::Array
                    } else {
                        FormulaKind::Normal
                    },
                    reference,
                    attributes: counted_attributes(node, budget)?,
                    cache: CachedResult {
                        raw: clone_raw(&cell.stored.raw_value, budget)?,
                        value: if data.is_some() {
                            counted_cell_value(&cell.stored.value, budget)?
                        } else {
                            None
                        },
                        freshness: CacheFreshness::Unknown,
                    },
                    ..Formula::default()
                }));
            }
            let column_index = sheet
                .columns
                .partition_point(|column| column.last < column_number);
            let column_style = sheet
                .columns
                .get(column_index)
                .filter(|column| column.first <= column_number)
                .and_then(|_| column_styles[column_index]);
            let (selected, origin) = if let Some(id) = attr(node, "StyleID") {
                (Some(id), "cell")
            } else if let Some(id) = attr(row, "StyleID") {
                (Some(id), "row")
            } else if let Some(id) = column_style {
                (Some(id), "column")
            } else if table_style.is_some() {
                (table_style, "table")
            } else {
                (None, "default")
            };
            let selected_index = selected
                .and_then(|id| map.ids.get(id).copied())
                .or_else(|| {
                    if selected.is_none() {
                        map.default
                    } else {
                        None
                    }
                });
            if selected.is_some() && selected_index.is_none() {
                warning(
                    workbook,
                    budget,
                    "xml2003_unknown_style",
                    "A saved StyleID is unresolved; no default style is substituted",
                )?;
            }
            cell.style = cell_style(selected_index, origin == "cell", origin, workbook, budget)?;
            if let Some(target) = attr(node, "HRef") {
                budget.metadata_item()?;
                sheet.hyperlinks.push(Hyperlink {
                    range: CellRange::single(address),
                    target: Some(copied(target, budget)?),
                    location: None,
                    display: None,
                    tooltip: copied_option(node.attr_ns(EXCEL, "HRefScreenTip"), budget)?,
                    relationship_id: None,
                });
            }
            if let Some(comment) = one_ss(node, "Comment")? {
                budget.metadata_item()?;
                let text = one_ss(comment, "Data")?
                    .map(|node| bounded_text(node, budget))
                    .transpose()?
                    .unwrap_or_default();
                cell.comments.push(Comment {
                    rich_text: None,
                    author: copied_option(attr(comment, "Author"), budget)?,
                    text: copied(&text, budget)?,
                    source_part: copied(PART, budget)?,
                });
            }
            let across = uint_attr(node, "MergeAcross", 0)?;
            let down = uint_attr(node, "MergeDown", 0)?;
            if across != 0 || down != 0 {
                budget.metadata_item()?;
                let end = CellAddress::new(
                    row_number
                        .checked_add(down)
                        .ok_or_else(|| malformed("merge row overflow"))?,
                    column_number
                        .checked_add(across)
                        .ok_or_else(|| malformed("merge column overflow"))?,
                )
                .map_err(|error| malformed(error.to_string()))?;
                let range =
                    CellRange::new(address, end).map_err(|error| malformed(error.to_string()))?;
                if active_merges
                    .iter()
                    .any(|existing| existing.intersects(range))
                {
                    return Err(malformed("SpreadsheetML2003 merged ranges overlap"));
                }
                sheet.merges.push(MergedRange::new(range));
                active_merges.push(range);
            }
            sheet.observed_bounds = Some(match sheet.observed_bounds {
                None => CellRange::single(address),
                Some(bounds) => bounds.include(address),
            });
            sheet.cells.push(cell);
            column_next = relative_column
                .checked_add(across)
                .and_then(|n| n.checked_add(1))
                .ok_or_else(|| malformed("cell index overflow"))?;
        }
        row_next = relative
            .checked_add(span)
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| malformed("row span overflow"))?;
        let last_row = coordinate(row_next - 1, top)?;
        CellAddress::new(last_row, left).map_err(|error| malformed(error.to_string()))?;
    }
    Ok(sheet)
}

fn counted_cell_value(
    value: &Option<CellValue>,
    budget: &mut Budget<'_>,
) -> Result<Option<CellValue>, PackageError> {
    if let Some(CellValue::String(text) | CellValue::Date(text) | CellValue::Error(text)) = value {
        budget.text(text)?;
    }
    if let Some(CellValue::Unsupported { storage_type, raw }) = value {
        if let Some(text) = storage_type {
            budget.text(text)?;
        }
        if let Some(text) = raw {
            budget.text(text)?;
        }
    }
    Ok(value.clone())
}

fn bounded_text(node: &XmlNode, budget: &Budget<'_>) -> Result<String, PackageError> {
    let mut stack = vec![node];
    let mut size = 0_u64;
    while let Some(node) = stack.pop() {
        size = size
            .checked_add(node.text.len() as u64)
            .ok_or_else(|| malformed("XML text size overflow"))?;
        Limits::check(
            "individual string bytes",
            size,
            budget.limits.max_string_bytes,
        )?;
        budget.check_time()?;
        stack.extend(&node.children);
    }
    Ok(node.descendant_text())
}

pub(super) fn extract(
    bytes: &[u8],
    file_name: Option<String>,
    budget: &mut Budget<'_>,
) -> Result<Workbook, PackageError> {
    Limits::check(
        "input bytes",
        bytes.len() as u64,
        budget.limits.max_input_bytes,
    )?;
    Limits::check(
        "part bytes",
        bytes.len() as u64,
        budget.limits.max_part_bytes,
    )?;
    let hash = FileHash::parse(&hex::encode(Sha256::digest(bytes)))
        .map_err(|_| malformed("invalid internal SHA-256"))?;
    let mut workbook = Workbook::new(
        SourceFile {
            sha256: hash,
            size_bytes: bytes.len() as u64,
            file_name,
        },
        DetectedFormat::XmlSpreadsheet2003,
        ExtractorInfo {
            name: env!("CARGO_PKG_NAME").into(),
            version: crate::EXTRACTOR_VERSION.into(),
            backend: "sparse-spreadsheetml2003-xml".into(),
            backend_version: crate::EXTRACTOR_VERSION.into(),
        },
    );
    let parser_bytes = parser_bytes(bytes, budget)?;
    let mut features = Features::new();
    let document = extensions::inventory(
        &parser_bytes,
        PART,
        &mut workbook.extension_content,
        budget,
        &mut features,
    )?;
    if !document.root.is(SS, "Workbook") {
        return Err(malformed("invalid SpreadsheetML2003 Workbook root"));
    }
    let root = &document.root;
    workbook.format_version = Some(copied("XML Spreadsheet 2002/2003", budget)?);
    let map = styles(root, &mut workbook, budget)?;
    names(root, NameScope::Workbook, &mut workbook, budget)?;
    if let Some(properties) = root
        .children
        .iter()
        .find(|node| node.is(OFFICE, "DocumentProperties"))
    {
        if let Some(application) = properties
            .children
            .iter()
            .find(|node| node.is(OFFICE, "Application"))
        {
            workbook.producer = Some(ProducerInfo {
                application: Some(copied(simple_text(application)?, budget)?),
                version: None,
                source_part: copied(PART, budget)?,
            });
        }
    }
    // DateTime Data is ISO lexical content, not a serial number. No date-system
    // default is assigned to a document with no saved Date1904 marker.
    if let Some(properties) = root
        .children
        .iter()
        .find(|node| node.is(EXCEL, "ExcelWorkbook"))
    {
        if let Some(date1904) = properties
            .children
            .iter()
            .find(|node| node.is(EXCEL, "Date1904"))
        {
            workbook.date_system_attribute = Some(copied(simple_text(date1904)?, budget)?);
            workbook.date_system = if scalar_text(&date1904.text).is_empty()
                || boolean(scalar_text(&date1904.text), "Date1904")?
            {
                DateSystem::Excel1904
            } else {
                DateSystem::Excel1900
            };
        }
    }
    for node in children_ss(root, "Worksheet") {
        Limits::check(
            "sheets",
            workbook.sheets.len() as u64 + 1,
            budget.limits.max_sheets,
        )?;
        let sheet = worksheet(
            node,
            workbook.sheets.len() as u32,
            &map,
            &mut workbook,
            budget,
        )?;
        workbook.sheets.push(sheet);
    }
    budget.metadata_item()?;
    workbook.package_parts.push(PackagePart {
        path: copied(PART, budget)?,
        content_type: Some(copied("application/xml", budget)?),
        size_bytes: bytes.len() as u64,
        coverage: CoverageStatus::PresentButUnsupported,
    });
    let has_cells = workbook.sheets.iter().any(|sheet| !sheet.cells.is_empty());
    let has_formulas = workbook
        .sheets
        .iter()
        .flat_map(|sheet| &sheet.cells)
        .any(|cell| cell.formula.is_some());
    let has_styles = !workbook.styles.cell_formats.is_empty();
    for (feature, present) in [
        ("sheet_metadata", !workbook.sheets.is_empty()),
        ("cells", has_cells),
        ("typed_values", has_cells),
        ("formulas", has_formulas),
        ("formula_metadata", has_formulas),
        (
            "merged_ranges",
            workbook.sheets.iter().any(|sheet| !sheet.merges.is_empty()),
        ),
        (
            "row_column_metadata",
            workbook
                .sheets
                .iter()
                .any(|sheet| !sheet.rows.is_empty() || !sheet.columns.is_empty()),
        ),
        ("number_formats", has_styles),
        ("style_inheritance", has_styles),
        ("defined_names", !workbook.defined_names.is_empty()),
        (
            "hyperlinks",
            workbook
                .sheets
                .iter()
                .any(|sheet| !sheet.hyperlinks.is_empty()),
        ),
        (
            "comments",
            workbook
                .sheets
                .iter()
                .flat_map(|sheet| &sheet.cells)
                .any(|cell| !cell.comments.is_empty()),
        ),
        ("extension_content", true),
    ] {
        budget.metadata_item()?;
        let mut coverage = FeatureCoverage::new(
            copied(feature, budget)?,
            if present {
                CoverageStatus::Extracted
            } else {
                CoverageStatus::NotPresent
            },
        );
        if present {
            coverage.parts.push(copied(PART, budget)?);
            coverage.sheet_ids = workbook
                .sheets
                .iter()
                .map(|sheet| copied(&sheet.id, budget))
                .collect::<Result<_, _>>()?;
        }
        if feature == "row_column_metadata" {
            coverage.detail = Some(copied(
                "Saved SpreadsheetML2003 dimensions are in points; column width is not an OOXML character width",
                budget,
            )?);
        }
        if feature == "formulas" {
            coverage.detail = Some(copied(
                "Original R1C1 Formula attributes and saved Data caches are retained; no formula is evaluated or converted to A1",
                budget,
            )?);
        }
        workbook.coverage.push(coverage);
    }
    budget.metadata_item()?;
    let mut coverage = FeatureCoverage::new(
        "xml2003_uninterpreted_metadata",
        CoverageStatus::PresentButUnsupported,
    );
    coverage.parts.push(copied(PART, budget)?);
    coverage.detail = Some(copied(
        "Source XML content, number formats, workbook/worksheet options and unknown elements are retained; decorative formatting is omitted and remaining metadata semantics are not fully interpreted",
        budget,
    )?);
    workbook.coverage.push(coverage);
    workbook.extraction_status = ExtractionStatus::Partial;
    for coverage in &mut workbook.coverage {
        let incomplete =
            workbook
                .diagnostics
                .iter()
                .any(|diagnostic| match coverage.feature.as_str() {
                    "typed_values" => diagnostic.code == "xml2003_unsupported_cell_value",
                    "number_formats" | "style_inheritance" => matches!(
                        diagnostic.code.as_str(),
                        "xml2003_unknown_style"
                            | "xml2003_unknown_parent_style"
                            | "xml2003_style_cycle"
                    ),
                    "row_column_metadata" => diagnostic.code == "xml2003_row_span",
                    "sheet_metadata" => diagnostic.code == "xml2003_unknown_visibility",
                    _ => false,
                });
        if incomplete {
            coverage.status = CoverageStatus::PresentButUnsupported;
        }
    }
    budget.check_time()?;
    Ok(workbook)
}
