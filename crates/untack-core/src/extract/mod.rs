//! Sparse, read-only OOXML extraction. Values are stored evidence, never recalculated.

use crate::address::{CellAddress, CellRange};
use crate::limits::Limits;
use crate::model::*;
use crate::package::{Package, PackageError, Relationship, TargetMode, read_input_bytes};
use crate::spreadsheet::{OpenOptions, includes_sheet};
use crate::xml::{XmlDocument, XmlError, XmlName, XmlNode, parse_xml, parse_xml_with_charts};
use canonical_runs::DeferredCells;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Instant;
use strings::parse_strings;
use styles::{WorkbookStyles, parse_styles};

mod chart_content;
mod drawing_text;

mod canonical_runs;
mod cell_metadata;
mod core_properties;
mod delimited;
mod extended_metadata;
mod extensions;
mod inventory;
mod legacy_xml;
mod pivots;
mod read_cells;
mod shared_formulas;
mod sheet_inventory;
mod sheet_rules;
mod strings;
mod styles;
mod vendor_extensions;
mod worksheet;

#[doc(hidden)]
pub use canonical_runs::{
    CanonicalOutput, CanonicalSnapshot, extract_canonical_path,
    extract_canonical_with_output_limit, extract_compact_canonical_path,
};
pub use delimited::{DelimitedFormat, extract_delimited_bytes, extract_delimited_path};
pub(crate) use delimited::{delimited_cursor_revision, extract_delimited_bytes_with_options};
pub use read_cells::{
    CellsReadSnapshot, RangeReadSnapshot, extract_cells_read_path, extract_range_read_path,
    extract_range_read_path_with_format,
};
pub use sheet_inventory::{
    SheetInventory, SheetInventorySnapshot, SheetSummary, extract_sheet_inventory_path,
    extract_sheet_inventory_path_with_format,
};
pub(crate) use styles::{BaseNumberFormat, base_number_format};

const SPREADSHEET_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const STRICT_SPREADSHEET_NS: &str = "http://purl.oclc.org/ooxml/spreadsheetml/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const STRICT_REL_NS: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";
const EXTENDED_PROPERTIES_NS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties";
const STRICT_EXTENDED_PROPERTIES_NS: &str =
    "http://purl.oclc.org/ooxml/officeDocument/extendedProperties";

enum StyledBlankRetention {
    All,
    Inventory(BTreeMap<u32, u64>),
    Range(CellRange),
    RangeWithCounts {
        range: CellRange,
        omitted: BTreeMap<u32, u64>,
        repeated_rows: BTreeMap<usize, Vec<u64>>,
    },
    Canonical(BTreeMap<u32, DeferredCells>),
    Chunks {
        retain_for_hints: usize,
    },
}

/// Counts retained text, including repeated references to one shared string.
struct Budget<'a> {
    limits: &'a Limits,
    started: Instant,
    decoded_text: u64,
    cells: u64,
    metadata_items: u64,
    rich_text_nodes: BTreeMap<String, u64>,
    decoded_escape_contexts: BTreeMap<String, u64>,
    derive_formula_text: bool,
    include_charts: bool,
    snapshot_options: OpenOptions,
    unavailable_optional_parts: BTreeSet<String>,
    observed_xml_parts: inventory::ObservedXmlParts,
    styled_blanks: StyledBlankRetention,
    merge_counts: Option<BTreeMap<u32, usize>>,
    canonical_numbers_remaining: Option<u64>,
    canonical_compact_numbers: bool,
}

impl<'a> Budget<'a> {
    fn new(limits: &'a Limits, started: Instant) -> Self {
        Self {
            limits,
            started,
            decoded_text: 0,
            cells: 0,
            metadata_items: 0,
            rich_text_nodes: BTreeMap::new(),
            decoded_escape_contexts: BTreeMap::new(),
            derive_formula_text: true,
            include_charts: false,
            snapshot_options: OpenOptions::default(),
            unavailable_optional_parts: BTreeSet::new(),
            observed_xml_parts: inventory::ObservedXmlParts::default(),
            styled_blanks: StyledBlankRetention::All,
            merge_counts: None,
            canonical_numbers_remaining: None,
            canonical_compact_numbers: false,
        }
    }

    fn note_unavailable_optional_part(&mut self, part: &str) -> Result<(), PackageError> {
        if !self.unavailable_optional_parts.contains(part) {
            let path = copied(part, self)?;
            self.unavailable_optional_parts.insert(path);
        }
        Ok(())
    }

    fn check_time(&self) -> Result<(), PackageError> {
        self.limits.check_processing_time(self.started)?;
        Ok(())
    }

    fn includes_sheet(&self, order: u32) -> bool {
        includes_sheet(self.snapshot_options.sheet_indices.as_deref(), order)
    }

    fn text(&mut self, value: &str) -> Result<(), PackageError> {
        self.text_bytes(value.len())
    }

    fn text_bytes(&mut self, bytes: usize) -> Result<(), PackageError> {
        Limits::check(
            "individual string bytes",
            bytes as u64,
            self.limits.max_string_bytes,
        )?;
        self.decoded_text = self
            .decoded_text
            .checked_add(bytes as u64)
            .ok_or_else(|| malformed("decoded text counter overflow"))?;
        Limits::check(
            "decoded model text bytes",
            self.decoded_text,
            self.limits.max_decoded_text_bytes,
        )?;
        self.check_time()
    }

    fn metadata_item(&mut self) -> Result<(), PackageError> {
        self.metadata_items = self
            .metadata_items
            .checked_add(1)
            .ok_or_else(|| malformed("metadata counter overflow"))?;
        Limits::check(
            "metadata items",
            self.metadata_items,
            self.limits.max_metadata_items,
        )?;
        self.check_time()
    }

    fn cell(&mut self) -> Result<(), PackageError> {
        self.cells = self
            .cells
            .checked_add(1)
            .ok_or_else(|| malformed("cell counter overflow"))?;
        Limits::check("cells", self.cells, self.limits.max_cells)?;
        // Reading the clock per cell is a measurable share of parsing; every
        // TIME_CHECK_INTERVAL cells bounds the overrun to microseconds.
        if self.cells % TIME_CHECK_INTERVAL == 1 {
            self.check_time()?;
        }
        Ok(())
    }

    fn span_cells(&mut self, mut count: u64) -> Result<(), PackageError> {
        if count <= 1 {
            return if count == 0 { Ok(()) } else { self.cell() };
        }
        if self
            .cells
            .checked_add(count)
            .is_none_or(|end| end > self.limits.max_cells)
        {
            // The scalar path determines the first failing resource and its value.
            for _ in 0..count {
                self.cell()?;
            }
            return Ok(());
        }
        while count != 0 {
            let until_checkpoint =
                1 + (TIME_CHECK_INTERVAL - self.cells % TIME_CHECK_INTERVAL) % TIME_CHECK_INTERVAL;
            if count < until_checkpoint {
                self.cells += count;
                return Ok(());
            }
            self.cells += until_checkpoint;
            count -= until_checkpoint;
            self.check_time()?;
        }
        Ok(())
    }
}

/// Per-record loops read the clock once per this many iterations, starting
/// with the first, so a zero or exhausted time limit still fails immediately.
const TIME_CHECK_INTERVAL: u64 = 64;

#[cfg(test)]
mod span_budget_tests {
    use super::*;

    #[test]
    fn span_cells_preserve_scalar_counts_limits_and_checkpoints() {
        let started = Instant::now();
        for (max_cells, max_processing_millis) in [
            (256, u64::MAX),
            (256, 0),
            (64, 0),
            (64, u64::MAX),
            (u64::MAX, u64::MAX),
        ] {
            let limits = Limits {
                max_cells,
                max_processing_millis,
                ..Limits::default()
            };
            for initial in [0, 1, 62, 63, 64, 65, u64::MAX - 1] {
                for count in [0, 1, 2, 63, 64, 65, 129] {
                    let mut stock = Budget::new(&limits, started);
                    stock.cells = initial;
                    let mut span = Budget::new(&limits, started);
                    span.cells = initial;
                    let expected = (0..count).try_for_each(|_| stock.cell());
                    let actual = span.span_cells(count);
                    assert_eq!(
                        actual.map_err(|e| e.to_string()),
                        expected.map_err(|e| e.to_string())
                    );
                    assert_eq!(span.cells, stock.cells, "initial {initial}, count {count}");
                }
            }
        }
    }
}

fn malformed(message: impl Into<String>) -> PackageError {
    PackageError::MalformedPackage(message.into())
}

fn spreadsheet(node: &XmlNode) -> bool {
    crate::xml::is_spreadsheet_namespace(node.namespace())
}

fn children<'a>(node: &'a XmlNode, local: &str) -> impl Iterator<Item = &'a XmlNode> + Clone {
    node.children
        .iter()
        .filter(move |child| child.local_name() == local && spreadsheet(child))
}

fn singleton<'a>(node: &'a XmlNode, local: &str) -> Result<Option<&'a XmlNode>, PackageError> {
    let mut nodes = children(node, local);
    let first = nodes.next();
    if nodes.next().is_some() {
        return Err(malformed(format!("duplicate {local} element")));
    }
    Ok(first)
}

fn required_attr<'a>(node: &'a XmlNode, attribute: &str) -> Result<&'a str, PackageError> {
    node.attr(attribute)
        .ok_or_else(|| malformed(format!("{} is missing {attribute}", node.local_name())))
}

/// Schema scalar types collapse XML whitespace; source attributes stay intact.
/// Unicode whitespace outside XML's S production is not a schema separator.
fn scalar_text(value: &str) -> &str {
    value.trim_matches([' ', '\t', '\r', '\n'])
}

fn parse_uint(value: &str) -> Option<u32> {
    let text = scalar_text(value);
    // XML Schema 1.1 permits a minus sign with zero in unsigned types.
    if let Some(digits) = text.strip_prefix('-')
        && !digits.is_empty()
        && digits.bytes().all(|digit| digit == b'0')
    {
        return Some(0);
    }
    text.parse().ok()
}

fn uint(value: &str, context: &str) -> Result<u32, PackageError> {
    parse_uint(value).ok_or_else(|| malformed(format!("invalid {context}: {value}")))
}

fn optional_uint(node: &XmlNode, attribute: &str) -> Result<Option<u32>, PackageError> {
    node.attr(attribute)
        .map(|value| uint(value, attribute))
        .transpose()
}

fn boolean(value: &str, context: &str) -> Result<bool, PackageError> {
    if value == "1" || value.eq_ignore_ascii_case("true") {
        Ok(true)
    } else if value == "0" || value.eq_ignore_ascii_case("false") {
        Ok(false)
    } else {
        Err(malformed(format!("invalid {context}: {value}")))
    }
}

fn optional_bool(node: &XmlNode, attribute: &str) -> Result<Option<bool>, PackageError> {
    node.attr(attribute)
        .map(|value| boolean(scalar_text(value), attribute))
        .transpose()
}

/// An attribute in the relationships namespace, such as `id` or `embed`.
fn relationship_attr<'a>(node: &'a XmlNode, local: &str) -> Option<&'a str> {
    node.attr_ns(REL_NS, local)
        .or_else(|| node.attr_ns(STRICT_REL_NS, local))
}

fn relationship_id(node: &XmlNode) -> Option<&str> {
    relationship_attr(node, "id")
}

fn relationship<'a>(
    relationships: &'a [Relationship],
    id: &str,
) -> Result<&'a Relationship, PackageError> {
    relationships
        .iter()
        .find(|rel| rel.id == id)
        .ok_or_else(|| malformed(format!("missing relationship {id}")))
}

fn standard_relationship(rel: &Relationship, kind: &str) -> bool {
    rel.relationship_type == format!("{REL_NS}/{kind}")
        || rel.relationship_type == format!("{STRICT_REL_NS}/{kind}")
}

fn singleton_relationship<'a>(
    relationships: &'a [Relationship],
    suffix: &str,
) -> Result<Option<&'a Relationship>, PackageError> {
    let found: Vec<_> = relationships
        .iter()
        .filter(|rel| standard_relationship(rel, suffix))
        .collect();
    if found.len() > 1 {
        return Err(malformed(format!("duplicate {suffix} relationships")));
    }
    Ok(found.into_iter().next())
}

fn internal_target(rel: &Relationship) -> Result<&str, PackageError> {
    if rel.target_mode == TargetMode::External {
        return Err(malformed(format!(
            "required internal part has external relationship {}",
            rel.id
        )));
    }
    rel.resolved_target
        .as_deref()
        .ok_or_else(|| malformed(format!("relationship {} has no resolved part", rel.id)))
}

#[derive(Clone, Copy)]
struct WorkbookResource<'a> {
    part: &'a str,
    implicit: bool,
}

impl WorkbookResource<'_> {
    fn matches_root(self, root: &XmlNode, name: &str, kind: &str) -> Result<bool, PackageError> {
        let matches = root.local_name() == name && spreadsheet(root);
        if !matches && !self.implicit {
            return Err(malformed(format!("invalid {kind} root in {}", self.part)));
        }
        Ok(matches)
    }

    fn report_inference(
        self,
        kind: &str,
        diagnostics: &mut Vec<Diagnostic>,
        budget: &mut Budget<'_>,
    ) -> Result<(), PackageError> {
        if self.implicit {
            diagnostic(
                diagnostics,
                budget,
                "implicit_workbook_resource",
                &format!(
                    "Workbook has no {kind} relationship; read its canonical SpreadsheetML part"
                ),
                self.part,
                None,
                Severity::Warning,
            )?;
        }
        Ok(())
    }
}

fn workbook_resource<'a>(
    package: &'a Package,
    relationships: &'a [Relationship],
    kind: &str,
    recover_declared: bool,
) -> Result<Option<WorkbookResource<'a>>, PackageError> {
    if let Some(rel) = singleton_relationship(relationships, kind)? {
        return Ok(Some(WorkbookResource {
            part: internal_target(rel)?,
            implicit: false,
        }));
    }
    let path = format!("xl/{kind}.xml");
    let content_type =
        format!("application/vnd.openxmlformats-officedocument.spreadsheetml.{kind}+xml");
    Ok(package
        .implicit_workbook_resource(&path, &content_type, relationships, recover_declared)
        .map(|part| WorkbookResource {
            part,
            implicit: true,
        }))
}

fn optional_workbook_resource<'a>(
    package: &'a Package,
    relationships: &'a [Relationship],
    kind: &str,
    diagnostics: &mut Vec<Diagnostic>,
    budget: &mut Budget<'_>,
) -> Result<Option<WorkbookResource<'a>>, PackageError> {
    let result = workbook_resource(
        package,
        relationships,
        kind,
        budget.snapshot_options.recover_sheets,
    );
    match result {
        Ok(resource) => Ok(resource),
        Err(cause) if can_recover_part(&cause, budget) => {
            for rel in relationships
                .iter()
                .filter(|rel| standard_relationship(rel, kind))
            {
                budget.check_time()?;
                if let Some(part) = rel.resolved_target.as_deref() {
                    budget.note_unavailable_optional_part(part)?;
                }
            }
            diagnostic(
                diagnostics,
                budget,
                "unavailable_workbook_resource",
                &cause.to_string(),
                package.workbook_part(),
                None,
                Severity::Warning,
            )?;
            Ok(None)
        }
        Err(cause) => Err(cause),
    }
}

fn can_recover_part(cause: &PackageError, budget: &Budget<'_>) -> bool {
    budget.snapshot_options.recover_sheets
        && matches!(
            cause,
            PackageError::MissingPart(_)
                | PackageError::MalformedPackage(_)
                | PackageError::Xml(XmlError::Malformed(_))
        )
}

fn recover_optional_part<T>(
    result: Result<T, PackageError>,
    part: &str,
    code: &str,
    diagnostics: &mut Vec<Diagnostic>,
    budget: &mut Budget<'_>,
) -> Result<Option<T>, PackageError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(cause) if can_recover_part(&cause, budget) => {
            budget.note_unavailable_optional_part(part)?;
            diagnostic(
                diagnostics,
                budget,
                code,
                &cause.to_string(),
                part,
                None,
                Severity::Warning,
            )?;
            Ok(None)
        }
        Err(cause) => Err(cause),
    }
}

fn xml_part(
    package: &Package,
    part: &str,
    budget: &Budget<'_>,
) -> Result<XmlDocument, PackageError> {
    read_xml_part(package, part, budget, parse_xml)
}

fn xml_part_with_charts(
    package: &Package,
    part: &str,
    budget: &Budget<'_>,
) -> Result<XmlDocument, PackageError> {
    read_xml_part(package, part, budget, parse_xml_with_charts)
}

fn read_xml_part<T>(
    package: &Package,
    part: &str,
    budget: &Budget<'_>,
    parse: impl FnOnce(&[u8], &Limits) -> Result<T, XmlError>,
) -> Result<T, PackageError> {
    budget.check_time()?;
    let bytes = package.read_part_bytes(part)?;
    budget.check_time()?;
    let remaining = remaining_xml_limits(budget)?;
    let result =
        parse(&bytes, &remaining).map_err(|error| global_time_error(error.into(), budget))?;
    budget.check_time()?;
    Ok(result)
}

fn global_time_error(error: PackageError, budget: &Budget<'_>) -> PackageError {
    let processing_limit = match &error {
        PackageError::Limit(limit) | PackageError::Xml(XmlError::Limit(limit)) => {
            limit.resource == "processing milliseconds"
        }
        _ => false,
    };
    if processing_limit {
        let actual = (budget.started.elapsed().as_millis().min(u64::MAX as u128) as u64)
            .max(budget.limits.max_processing_millis.saturating_add(1));
        crate::limits::LimitError::new(
            "processing milliseconds",
            budget.limits.max_processing_millis,
            actual,
        )
        .into()
    } else {
        error
    }
}

fn remaining_xml_limits(budget: &Budget<'_>) -> Result<Limits, PackageError> {
    budget.check_time()?;
    let elapsed = budget.started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let mut remaining = budget.limits.clone();
    remaining.max_processing_millis = remaining.max_processing_millis.saturating_sub(elapsed);
    if remaining.max_processing_millis == 0 {
        return Err(crate::limits::LimitError::new(
            "processing milliseconds",
            budget.limits.max_processing_millis,
            elapsed.saturating_add(1),
        )
        .into());
    }
    Ok(remaining)
}

fn simple_text(node: &XmlNode) -> Result<&str, PackageError> {
    if !node.children.is_empty() {
        return Err(malformed(format!(
            "{} requires simple text content and cannot contain child elements",
            node.local_name()
        )));
    }
    Ok(&node.text)
}

fn property_text<'a>(root: &'a XmlNode, local: &str) -> Result<Option<&'a str>, PackageError> {
    let mut nodes = root
        .children
        .iter()
        .filter(|node| node.namespace() == root.namespace() && node.local_name() == local);
    let value = nodes.next().map(simple_text).transpose()?;
    if nodes.next().is_some() {
        return Err(malformed(format!("duplicate extended property {local}")));
    }
    Ok(value)
}

fn copied(value: &str, budget: &mut Budget<'_>) -> Result<String, PackageError> {
    budget.text(value)?;
    Ok(value.to_owned())
}

fn copied_option(
    value: Option<&str>,
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    value.map(|value| copied(value, budget)).transpose()
}

fn counted_attributes(
    node: &XmlNode,
    budget: &mut Budget<'_>,
) -> Result<BTreeMap<String, String>, PackageError> {
    counted_attributes_if(node, budget, |_| true)
}

fn counted_attributes_if(
    node: &XmlNode,
    budget: &mut Budget<'_>,
    retain: impl Fn(&XmlName) -> bool,
) -> Result<BTreeMap<String, String>, PackageError> {
    let mut result = BTreeMap::new();
    for attribute in &node.attributes {
        if extensions::formatting_attribute(node, &attribute.name) {
            continue;
        }
        if !retain(&attribute.name) {
            // The expanded key includes the braces around its namespace.
            let prefix = attribute
                .name
                .namespace
                .as_ref()
                .map_or(0, |ns| ns.len() + 2);
            budget.text_bytes(prefix + attribute.name.local_name.len())?;
            budget.text(&attribute.value)?;
            continue;
        }
        let key = match &attribute.name.namespace {
            Some(namespace) => format!("{{{namespace}}}{}", attribute.name.local_name),
            None => attribute.name.local_name.clone(),
        };
        budget.text(&key)?;
        let value = copied(&attribute.value, budget)?;
        result.insert(key, value);
    }
    Ok(result)
}

fn range(value: &str) -> Result<CellRange, PackageError> {
    value
        .parse()
        .map_err(|_| malformed(format!("invalid cell range: {value}")))
}

type Features = BTreeMap<String, (CoverageStatus, BTreeSet<String>)>;

fn mark(features: &mut Features, feature: &str, part: &str, unsupported: bool) {
    let state = if unsupported {
        CoverageStatus::PresentButUnsupported
    } else {
        CoverageStatus::Extracted
    };
    if let Some((status, parts)) = features.get_mut(feature) {
        if unsupported {
            *status = state;
        }
        if !parts.contains(part) {
            parts.insert(part.to_owned());
        }
    } else {
        features.insert(
            feature.to_owned(),
            (state, BTreeSet::from([part.to_owned()])),
        );
    }
}

fn diagnostic(
    output: &mut Vec<Diagnostic>,
    budget: &mut Budget<'_>,
    code: &str,
    message: &str,
    part: &str,
    source: Option<SourceRef>,
    severity: Severity,
) -> Result<(), PackageError> {
    let mut entry = Diagnostic::new(copied(code, budget)?, severity, copied(message, budget)?);
    entry.part = Some(copied(part, budget)?);
    entry.source = source;
    output.push(entry);
    Ok(())
}

fn source(hash: &FileHash, sheet_id: &str, address: CellAddress) -> SourceRef {
    SourceRef {
        file_hash: hash.clone(),
        sheet_id: sheet_id.to_owned(),
        range: CellRange::single(address),
    }
}

fn count_hint(
    node: &XmlNode,
    actual: usize,
    part: &str,
    budget: &mut Budget<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Result<bool, PackageError> {
    let Some(declared) = node.attr("count") else {
        return Ok(false);
    };
    let mismatch = parse_uint(declared).map(|count| count as usize) != Some(actual);
    if mismatch {
        diagnostic(
            diagnostics,
            budget,
            "declared_count_mismatch",
            &format!(
                "{} declares count={declared}; parsed {actual} actual records",
                node.local_name()
            ),
            part,
            None,
            Severity::Info,
        )?;
    }
    Ok(mismatch)
}

fn clone_raw(value: &RawValue, budget: &mut Budget<'_>) -> Result<RawValue, PackageError> {
    match value {
        RawValue::Missing => Ok(RawValue::Missing),
        RawValue::Empty => Ok(RawValue::Empty),
        RawValue::Text(text) => Ok(RawValue::Text(copied(text, budget)?)),
    }
}

fn legacy_content(
    bytes: &[u8],
    file_name: Option<String>,
    budget: &Budget<'_>,
) -> Result<crate::content::ContentWorkbook, PackageError> {
    let mut workbook = crate::legacy::extract_bytes_with_options(
        bytes.into(),
        file_name,
        budget.limits,
        crate::legacy::ExtractOptions {
            include_charts: budget.include_charts,
            recover_value_columns: budget.snapshot_options.recover_sheets,
            sheet_indices: budget.snapshot_options.sheet_indices.as_deref(),
            sheet_limit: budget.snapshot_options.sheet_limit,
            ..Default::default()
        },
    )
    .map_err(|error| global_time_error(error, budget))?;
    if workbook.format == DetectedFormat::BiffSpreadsheet
        && budget.snapshot_options.sheet_indices.is_some()
    {
        // Older BIFF workspaces interpret embedded worksheets while building
        // the catalog. Keep the same output scope after that traversal.
        for sheet in &mut workbook.sheets {
            if !budget.includes_sheet(sheet.order) {
                let mut catalog = Sheet::new(
                    std::mem::take(&mut sheet.id),
                    std::mem::take(&mut sheet.name),
                    sheet.order,
                    std::mem::take(&mut sheet.part),
                );
                catalog.source_sheet_id = sheet.source_sheet_id.take();
                catalog.relationship_id = sheet.relationship_id.take();
                catalog.visibility = sheet.visibility;
                *sheet = catalog;
            }
        }
    }
    budget.check_time()?;
    let canonical_values = workbook
        .sheets
        .iter()
        .flat_map(|sheet| &sheet.cells)
        .filter(|cell| cell.stored.value.is_some())
        .count() as u64;
    Ok(crate::content::ContentWorkbook {
        workbook,
        report: crate::content::ContentReadReport {
            backend: "sparse-legacy-records".into(),
            canonical_values,
            fallbacks: vec![crate::content::ContentFallback {
                sheet_id: None,
                reason: "CFB Workbook content uses the native sparse legacy record reader".into(),
            }],
            total_micros: crate::content::micros(budget.started),
            ..Default::default()
        },
    })
}

fn legacy_xml_content(
    bytes: &[u8],
    file_name: Option<String>,
    budget: &mut Budget<'_>,
) -> Result<crate::content::ContentWorkbook, PackageError> {
    let workbook = legacy_xml::extract(bytes, file_name, budget)?;
    let canonical_values = workbook
        .sheets
        .iter()
        .flat_map(|s| &s.cells)
        .filter(|cell| cell.stored.value.is_some())
        .count() as u64;
    budget.check_time()?;
    Ok(crate::content::ContentWorkbook {
        workbook,
        report: crate::content::ContentReadReport {
            backend: "sparse-spreadsheetml-2003".into(),
            canonical_values,
            total_micros: crate::content::micros(budget.started),
            ..Default::default()
        },
    })
}

/// Optional evidence to retain during canonical extraction.
#[derive(Debug, Clone, Copy, Default)]
pub struct ExtractOptions {
    pub include_charts: bool,
}

/// Extract a supported unencrypted spreadsheet, irrespective of its extension.
/// Limits cover the whole operation, including hashing and package inspection.
pub fn extract_path(path: impl AsRef<Path>, limits: &Limits) -> Result<Workbook, PackageError> {
    extract_path_with_options(path, limits, ExtractOptions::default())
}

/// Extract a workbook and the optional evidence selected by the caller.
pub fn extract_path_with_options(
    path: impl AsRef<Path>,
    limits: &Limits,
    options: ExtractOptions,
) -> Result<Workbook, PackageError> {
    let started = Instant::now();
    limits.validate()?;
    let mut budget = Budget::new(limits, started);
    budget.include_charts = options.include_charts;
    extract_path_with_budget(path.as_ref(), &mut budget)
}

/// CLI-only passage source. Eligible styled blanks have no saved value.
/// Retain enough to preserve table inference and its scanned-cell limit.
#[doc(hidden)]
pub fn extract_chunk_source(
    path: &Path,
    limits: &Limits,
    with_context: bool,
) -> Result<Workbook, PackageError> {
    let started = Instant::now();
    limits.validate()?;
    let mut budget = Budget::new(limits, started);
    let retain_for_hints = if with_context {
        crate::tables::TableOptions::default().max_scanned_cells + 1
    } else {
        0
    };
    budget.styled_blanks = StyledBlankRetention::Chunks { retain_for_hints };
    extract_path_with_budget(path, &mut budget)
}

fn extract_path_with_budget(
    path: &Path,
    budget: &mut Budget<'_>,
) -> Result<Workbook, PackageError> {
    extract_path_with_format(path, budget, None)
}

fn extract_path_with_format(
    path: &Path,
    budget: &mut Budget<'_>,
    format: Option<DelimitedFormat>,
) -> Result<Workbook, PackageError> {
    let bytes = read_input_bytes(path, budget.limits.max_input_bytes)
        .map_err(|error| global_time_error(error, budget))?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    match format {
        Some(format) => delimited::extract(&bytes, file_name, format, budget),
        None => {
            budget.check_time()?;
            extract_input(bytes, file_name, budget)
        }
    }
}

/// Byte-based counterpart for callers that already own the original package.
pub fn extract_bytes(bytes: Vec<u8>, limits: &Limits) -> Result<Workbook, PackageError> {
    extract_bytes_with_options(bytes, limits, ExtractOptions::default())
}

/// Extract a workbook and optional evidence from its original bytes.
pub fn extract_bytes_with_options(
    bytes: Vec<u8>,
    limits: &Limits,
    options: ExtractOptions,
) -> Result<Workbook, PackageError> {
    let started = Instant::now();
    limits.validate()?;
    let mut budget = Budget::new(limits, started);
    budget.include_charts = options.include_charts;
    Limits::check("input bytes", bytes.len() as u64, limits.max_input_bytes)?;
    extract_input(bytes, None, &mut budget)
}

fn extract_input(
    bytes: Vec<u8>,
    file_name: Option<String>,
    budget: &mut Budget<'_>,
) -> Result<Workbook, PackageError> {
    if legacy_xml::matches(&bytes) {
        return legacy_xml::extract(&bytes, file_name, budget);
    }
    let compound = bytes.starts_with(crate::legacy::cfb::MAGIC);
    if compound || crate::legacy::is_raw_biff(&bytes) {
        use crate::legacy::CellRetention;
        let (cell_retention, omitted_cells) = match &mut budget.styled_blanks {
            StyledBlankRetention::Inventory(omitted) => {
                (Some(CellRetention::Inventory), Some(omitted))
            }
            StyledBlankRetention::Range(range) => (Some(CellRetention::Range(*range)), None),
            StyledBlankRetention::RangeWithCounts { range, omitted, .. } => {
                (Some(CellRetention::Range(*range)), Some(omitted))
            }
            _ => (None, None),
        };
        let bytes = if compound && cell_retention.is_some() {
            std::borrow::Cow::Owned(bytes)
        } else {
            std::borrow::Cow::Borrowed(bytes.as_slice())
        };
        let result = crate::legacy::extract_bytes_with_options(
            bytes,
            file_name,
            budget.limits,
            crate::legacy::ExtractOptions {
                include_charts: budget.include_charts,
                cell_retention,
                omitted_cells,
                ..Default::default()
            },
        )
        .map_err(|error| global_time_error(error, budget))?;
        budget.check_time()?;
        return Ok(result);
    }
    let package = Package::from_bytes(bytes, budget.limits)
        .map_err(|error| global_time_error(error, budget))?;
    budget.check_time()?;
    extract_package(&package, file_name, budget, None)
}

pub(crate) fn extract_content_path(
    path: &Path,
    limits: &Limits,
    derive_formula_text: bool,
    options: OpenOptions,
) -> Result<crate::content::ContentWorkbook, PackageError> {
    let mut budget = content_budget(limits, derive_formula_text, options)?;
    let bytes = read_input_bytes(path, limits.max_input_bytes)
        .map_err(|error| global_time_error(error, &budget))?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned());
    extract_content_input(bytes, file_name, &mut budget)
}

pub(crate) fn extract_content_bytes(
    bytes: Vec<u8>,
    limits: &Limits,
    derive_formula_text: bool,
    options: OpenOptions,
) -> Result<crate::content::ContentWorkbook, PackageError> {
    let mut budget = content_budget(limits, derive_formula_text, options)?;
    Limits::check("input bytes", bytes.len() as u64, limits.max_input_bytes)?;
    extract_content_input(bytes, None, &mut budget)
}

fn content_budget(
    limits: &Limits,
    derive_formula_text: bool,
    mut options: OpenOptions,
) -> Result<Budget<'_>, PackageError> {
    let started = Instant::now();
    limits.validate()?;
    let mut budget = Budget::new(limits, started);
    budget.derive_formula_text = derive_formula_text;
    budget.include_charts = options.include_charts;
    if let Some(indices) = &mut options.sheet_indices {
        indices.sort_unstable();
        indices.dedup();
        budget.check_time()?;
    }
    budget.snapshot_options = options;
    Ok(budget)
}

fn extract_content_input(
    bytes: Vec<u8>,
    file_name: Option<String>,
    budget: &mut Budget<'_>,
) -> Result<crate::content::ContentWorkbook, PackageError> {
    if legacy_xml::matches(&bytes) {
        return legacy_xml_content(&bytes, file_name, budget);
    }
    if bytes.starts_with(crate::legacy::cfb::MAGIC) || crate::legacy::is_raw_biff(&bytes) {
        return legacy_content(&bytes, file_name, budget);
    }
    let package = Package::from_bytes(bytes, budget.limits)
        .map_err(|error| global_time_error(error, budget))?;
    extract_content_package(&package, file_name, budget)
}

fn extract_content_package(
    package: &Package,
    file_name: Option<String>,
    budget: &mut Budget<'_>,
) -> Result<crate::content::ContentWorkbook, PackageError> {
    let mut content = crate::content::ContentReader::default();
    content.report.package_micros = crate::content::micros(budget.started);
    let mut workbook = extract_package(package, file_name, budget, Some(&mut content))?;
    content.finish_report();
    if !budget.derive_formula_text {
        content.report.backend.push_str("-saved-values");
    }
    workbook.extractor.backend = copied(&content.report.backend, budget)?;
    if content.report.omitted_blank_cells != 0
        && let Some(coverage) = workbook
            .coverage
            .iter_mut()
            .find(|item| item.feature == "cells")
    {
        coverage.detail = Some(copied(
            &format!(
                "Saved-content projection; {} simple blank cell records omitted. Use canonical extraction to inspect every stored record.",
                content.report.omitted_blank_cells
            ),
            budget,
        )?);
    }
    content.report.total_micros = crate::content::micros(budget.started);
    Ok(crate::content::ContentWorkbook {
        workbook,
        report: content.report,
    })
}

fn extract_package(
    package: &Package,
    file_name: Option<String>,
    budget: &mut Budget<'_>,
    mut content: Option<&mut crate::content::ContentReader>,
) -> Result<Workbook, PackageError> {
    let hash = FileHash::parse(package.sha256())
        .map_err(|_| malformed("internal SHA-256 identity is invalid"))?;
    let mut workbook = Workbook::new(
        SourceFile {
            sha256: hash,
            size_bytes: package.input_size(),
            file_name,
        },
        DetectedFormat::OoxmlSpreadsheet,
        ExtractorInfo {
            name: env!("CARGO_PKG_NAME").into(),
            version: crate::EXTRACTOR_VERSION.to_owned(),
            backend: "sparse-ooxml-xml".to_owned(),
            backend_version: crate::EXTRACTOR_VERSION.to_owned(),
        },
    );
    for warning in package.compatibility_warnings() {
        let mut entry = Diagnostic::new(
            copied(warning.code, budget)?,
            Severity::Warning,
            copied(&warning.message, budget)?,
        );
        entry.part = copied_option(warning.part.as_deref(), budget)?;
        workbook.diagnostics.push(entry);
    }
    let part = package.workbook_part();
    let document = xml_part(package, part, budget)?;
    if document.root.local_name() != "workbook" || !spreadsheet(&document.root) {
        return Err(malformed("invalid workbook root"));
    }
    let root = &document.root;
    let relationships = package.relationships(part)?;
    let mut supported = BTreeSet::from([part.to_owned()]);
    let mut inventoried_worksheets = BTreeSet::new();
    let mut observed_worksheets = BTreeMap::new();
    let mut unavailable_sheet_parts = BTreeSet::new();
    let mut features = Features::new();
    if !matches!(
        root.namespace(),
        Some(SPREADSHEET_NS | STRICT_SPREADSHEET_NS)
    ) {
        mark(&mut features, "extensions", part, true);
        diagnostic(
            &mut workbook.diagnostics,
            budget,
            "pre_release_spreadsheetml",
            "Pre-release Excel 2007 SpreadsheetML cells, shared strings, and number formats are extracted; other beta-specific presentation structures are not interpreted",
            part,
            None,
            Severity::Warning,
        )?;
    }
    let date1904 = if let Some(properties) = singleton(root, "workbookPr")? {
        workbook.date_system_attribute = copied_option(properties.attr("date1904"), budget)?;
        optional_bool(properties, "date1904")?.unwrap_or(false)
    } else {
        false
    };
    workbook.date_system = if date1904 {
        DateSystem::Excel1904
    } else if root.namespace() == Some(STRICT_SPREADSHEET_NS)
        && root.attr("conformance") == Some("strict")
    {
        DateSystem::Gregorian1900
    } else {
        DateSystem::Excel1900
    };
    mark(&mut features, "date_system", part, false);
    if let Some(properties) = singleton(root, "calcPr")? {
        workbook.calculation_properties = Some(CalculationProperties {
            source_part: copied(part, budget)?,
            attributes: counted_attributes(properties, budget)?,
        });
        mark(&mut features, "calculation_properties", part, false);
    }
    let recover_declared = budget.snapshot_options.recover_sheets;
    if let Some(resource) = optional_workbook_resource(
        package,
        &relationships,
        "styles",
        &mut workbook.diagnostics,
        budget,
    )? {
        let mut style_diagnostics = Vec::new();
        let parsed = parse_styles(package, resource, budget, &mut style_diagnostics);
        if let Some(Some(styles)) = recover_optional_part(
            parsed,
            resource.part,
            "unavailable_workbook_resource",
            &mut workbook.diagnostics,
            budget,
        )? {
            workbook.diagnostics.extend(style_diagnostics);
            resource.report_inference("styles", &mut workbook.diagnostics, budget)?;
            workbook.styles = styles;
            supported.insert(resource.part.to_owned());
            mark(&mut features, "number_formats", resource.part, false);
        }
    }
    let mut strings = Vec::new();
    if let Some(resource) = optional_workbook_resource(
        package,
        &relationships,
        "sharedStrings",
        &mut workbook.diagnostics,
        budget,
    )? {
        let parsed = parse_strings(package, resource, budget);
        if let Some(Some(values)) = recover_optional_part(
            parsed,
            resource.part,
            "unavailable_workbook_resource",
            &mut workbook.diagnostics,
            budget,
        )? {
            resource.report_inference("sharedStrings", &mut workbook.diagnostics, budget)?;
            supported.insert(resource.part.to_owned());
            mark(&mut features, "shared_strings", resource.part, false);
            strings = values;
        }
    }
    // HanCell writes literal sheet names here and uses ST_Xstring in formula references.
    let literal_sheet_names =
        children(root, "fileVersion").any(|version| version.attr("appName") == Some("HCell"));
    let sheet_nodes = singleton(root, "sheets")?
        .into_iter()
        .flat_map(|sheets| children(sheets, "sheet"));
    let sheet_count = sheet_nodes.clone().count();
    let has_selection = budget.snapshot_options.sheet_indices.is_some();
    let sheet_relationships: BTreeMap<_, _> = relationships
        .iter()
        .map(|rel| (rel.id.as_str(), rel))
        .collect();
    let find_sheet_relationship =
        |node: &XmlNode| relationship_id(node).and_then(|id| sheet_relationships.get(id).copied());
    let mut claimed_parts = BTreeSet::new();
    let mut prefixed_parts = BTreeSet::new();
    let mut prefixed_targets = BTreeMap::new();
    let mut repeated_sheet_ids = BTreeSet::new();
    if recover_declared {
        let mut ambiguous_prefixes = BTreeSet::new();
        let mut source_ids = BTreeSet::new();
        for (index, node) in sheet_nodes.clone().enumerate() {
            budget.check_time()?;
            if let Some(rel) = find_sheet_relationship(node) {
                claimed_parts.extend(rel.resolved_target.as_deref());
                if standard_relationship(rel, "worksheet")
                    && let Some(target) = package.workbook_prefixed_part(part, rel)
                {
                    if !prefixed_parts.insert(target) {
                        ambiguous_prefixes.insert(target);
                    }
                    prefixed_targets.insert(index, target);
                }
            }
            if let Some(id) = node.attr("sheetId")
                && !source_ids.insert(id)
            {
                repeated_sheet_ids.insert(id);
            }
        }
        // A prefixed spelling is a recovery guess. The same bytes must not
        // acquire two sheet identities, even when only one sheet was requested.
        if !prefixed_parts.is_empty() {
            for (index, node) in sheet_nodes.clone().enumerate() {
                budget.check_time()?;
                if find_sheet_relationship(node).is_none()
                    && let Some(id) = node.attr("sheetId")
                    && !repeated_sheet_ids.contains(id)
                    && id.parse::<usize>().ok() == index.checked_add(1)
                    && let Some(target) = package.canonical_worksheet(part, Some(id))
                    && prefixed_parts.contains(target)
                {
                    ambiguous_prefixes.insert(target);
                }
            }
        }
        prefixed_targets.retain(|_, target| {
            !claimed_parts.contains(target) && !ambiguous_prefixes.contains(target)
        });
    }
    let explicit_target = |index: usize, node: &XmlNode| {
        prefixed_targets.get(&index).copied().or_else(|| {
            find_sheet_relationship(node).and_then(|rel| rel.resolved_target.as_deref())
        })
    };
    let infer_target = |index: usize, node: &XmlNode| {
        let source_id = node.attr("sheetId");
        if recover_declared && source_id.is_some_and(|id| repeated_sheet_ids.contains(id)) {
            return None;
        }
        let implicit = package.implicit_worksheet(part, source_id);
        if implicit.is_some() || !recover_declared {
            return implicit;
        }
        let source_id = source_id?;
        if relationship_id(node).is_some_and(|id| sheet_relationships.contains_key(id))
            || source_id.parse::<usize>().ok() != index.checked_add(1)
        {
            return None;
        }
        package
            .canonical_worksheet(part, Some(source_id))
            .filter(|target| !claimed_parts.contains(target) && !prefixed_parts.contains(target))
    };
    let known_target =
        |index, node| explicit_target(index, node).or_else(|| infer_target(index, node));
    // A broken sheet binding can leave an orphaned relationship or a detached
    // part with a sheet content type. Keep their paths without assigning slots.
    let catalogued_sheet_parts = || {
        relationships
            .iter()
            .filter(|rel| {
                ["worksheet", "chartsheet", "dialogsheet"]
                    .iter()
                    .any(|kind| standard_relationship(rel, kind))
            })
            .filter_map(|rel| rel.resolved_target.as_deref())
            .chain(prefixed_parts.iter().copied())
            .chain(package.manifest_sheet_parts())
    };
    let mut unselected_sheet_parts: BTreeSet<_> = if has_selection {
        catalogued_sheet_parts().collect()
    } else {
        BTreeSet::new()
    };
    let retained_sheets = if let Some(requested) = budget.snapshot_options.sheet_limit {
        let ceiling = u64::from(requested.get()).min(budget.limits.max_sheets) as usize;
        let retained = sheet_count.min(ceiling);
        if retained < sheet_count {
            diagnostic(
                &mut workbook.diagnostics,
                budget,
                "sheet_limit_reached",
                &format!("Retained the first {retained} of {sheet_count} workbook sheets"),
                part,
                None,
                Severity::Warning,
            )?;
            for (index, node) in sheet_nodes.clone().enumerate().skip(retained) {
                budget.check_time()?;
                if let Some(target) = known_target(index, node) {
                    unavailable_sheet_parts.insert(target.to_owned());
                }
            }
        }
        retained
    } else {
        Limits::check("sheets", sheet_count as u64, budget.limits.max_sheets)?;
        sheet_count
    };
    if let Some(reader) = content.as_deref_mut()
        && !has_selection
    {
        reader.open(package, strings.len(), budget.limits)?;
        budget.check_time()?;
    }
    let mut sheet_ids = BTreeSet::new();
    let mut has_usable_sheet = false;
    let mut first_unavailable = None;
    let mut missing_binding = false;
    {
        let workbook_styles = WorkbookStyles::new(&workbook.styles);
        for (index, node) in sheet_nodes.take(retained_sheets).enumerate() {
            budget.check_time()?;
            let order = u32::try_from(index).map_err(|_| malformed("sheet order overflow"))?;
            let source_sheet_id = node.attr("sheetId");
            let candidate = source_sheet_id
                .map(|id| format!("sheet:{id}"))
                .unwrap_or_else(|| format!("sheet:order:{order}"));
            let id = if sheet_ids.contains(&candidate) {
                diagnostic(
                    &mut workbook.diagnostics,
                    budget,
                    "duplicate_source_sheet_id",
                    "Original sheetId is duplicated; stable order is used to keep sheet identities distinct",
                    part,
                    None,
                    Severity::Warning,
                )?;
                format!("sheet:order:{order}")
            } else {
                candidate
            };
            if !sheet_ids.insert(id.clone()) {
                return Err(malformed("sheet identifiers cannot be made unique"));
            }
            let rel_id = relationship_id(node);
            let selected = budget.includes_sheet(order);
            let mut binding_error = None;
            let (rel, target) = if !selected {
                let target = known_target(index, node);
                if let Some(target) = target {
                    unselected_sheet_parts.insert(target);
                }
                (None, target.unwrap_or_default())
            } else if let Some(target) = infer_target(index, node) {
                if supported.contains(target) {
                    return Err(malformed(format!(
                        "multiple sheets would use inferred worksheet part {target}"
                    )));
                }
                diagnostic(
                    &mut workbook.diagnostics,
                    budget,
                    "implicit_worksheet_part",
                    "Used the canonical worksheet part matching the sheetId to recover a missing sheet binding",
                    target,
                    None,
                    Severity::Warning,
                )?;
                (None, target)
            } else {
                let binding = rel_id
                    .ok_or_else(|| malformed("sheet has no relationship id"))
                    .and_then(|id| relationship(&relationships, id))
                    .and_then(|rel| {
                        let target = prefixed_targets
                            .get(&index)
                            .copied()
                            .map_or_else(|| internal_target(rel), Ok)?;
                        Ok((rel, target))
                    });
                match binding {
                    Ok((rel, target)) => (Some(rel), target),
                    Err(cause) if recover_declared => {
                        binding_error = Some(cause);
                        (None, "")
                    }
                    Err(cause) => return Err(cause),
                }
            };
            let stored_name = if selected {
                required_attr(node, "name")?
            } else {
                node.attr("name").unwrap_or_default()
            };
            let decoded_name = if literal_sheet_names {
                None
            } else {
                crate::xstring::decoded_if_complete(stored_name)
            };
            let (name, name_raw) = match decoded_name {
                Some(name) => {
                    budget.text(&name)?;
                    (name, Some(copied(stored_name, budget)?))
                }
                None => (copied(stored_name, budget)?, None),
            };
            let mut sheet = Sheet::new(copied(&id, budget)?, name, order, copied(target, budget)?);
            sheet.name_raw = name_raw;
            sheet.source_sheet_id = copied_option(source_sheet_id, budget)?;
            sheet.relationship_id = copied_option(rel_id, budget)?;
            sheet.visibility = match node.attr("state") {
                None | Some("visible") => SheetVisibility::Visible,
                Some("hidden") => SheetVisibility::Hidden,
                Some("veryHidden") => SheetVisibility::VeryHidden,
                Some(_) if !selected => SheetVisibility::Visible,
                Some(state) => return Err(malformed(format!("invalid sheet visibility {state}"))),
            };
            if !selected {
                workbook.sheets.push(sheet);
                continue;
            }
            if let Some(cause) = binding_error {
                missing_binding = true;
                diagnostic(
                    &mut sheet.diagnostics,
                    budget,
                    "missing_worksheet_binding",
                    &cause.to_string(),
                    part,
                    None,
                    Severity::Warning,
                )?;
                mark(&mut features, "cells", part, true);
                first_unavailable.get_or_insert(cause);
                workbook.sheets.push(sheet);
                continue;
            }
            if rel.is_some() && prefixed_targets.contains_key(&index) {
                diagnostic(
                    &mut sheet.diagnostics,
                    budget,
                    "recovered_worksheet_target",
                    "Used the workbook-prefixed worksheet target as a package path because the relative part is missing",
                    target,
                    None,
                    Severity::Warning,
                )?;
            }
            if rel.is_none_or(|rel| standard_relationship(rel, "worksheet")) {
                let placeholder = budget
                    .snapshot_options
                    .recover_sheets
                    .then(|| sheet.clone());
                let mut provisional = Features::new();
                let sheet_features = if placeholder.is_some() {
                    &mut provisional
                } else {
                    &mut features
                };
                match worksheet::parse_sheet(
                    package,
                    &mut sheet,
                    worksheet::WorkbookInputs {
                        strings: &strings,
                        workbook_styles: &workbook_styles,
                        hash: &workbook.source.sha256,
                    },
                    budget,
                    sheet_features,
                    content.as_deref_mut(),
                )? {
                    worksheet::SheetRead::Available(comment_parts, observed) => {
                        has_usable_sheet = true;
                        for (feature, (status, parts)) in provisional {
                            for part in parts {
                                mark(
                                    &mut features,
                                    &feature,
                                    &part,
                                    status == CoverageStatus::PresentButUnsupported,
                                );
                            }
                        }
                        supported.insert(target.to_owned());
                        inventoried_worksheets.insert(target.to_owned());
                        match observed {
                            Some(observed) => {
                                observed_worksheets.insert(target.to_owned(), observed)
                            }
                            // A projection's observations would not describe the original part.
                            None => observed_worksheets.remove(target),
                        };
                        supported.extend(comment_parts);
                    }
                    worksheet::SheetRead::Unavailable { code, cause } => {
                        sheet = placeholder.expect("worksheet recovery was enabled");
                        unavailable_sheet_parts.insert(target.to_owned());
                        mark(&mut features, "cells", target, true);
                        diagnostic(
                            &mut sheet.diagnostics,
                            budget,
                            code,
                            &cause.to_string(),
                            target,
                            None,
                            Severity::Warning,
                        )?;
                        first_unavailable.get_or_insert(cause);
                    }
                }
            } else if let Some(rel) = rel {
                if standard_relationship(rel, "chartsheet") {
                    let document = xml_part(package, target, budget).and_then(|document| {
                        if spreadsheet(&document.root) && document.root.local_name() == "chartsheet"
                        {
                            Ok(document)
                        } else {
                            Err(malformed("chartsheet part has an invalid root"))
                        }
                    });
                    let document = match document {
                        Ok(document) => document,
                        Err(cause) if can_recover_part(&cause, budget) => {
                            diagnostic(
                                &mut sheet.diagnostics,
                                budget,
                                "unavailable_chartsheet_part",
                                &cause.to_string(),
                                target,
                                None,
                                Severity::Warning,
                            )?;
                            unavailable_sheet_parts.insert(target.to_owned());
                            first_unavailable.get_or_insert(cause);
                            workbook.sheets.push(sheet);
                            continue;
                        }
                        Err(cause) => return Err(cause),
                    };
                    let sheet_relationships = package.relationships(target)?;
                    drawing_text::extract(
                        package,
                        &document.root,
                        &sheet_relationships,
                        &mut sheet,
                        budget,
                        &mut features,
                    )?;
                    supported.insert(target.to_owned());
                    has_usable_sheet = true;
                } else {
                    let description = format!(
                        "Sheet relationship type {} is inventoried but not extracted",
                        rel.relationship_type
                    );
                    let message = match package.read_part(target) {
                        Ok(_) => description,
                        Err(cause) if can_recover_part(&cause, budget) => {
                            unavailable_sheet_parts.insert(target.to_owned());
                            let message = format!("{description}: {cause}");
                            first_unavailable.get_or_insert(cause);
                            message
                        }
                        Err(cause) => return Err(cause),
                    };
                    mark(&mut features, "unsupported_sheet_types", target, true);
                    diagnostic(
                        &mut sheet.diagnostics,
                        budget,
                        "unsupported_sheet_type",
                        &message,
                        target,
                        None,
                        Severity::Warning,
                    )?;
                }
            }
            workbook.sheets.push(sheet);
        }
    }
    if missing_binding && !has_selection {
        for target in catalogued_sheet_parts() {
            budget.check_time()?;
            if !claimed_parts.contains(target) && !supported.contains(target) {
                unselected_sheet_parts.insert(target);
            }
        }
    }
    if !has_selection
        && !has_usable_sheet
        && let Some(error) = first_unavailable
    {
        return Err(error);
    }
    if let Some(names) = singleton(root, "definedNames")? {
        for node in children(names, "definedName") {
            let scope = match node.attr("localSheetId") {
                None => NameScope::Workbook,
                Some(local) => {
                    let index = uint(local, "defined name localSheetId")?;
                    match workbook.sheets.get(index as usize) {
                        Some(sheet) => NameScope::Sheet {
                            sheet_id: copied(&sheet.id, budget)?,
                        },
                        None => {
                            mark(&mut features, "defined_names", part, true);
                            diagnostic(
                                &mut workbook.diagnostics,
                                budget,
                                "unresolved_defined_name_scope",
                                "Defined name localSheetId is outside workbook sheet order",
                                part,
                                None,
                                Severity::Warning,
                            )?;
                            NameScope::Unresolved {
                                local_sheet_id: copied(local, budget)?,
                            }
                        }
                    }
                }
            };
            let raw_name = required_attr(node, "name")?;
            let name = if let Some(decoded) = crate::xstring::decoded_if_complete(raw_name) {
                budget.text(&decoded)?;
                decoded
            } else {
                copied(raw_name, budget)?
            };
            workbook.defined_names.push(DefinedName {
                name,
                definition: copied(simple_text(node)?, budget)?,
                scope,
                hidden: optional_bool(node, "hidden")?.unwrap_or(false),
                attributes: counted_attributes(node, budget)?,
                resolved_ranges: Vec::new(),
            });
            mark(&mut features, "defined_names", part, false);
        }
    }
    if let Some(references) = singleton(root, "externalReferences")? {
        for node in children(references, "externalReference") {
            let id = relationship_id(node)
                .ok_or_else(|| malformed("externalReference has no relationship id"))?;
            let rel = relationship(&relationships, id)?;
            workbook.external_references.push(ExternalReference {
                formula_index: None,
                virtual_path: None,
                relationship_id: Some(copied(id, budget)?),
                target: Some(copied(&rel.target, budget)?),
                part: copied_option(rel.resolved_target.as_deref(), budget)?,
            });
            mark(&mut features, "external_references", part, true);
        }
    }
    for (owner, relationships) in package.all_relationships() {
        if unselected_sheet_parts.contains(owner) && !supported.contains(owner) {
            continue;
        }
        for rel in relationships {
            if rel.target_mode == TargetMode::External
                && rel.relationship_type.rsplit('/').next() != Some("hyperlink")
            {
                workbook.external_references.push(ExternalReference {
                    formula_index: None,
                    virtual_path: None,
                    relationship_id: Some(copied(&rel.id, budget)?),
                    target: Some(copied(&rel.target, budget)?),
                    part: Some(copied(owner, budget)?),
                });
            }
        }
    }
    for owner in package.unaddressable_external_relationship_sources() {
        workbook.external_references.push(ExternalReference {
            formula_index: None,
            virtual_path: None,
            relationship_id: None,
            target: None,
            part: Some(copied(owner, budget)?),
        });
        mark(&mut features, "external_references", owner, true);
    }
    for app_part in package.part_names() {
        if package
            .content_type(app_part)
            .is_some_and(|content_type| content_type.ends_with("extended-properties+xml"))
            || app_part == "docProps/app.xml"
        {
            let properties = (|| {
                let properties = xml_part(package, app_part, budget)?;
                if !properties.root.is(EXTENDED_PROPERTIES_NS, "Properties")
                    && !properties
                        .root
                        .is(STRICT_EXTENDED_PROPERTIES_NS, "Properties")
                {
                    return Err(malformed(format!(
                        "invalid extended properties root in {app_part}"
                    )));
                }
                let application = property_text(&properties.root, "Application")?;
                let version = property_text(&properties.root, "AppVersion")?;
                Ok(ProducerInfo {
                    application: copied_option(application, budget)?,
                    version: copied_option(version, budget)?,
                    source_part: copied(app_part, budget)?,
                })
            })();
            if let Some(producer) = recover_optional_part(
                properties,
                app_part,
                "unavailable_workbook_resource",
                &mut workbook.diagnostics,
                budget,
            )? {
                workbook.producer = Some(producer);
                supported.insert(app_part.to_owned());
                break;
            }
        }
    }
    pivots::extract_workbook(
        package,
        root,
        &relationships,
        &mut workbook,
        budget,
        &mut supported,
        &mut features,
    )?;
    extended_metadata::extract_workbook(
        package,
        &relationships,
        &mut workbook,
        budget,
        &mut supported,
        &mut features,
    )?;
    vendor_extensions::extract_workbook(
        package,
        &relationships,
        &mut workbook,
        budget,
        &mut supported,
        &mut features,
    )?;
    cell_metadata::extract_workbook(
        package,
        &relationships,
        &mut workbook,
        budget,
        &mut supported,
        &mut features,
    )?;
    drawing_text::describe_pictures(
        package,
        &mut workbook.sheets,
        budget,
        &mut features,
        &mut supported,
    )?;
    let decoded_names = workbook
        .sheets
        .iter()
        .filter(|sheet| sheet.name_raw.is_some())
        .count() as u64;
    if decoded_names != 0 {
        budget
            .decoded_escape_contexts
            .insert(part.to_owned(), decoded_names);
    }
    workbook.package_parts = inventory::inventory_package(
        package,
        &supported,
        inventory::WorksheetInventory {
            inventoried: &inventoried_worksheets,
            observed: observed_worksheets,
            unavailable: &unavailable_sheet_parts,
            unselected: &unselected_sheet_parts,
        },
        budget,
        &mut features,
        &mut workbook,
    )?;
    let checked_features = [
        "cells",
        "typed_values",
        "formulas",
        "formula_metadata",
        "number_formats",
        "shared_strings",
        "date_system",
        "calculation_properties",
        "visibility",
        "merged_ranges",
        "defined_names",
        "hyperlinks",
        "comments",
        "macros",
        "charts",
        "drawings",
        "pivot_tables",
        "pivot_structures",
        "external_references",
        "extensions",
        "extension_content",
        "opaque_extensions",
        "data_validation_extensions",
        "people",
        "xml_mappings",
        "cell_metadata",
        "dynamic_arrays",
        "rich_values",
        "tables",
        "data_validation",
        "rich_text_formatting",
        "ooxml_text_escapes",
        "style_inheritance",
        "threaded_comments",
        "calculation_chain",
        "unsupported_sheet_types",
        "unrecognized_parts",
    ];
    // Every NotPresent status below follows enumeration of all package parts,
    // relationships and safely parsed XML; it is not inferred from cell output.
    for feature in checked_features {
        let (status, parts) = features
            .remove(feature)
            .unwrap_or((CoverageStatus::NotPresent, BTreeSet::new()));
        let mut coverage = FeatureCoverage::new(feature, status);
        coverage.parts = parts.into_iter().collect();
        coverage.sheet_ids = workbook
            .sheets
            .iter()
            .filter(|sheet| coverage.parts.contains(&sheet.part))
            .map(|sheet| sheet.id.clone())
            .collect();
        if status == CoverageStatus::PresentButUnsupported {
            workbook.extraction_status = ExtractionStatus::Partial;
            let detail = match feature {
                "ooxml_text_escapes" => {
                    "Cell text escapes are decoded once; original spellings and escapes in other metadata or invalid Unicode sequences are retained"
                }
                "rich_text_formatting" => {
                    "Some rich-text evidence remains outside the extracted cell and comment runs"
                }
                "extensions" => {
                    "Extension presence is inventoried independently, including unselected compatibility branches; extension semantics are not interpreted"
                }
                "external_references" => {
                    "External workbook/reference content is inventoried; no remote resource is opened"
                }
                "style_inheritance" => {
                    "Some inherited number formats remain unresolved; original style records are retained"
                }
                "tables" => {
                    "Table definitions are not included in the extracted worksheet cell grid"
                }
                _ => {
                    "Present content or metadata is preserved or inventoried where supported; this feature is not fully interpreted"
                }
            };
            coverage.detail = Some(copied(detail, budget)?);
            if feature == "tables" && !coverage.sheet_ids.is_empty() {
                for sheet in &mut workbook.sheets {
                    if coverage.parts.contains(&sheet.part) {
                        diagnostic(
                            &mut sheet.diagnostics,
                            budget,
                            "unsupported_tables",
                            detail,
                            &sheet.part,
                            None,
                            Severity::Warning,
                        )?;
                    }
                }
            } else {
                diagnostic(
                    &mut workbook.diagnostics,
                    budget,
                    &format!("unsupported_{feature}"),
                    detail,
                    coverage.parts.first().map(String::as_str).unwrap_or(part),
                    None,
                    Severity::Warning,
                )?;
            }
        }
        workbook.coverage.push(coverage);
    }
    if let Some((status, parts)) = features.remove("core_properties") {
        let mut coverage = FeatureCoverage::new("core_properties", status);
        coverage.parts = parts.into_iter().collect();
        workbook.coverage.push(coverage);
    }
    let picture_parts = features
        .remove("images")
        .map(|(_, parts)| parts)
        .unwrap_or_default();
    crate::images::finish(&mut workbook, "DrawingML", picture_parts, |text| {
        budget.text(text)
    })?;
    if let Some((status, parts)) = features.remove("chart_content") {
        let mut coverage = FeatureCoverage::new("chart_content", status);
        coverage.parts = parts.into_iter().collect();
        coverage.sheet_ids = workbook
            .sheets
            .iter()
            .filter(|sheet| {
                !sheet.charts.is_empty()
                    || sheet
                        .diagnostics
                        .iter()
                        .any(|diagnostic| diagnostic.code == chart_content::UNAVAILABLE)
            })
            .map(|sheet| sheet.id.clone())
            .collect();
        workbook.coverage.push(coverage);
    }
    if let Some((status, parts)) = features.remove("drawing_text") {
        let mut coverage = FeatureCoverage::new("drawing_text", status);
        coverage.parts = parts.into_iter().collect();
        coverage.sheet_ids = workbook
            .sheets
            .iter()
            .filter(|sheet| !sheet.drawing_text.is_empty())
            .map(|sheet| sheet.id.clone())
            .collect();
        workbook.coverage.push(coverage);
    }
    if workbook
        .diagnostics
        .iter()
        .chain(
            workbook
                .sheets
                .iter()
                .flat_map(|sheet| sheet.diagnostics.iter()),
        )
        .any(|diagnostic| diagnostic.severity == Severity::Warning)
    {
        workbook.extraction_status = ExtractionStatus::Partial;
    }
    budget.check_time()?;
    Ok(workbook)
}
