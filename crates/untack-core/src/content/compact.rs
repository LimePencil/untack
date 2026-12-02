use super::{PreparedSheet, check_time};
use crate::{
    address::{AddressError, CellAddress, CellRange, MAX_COLUMNS},
    extract::{BaseNumberFormat, base_number_format},
    limits::Limits,
    model::Styles,
    package::PackageError,
};
use quick_xml::{XmlVersion, events::Event, name::ResolveResult, reader::NsReader};
use std::{collections::BTreeSet, time::Instant};

#[derive(Debug)]
pub(super) enum Compaction {
    Canonical,
    Dense { inspected: u64, omittable: u64 },
    Prepared(PreparedSheet),
}

const DENSITY_SAMPLE_CELLS: u64 = 4096;

fn malformed(message: impl Into<String>) -> PackageError {
    PackageError::MalformedPackage(message.into())
}

fn safe_blank_formats(
    styles: &Styles,
    limits: &Limits,
    started: Instant,
) -> Result<Vec<bool>, PackageError> {
    let mut custom_ids = BTreeSet::new();
    for format in &styles.number_formats {
        check_time(limits, started)?;
        custom_ids.insert(format.id);
    }
    let resolved = |id: Option<u32>| id.is_none_or(|id| id <= 163 || custom_ids.contains(&id));
    styles
        .cell_formats
        .iter()
        .map(|format| {
            check_time(limits, started)?;
            if !resolved(format.number_format_id) {
                return Ok(false);
            }
            let safe = match base_number_format(format, &styles.cell_style_formats) {
                BaseNumberFormat::Direct => true,
                BaseNumberFormat::Inherited(base) => {
                    base.apply_number_format == Some(false) || resolved(base.number_format_id)
                }
                BaseNumberFormat::Unresolved => false,
            };
            Ok(safe)
        })
        .collect()
}

/// Remove only self-closing, explicitly addressed numeric blanks with ordinary
/// r/s attributes. Every other cell and every metadata byte is handed unchanged
/// to the canonical parser. Namespace changes, MC branches and implicit cell
/// coordinates use the complete canonical path. Standard namespace prefixes
/// and unrelated extension metadata are accepted. No cell-sized XML tree or
/// vector of omitted ranges is allocated here.
pub(super) fn compact_sheet(
    bytes: &[u8],
    styles: &Styles,
    safe_blank_formats_cache: &mut Option<Vec<bool>>,
    limits: &Limits,
    previous_cells: u64,
    started: Instant,
) -> Result<Compaction, PackageError> {
    Limits::check(
        "XML part bytes",
        bytes.len() as u64,
        limits.max_xml_part_bytes,
    )?;
    let Ok(input) = std::str::from_utf8(bytes) else {
        return Ok(Compaction::Canonical);
    };
    let mut reader = NsReader::from_str(input);
    reader.config_mut().check_end_names = true;
    reader.config_mut().check_comments = true;
    reader.config_mut().allow_unmatched_ends = false;
    let mut stack: Vec<String> = Vec::new();
    let mut output = Vec::new();
    let mut copied_to = 0usize;
    let mut nodes = 0u64;
    let mut cells = 0u64;
    let mut omitted = 0u64;
    let mut row = None;
    let mut row_columns = [0u64; (MAX_COLUMNS as usize).div_ceil(u64::BITS as usize)];
    let mut observed_bounds: Option<CellRange> = None;
    let mut standard_root = false;
    let safe_formats = match safe_blank_formats_cache {
        Some(formats) => formats,
        None => safe_blank_formats_cache.insert(safe_blank_formats(styles, limits, started)?),
    };
    let mut column_styles = false;
    let mut row_format = false;
    loop {
        check_time(limits, started)?;
        // The unread slice gives original byte offsets even when the reader consumed a BOM.
        let event_start = bytes.len() - reader.get_ref().len();
        let (namespace, event) = reader
            .read_resolved_event()
            .map_err(|error| malformed(error.to_string()))?;
        let spreadsheet = matches!(namespace, ResolveResult::Bound(namespace)
            if matches!(namespace.as_ref(), crate::xml::SPREADSHEET_NS | crate::xml::STRICT_SPREADSHEET_NS));
        let empty = matches!(&event, Event::Empty(_));
        match event {
            Event::Start(event) | Event::Empty(event) => {
                nodes += 1;
                Limits::check("XML nodes", nodes, limits.max_xml_nodes)?;
                Limits::check("XML depth", stack.len() as u64 + 1, limits.max_xml_depth)?;
                Limits::check(
                    "XML name bytes",
                    event.name().as_ref().len() as u64,
                    limits.max_xml_name_bytes,
                )?;
                let local_name = event.local_name();
                let name = local_name.as_ref();
                let is_cell = name == "c";
                let mut reference = None;
                let mut style_attribute = None;
                let mut simple = empty;
                let mut plain_attributes = true;
                for attr in event.attributes() {
                    let attr = attr.map_err(|error| malformed(error.to_string()))?;
                    if attr.key.as_namespace_binding().is_some() && attr.value.contains('&') {
                        return Ok(Compaction::Canonical);
                    }
                    if is_cell {
                        plain_attributes &= !attr.value.contains(['&', '<']);
                        match attr.key.as_ref() {
                            "r" => reference = Some(attr.value),
                            "s" => style_attribute = Some(attr),
                            _ => simple = false,
                        }
                    }
                }
                if stack.is_empty() && name == "worksheet" {
                    standard_root = spreadsheet;
                    if !standard_root {
                        return Ok(Compaction::Canonical);
                    }
                }
                if name == "row" && stack.as_slice() == ["worksheet", "sheetData"] {
                    row = None;
                    row_format = false;
                    row_columns.fill(0);
                    for attr in event.attributes() {
                        let attr = attr.map_err(|error| malformed(error.to_string()))?;
                        if attr.key.as_ref() == "r" {
                            row = attr.value.parse::<u32>().ok();
                        }
                        if attr.key.as_ref() == "customFormat" {
                            let normalized = attr
                                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .map_err(|error| malformed(error.to_string()))?;
                            let value = normalized.trim_matches([' ', '\t', '\r', '\n']);
                            row_format = value == "1" || value.eq_ignore_ascii_case("true");
                        }
                    }
                    if row.is_none() {
                        return Ok(Compaction::Canonical);
                    }
                }
                if name == "col" {
                    let direct_column = stack.as_slice() == ["worksheet", "cols"];
                    if direct_column || spreadsheet {
                        for attr in event.attributes() {
                            let attr = attr.map_err(|error| malformed(error.to_string()))?;
                            if attr.key.as_ref() == "style" {
                                // Compatibility branches and late columns can
                                // affect the inherited style of an earlier blank.
                                if !direct_column || cells != 0 {
                                    return Ok(Compaction::Canonical);
                                }
                                column_styles = true;
                            }
                        }
                    }
                }
                if name == "dimension" {
                    if !spreadsheet || stack.as_slice() != ["worksheet"] {
                        return Ok(Compaction::Canonical);
                    }
                    let mut valid = false;
                    for attr in event.attributes() {
                        let attr = attr.map_err(|error| malformed(error.to_string()))?;
                        if attr.key.as_ref() == "ref" {
                            valid = attr.value.parse::<CellRange>().is_ok();
                        }
                    }
                    if !valid {
                        return Ok(Compaction::Canonical);
                    }
                }
                // The secondary reader matches these names without checking
                // their parent. Avoid letting unexpected nested records reach
                // its unchecked coordinate arithmetic.
                if (is_cell && stack.as_slice() != ["worksheet", "sheetData", "row"])
                    || (name == "row" && stack.as_slice() != ["worksheet", "sheetData"])
                    || (name == "sheetData" && stack.as_slice() != ["worksheet"])
                {
                    return Ok(Compaction::Canonical);
                }
                if !spreadsheet
                    && matches!(
                        name,
                        "worksheet"
                            | "dimension"
                            | "row"
                            | "sheetData"
                            | "c"
                            | "v"
                            | "f"
                            | "is"
                            | "t"
                            | "r"
                            | "rPh"
                    )
                {
                    return Ok(Compaction::Canonical);
                }
                if standard_root && is_cell {
                    cells += 1;
                    Limits::check(
                        "cells",
                        previous_cells.saturating_add(cells),
                        limits.max_cells,
                    )?;
                    // The canonical parser validates and decodes escaped attributes.
                    if !plain_attributes {
                        return Ok(Compaction::Canonical);
                    }
                    let Some(reference) = reference else {
                        return Ok(Compaction::Canonical);
                    };
                    let address: CellAddress = match reference.parse() {
                        Ok(address) => address,
                        Err(AddressError::OutOfBounds) => return Ok(Compaction::Canonical),
                        Err(_) => {
                            return Err(malformed(format!("invalid cell address: {reference}")));
                        }
                    };
                    if Some(address.row()) != row {
                        return Err(malformed(format!(
                            "cell {address} is outside containing row"
                        )));
                    }
                    let column = address.column() - 1;
                    let word = &mut row_columns[(column / u64::BITS) as usize];
                    let bit = 1 << (column % u64::BITS);
                    if *word & bit != 0 {
                        return Err(malformed(format!("duplicate cell {address}")));
                    }
                    *word |= bit;
                    observed_bounds = Some(match observed_bounds {
                        Some(bounds) => bounds.include(address),
                        None => CellRange::single(address),
                    });
                    let style = match style_attribute
                        .as_ref()
                        .map(|attr| {
                            attr.value
                                .trim_matches([' ', '\t', '\r', '\n'])
                                .parse::<u32>()
                        })
                        .transpose()
                    {
                        Ok(style) => style,
                        // The evidence reader retains invalid source style
                        // attributes and diagnoses the unresolved format.
                        // Compaction must not reject or discard that evidence.
                        Err(_) => return Ok(Compaction::Canonical),
                    };
                    // Preserve cells whose style would produce a diagnostic.
                    let index = style.unwrap_or(0);
                    if !styles.cell_formats.is_empty() || style.is_some() {
                        simple &= safe_formats.get(index as usize).copied().unwrap_or(false);
                    }
                    // Keep inheritance-dependent blanks so the canonical
                    // resolver still diagnoses row/column conflicts, invalid
                    // references and ambiguous format application.
                    simple &= style.is_some() || (!row_format && !column_styles);
                    if simple {
                        Limits::check(
                            "XML attribute bytes",
                            reference.len() as u64,
                            limits.max_string_bytes,
                        )?;
                        if let Some(attr) = style_attribute
                            && attr.value.len() as u64 > limits.max_string_bytes
                        {
                            // Whitespace normalization can only shorten entity-free values.
                            let value = attr
                                .normalized_value(XmlVersion::Implicit1_0)
                                .map_err(|error| malformed(error.to_string()))?;
                            Limits::check(
                                "XML attribute bytes",
                                value.len() as u64,
                                limits.max_string_bytes,
                            )?;
                        }
                        output.extend_from_slice(&bytes[copied_to..event_start]);
                        copied_to = bytes.len() - reader.get_ref().len();
                        omitted += 1;
                    }
                    // This bounded sample only selects the performance path.
                    // The canonical reader validates the complete original
                    // sheet after an early dense decision.
                    if cells == DENSITY_SAMPLE_CELLS && omitted < cells.div_ceil(2) {
                        return Ok(Compaction::Dense {
                            inspected: cells,
                            omittable: omitted,
                        });
                    }
                }
                if !empty {
                    stack.push(name.to_owned());
                }
            }
            Event::End(_) => {
                stack.pop();
            }
            Event::DocType(_) => return Ok(Compaction::Canonical),
            Event::Eof => break,
            _ => (),
        }
    }
    output.extend_from_slice(&bytes[copied_to..]);
    Ok(Compaction::Prepared(PreparedSheet {
        bytes: output,
        omitted,
        observed_bounds,
        cells,
        values: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(body: &str, limits: &Limits) -> Result<Compaction, PackageError> {
        let xml = format!(
            "<worksheet xmlns=\"{}\"><sheetData>{body}</sheetData></worksheet>",
            crate::xml::SPREADSHEET_NS
        );
        compact_sheet(
            xml.as_bytes(),
            &Styles::default(),
            &mut None,
            limits,
            0,
            Instant::now(),
        )
    }

    #[test]
    fn drops_only_simple_blanks_and_keeps_full_observed_bounds() {
        let result = scan("<row r=\"1\"><c r=\"A1\"/><c r=\"B1\"><v>1.000</v></c><c r=\"C1\"><f>SUM(B1)</f></c><c r=\"D1\"><v/></c><c r=\"E1\"/></row>", &Limits::default()).unwrap();
        let Compaction::Prepared(prepared) = result else {
            panic!("expected compacted worksheet");
        };
        assert_eq!(prepared.omitted, 2);
        assert_eq!(prepared.observed_bounds.unwrap().to_string(), "A1:E1");
        let xml = String::from_utf8(prepared.bytes).unwrap();
        assert!(!xml.contains("r=\"A1\""));
        assert!(xml.contains("<v>1.000</v>"));
        assert!(xml.contains("<f>SUM(B1)</f>"));
        assert!(xml.contains("<v/>"));
    }

    #[test]
    fn duplicate_or_wrong_row_blank_cells_are_not_hidden() {
        for body in [
            "<row r=\"1\"><c r=\"A1\"/><c r=\"A1\"/></row>",
            "<row r=\"1\"><c r=\"XFD1\"/><c r=\"A1\"/><c r=\"XFD1\"/></row>",
            "<row r=\"1\"><c r=\"A2\"/></row>",
        ] {
            assert!(scan(body, &Limits::default()).is_err());
        }
    }

    #[test]
    fn unordered_blank_columns_can_repeat_in_different_rows() {
        let body = "<row r=\"1\"><c r=\"XFD1\"/><c r=\"A1\"/></row><row r=\"2\"><c r=\"XFD2\"/><c r=\"A2\"/></row>";
        let Compaction::Prepared(prepared) = scan(body, &Limits::default()).unwrap() else {
            panic!("expected compacted worksheet");
        };
        assert_eq!(prepared.omitted, 4);
        assert_eq!(prepared.observed_bounds.unwrap().to_string(), "A1:XFD2");
    }

    #[test]
    fn cell_attribute_validation_precedes_cell_limits_and_fallback() {
        let limits = Limits {
            max_cells: 0,
            ..Limits::default()
        };
        assert!(matches!(
            scan(
                "<row r=\"1\"><c r=\"A&#49;\" s=\"0\" s=\"1\"/></row>",
                &limits
            ),
            Err(PackageError::MalformedPackage(_))
        ));
        assert!(matches!(
            scan("<row r=\"1\"><c r=\"A&#49;\"/></row>", &limits),
            Err(PackageError::Limit(_))
        ));
    }

    #[test]
    fn namespace_scopes_and_implicit_coordinates_use_full_parser() {
        for body in [
            "<row r=\"1\"><c r=\"A1\"/><c><v>2</v></c></row>",
            "<row r=\"1\" xmlns=\"urn:foreign\"><c r=\"A1\"/></row>",
            "<row r=\"1\"><c r=\"A&#49;\"/></row>",
        ] {
            assert!(matches!(
                scan(body, &Limits::default()).unwrap(),
                Compaction::Canonical
            ));
        }
    }

    #[test]
    fn omitted_records_still_consume_cell_and_xml_node_limits() {
        let body = "<row r=\"1\"><c r=\"A1\"/><c r=\"B1\"/></row>";
        let limits = Limits {
            max_cells: 1,
            ..Limits::default()
        };
        assert!(
            scan(body, &limits)
                .unwrap_err()
                .to_string()
                .contains("cells")
        );
        let limits = Limits {
            max_xml_nodes: 4,
            ..Limits::default()
        };
        assert!(
            scan(body, &limits)
                .unwrap_err()
                .to_string()
                .contains("XML nodes")
        );
    }
}
