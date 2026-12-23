//! Compact saved-content reading for Markdown export.
//!
//! This projection omits unpopulated, simple numeric cell records. It is not an
//! evidence extraction API: use `extract::extract_path` when explicit blank cell
//! records are relevant. Original numeric spellings and formula cache presence
//! remain available to the content renderer.

#[cfg(not(target_os = "wasi"))]
mod compact;

use crate::{
    address::CellRange,
    limits::Limits,
    model::{CellValue, Sheet, Styles, Workbook},
    package::{Package, PackageError},
    spreadsheet::OpenOptions,
};
use serde::Serialize;
use std::{path::Path, time::Instant};

#[cfg(not(target_os = "wasi"))]
use {
    crate::{
        address::CellAddress,
        model::RawValue,
        package::TargetMode,
        xml::{OFFICE_REL_NS, STRICT_OFFICE_REL_NS},
    },
    calamine::{DataRef, Reader as _, Xlsx},
    compact::{Compaction, compact_sheet},
    quick_xml::{events::Event, name::ResolveResult, reader::NsReader},
    std::{
        collections::{BTreeMap, BTreeSet},
        io::Cursor,
    },
};

/// The workbook inside this wrapper is a content projection, with simple blank
/// records omitted. Its source hash and all retained lexical values describe
/// the original input. It must not replace canonical evidence extraction.
#[derive(Debug)]
pub struct ContentWorkbook {
    pub(crate) workbook: Workbook,
    pub(crate) source_sheet_count: usize,
    pub(crate) report: ContentReadReport,
}

impl ContentWorkbook {
    pub fn workbook(&self) -> &Workbook {
        &self.workbook
    }
    pub fn report(&self) -> &ContentReadReport {
        &self.report
    }
}

/// Observable reader choices and stage durations, separate from Markdown text.
#[derive(Debug, Default, Clone, Serialize)]
pub struct ContentReadReport {
    pub backend: String,
    pub omitted_blank_cells: u64,
    pub calamine_sheets: u64,
    pub calamine_values: u64,
    pub canonical_values: u64,
    pub scalar_mismatches: u64,
    pub canonical_sheets: u64,
    pub density_routed_sheets: u64,
    pub routes: Vec<ContentRoute>,
    pub fallbacks: Vec<ContentFallback>,
    pub package_micros: u64,
    pub calamine_open_micros: u64,
    pub compact_scan_micros: u64,
    pub calamine_values_micros: u64,
    pub total_micros: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContentFallback {
    pub sheet_id: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContentRoute {
    pub sheet_id: String,
    pub route: String,
    pub inspected_cells: u64,
    pub omitted_blank_cells: u64,
    pub omittable_blank_cells: u64,
    pub complete_scan: bool,
    pub reason: String,
}

/// Read a compact saved-content projection suitable for `export::markdown`.
/// Package validation and configured work budgets still apply. Unusual XML or
/// secondary-reader failures use the canonical worksheet parser.
pub fn extract_path(
    path: impl AsRef<Path>,
    limits: &Limits,
) -> Result<ContentWorkbook, PackageError> {
    crate::extract::extract_content_path(path.as_ref(), limits, true, OpenOptions::default())
}

/// Byte-based counterpart, useful for applications that already own the input.
pub fn extract_bytes(bytes: Vec<u8>, limits: &Limits) -> Result<ContentWorkbook, PackageError> {
    crate::extract::extract_content_bytes(bytes, limits, true, Default::default())
}

/// Read saved values for content export without reconstructing OOXML shared
/// formula expressions. Original formulas, caches and metadata validation are
/// retained. Translation-only diagnostics are not produced. Use `extract_path`
/// for the existing content projection with shared expressions, or
/// `extract::extract_path` for canonical evidence.
/// Legacy formats continue to use their ordinary readers.
pub fn extract_saved_values_path(
    path: impl AsRef<Path>,
    limits: &Limits,
) -> Result<ContentWorkbook, PackageError> {
    extract_saved_values_path_with_options(path, limits, OpenOptions::default())
}

/// Read saved values with explicit spreadsheet open options.
pub fn extract_saved_values_path_with_options(
    path: impl AsRef<Path>,
    limits: &Limits,
    options: OpenOptions,
) -> Result<ContentWorkbook, PackageError> {
    crate::extract::extract_content_path(path.as_ref(), limits, false, options)
}

/// Byte-based counterpart of `extract_saved_values_path`.
pub fn extract_saved_values_bytes(
    bytes: Vec<u8>,
    limits: &Limits,
) -> Result<ContentWorkbook, PackageError> {
    extract_saved_values_bytes_with_options(bytes, limits, OpenOptions::default())
}

/// Byte-based counterpart of `extract_saved_values_path_with_options`.
pub(crate) fn extract_saved_values_bytes_with_options(
    bytes: Vec<u8>,
    limits: &Limits,
    options: OpenOptions,
) -> Result<ContentWorkbook, PackageError> {
    crate::extract::extract_content_bytes(bytes, limits, false, options)
}

pub(crate) fn micros(start: Instant) -> u64 {
    start.elapsed().as_micros().min(u64::MAX as u128) as u64
}

#[cfg(not(target_os = "wasi"))]
type ScalarReader = Xlsx<Cursor<Vec<u8>>>;

#[cfg(not(target_os = "wasi"))]
#[derive(Default)]
enum CalamineReader {
    #[default]
    Disabled,
    Pending(Vec<String>),
    Open(Box<ScalarReader>),
}

#[derive(Default)]
pub(crate) struct ContentReader {
    #[cfg(not(target_os = "wasi"))]
    reader: CalamineReader,
    #[cfg(not(target_os = "wasi"))]
    safe_blank_formats: Option<Vec<bool>>,
    pub report: ContentReadReport,
}

#[derive(Debug)]
pub(crate) struct PreparedSheet {
    pub bytes: Vec<u8>,
    pub omitted: u64,
    pub observed_bounds: Option<CellRange>,
    #[cfg(not(target_os = "wasi"))]
    cells: u64,
    #[cfg(not(target_os = "wasi"))]
    values: Option<BTreeMap<CellAddress, CellValue>>,
}

impl ContentReader {
    pub fn finish_report(&mut self) {
        self.report.backend = if self.report.calamine_sheets != 0 {
            "calamine-with-ooxml-content-metadata"
        } else if self.report.omitted_blank_cells != 0 {
            "ooxml-compact-content"
        } else if !self.report.fallbacks.is_empty() {
            "canonical-ooxml-fallback"
        } else {
            "canonical-ooxml-density-route"
        }
        .into();
    }

    pub fn apply(&mut self, sheet: &mut Sheet, _prepared: Option<PreparedSheet>) {
        #[cfg(not(target_os = "wasi"))]
        if let Some(values) = _prepared.and_then(|prepared| prepared.values) {
            return self.apply_values(sheet, values);
        }
        self.report.canonical_sheets += 1;
        self.report.canonical_values += sheet
            .cells
            .iter()
            .filter(|cell| {
                let value = cell
                    .formula
                    .as_ref()
                    .map_or(cell.stored.value.as_ref(), |formula| {
                        formula.cache.value.as_ref()
                    });
                matches!(value, Some(value) if !matches!(value, CellValue::Blank))
            })
            .count() as u64;
    }
}

#[cfg(target_os = "wasi")]
impl ContentReader {
    pub fn open(&mut self, _: &Package, _: usize, _: &Limits) -> Result<(), PackageError> {
        Ok(())
    }

    pub fn prepare(
        &mut self,
        _: &Package,
        _: &[u8],
        _: &Sheet,
        _: &Styles,
        _: &Limits,
        _: u64,
        _: Instant,
    ) -> Result<Option<PreparedSheet>, PackageError> {
        Ok(None)
    }
}

#[cfg(not(target_os = "wasi"))]
const MIN_CALAMINE_OMISSIONS: u64 = 4096;

#[cfg(not(target_os = "wasi"))]
enum NativeRoute {
    DenseSample,
    NoCompaction,
    CompactValues,
    SparseValues,
}

#[cfg(not(target_os = "wasi"))]
impl ContentReader {
    pub fn open(
        &mut self,
        package: &Package,
        actual_shared_strings: usize,
        limits: &Limits,
    ) -> Result<(), PackageError> {
        let started = Instant::now();
        match initialization_preflight(package, actual_shared_strings, limits) {
            Ok(expected_names) => self.reader = CalamineReader::Pending(expected_names),
            Err(CalamineError::Fallback(reason)) => self.fallback(None, reason),
            Err(CalamineError::Package(error)) => return Err(error),
        }
        self.report.calamine_open_micros = micros(started);
        self.finish_report();
        Ok(())
    }

    fn ensure_reader(
        &mut self,
        package: &Package,
    ) -> Result<Option<&mut ScalarReader>, PackageError> {
        if let CalamineReader::Pending(expected) = &mut self.reader {
            let expected = std::mem::take(expected);
            self.reader = CalamineReader::Disabled;
            package.check_elapsed()?;
            let started = Instant::now();
            match Xlsx::new(Cursor::new(package.original_bytes())) {
                Ok(reader) if reader.sheet_names() == expected => {
                    self.reader = CalamineReader::Open(Box::new(reader));
                }
                Ok(_) => self.fallback(
                    None,
                    "calamine sheet inventory differs from validated workbook".into(),
                ),
                Err(error) => self.fallback(None, format!("calamine initialization: {error}")),
            }
            self.report.calamine_open_micros += micros(started);
        }
        Ok(match &mut self.reader {
            CalamineReader::Open(reader) => Some(reader.as_mut()),
            CalamineReader::Disabled | CalamineReader::Pending(_) => None,
        })
    }

    fn route(
        &mut self,
        sheet: &Sheet,
        route: NativeRoute,
        cells: u64,
        omitted: u64,
        reason: impl Into<String>,
    ) {
        let (label, complete_scan, omitted_blank_cells) = match route {
            NativeRoute::DenseSample => ("canonical_dense_sample", false, 0),
            NativeRoute::NoCompaction => ("canonical_no_compaction", true, 0),
            NativeRoute::CompactValues => ("canonical_compact_values", true, omitted),
            NativeRoute::SparseValues => ("calamine_sparse_values", true, omitted),
        };
        self.report.routes.push(ContentRoute {
            sheet_id: sheet.id.clone(),
            route: label.into(),
            inspected_cells: cells,
            omitted_blank_cells,
            omittable_blank_cells: omitted,
            complete_scan,
            reason: reason.into(),
        });
    }

    fn fallback(&mut self, sheet_id: Option<String>, reason: String) {
        self.report.fallbacks.push(ContentFallback {
            sheet_id,
            reason: reason.chars().take(512).collect(),
        });
    }

    pub fn prepare(
        &mut self,
        package: &Package,
        bytes: &[u8],
        sheet: &Sheet,
        styles: &Styles,
        limits: &Limits,
        previous_cells: u64,
        started: Instant,
    ) -> Result<Option<PreparedSheet>, PackageError> {
        if matches!(self.reader, CalamineReader::Disabled) {
            return Ok(None);
        }
        let scan_started = Instant::now();
        let compact = compact_sheet(
            bytes,
            styles,
            &mut self.safe_blank_formats,
            limits,
            previous_cells,
            started,
        )?;
        self.report.compact_scan_micros += micros(scan_started);
        let mut prepared = match compact {
            Compaction::Prepared(prepared) => prepared,
            Compaction::Dense {
                inspected,
                omittable,
            } => {
                self.report.density_routed_sheets += 1;
                self.route(
                    sheet,
                    NativeRoute::DenseSample,
                    inspected,
                    omittable,
                    format!(
                        "fewer than half of the first {inspected} cells are safely removable blanks"
                    ),
                );
                return Ok(None);
            }
            Compaction::Canonical => {
                self.fallback(
                    Some(sheet.id.clone()),
                    "worksheet requires canonical XML handling".into(),
                );
                return Ok(None);
            }
        };
        if prepared.omitted == 0
            || (prepared.omitted < MIN_CALAMINE_OMISSIONS
                && prepared.omitted < prepared.cells.div_ceil(4))
        {
            self.report.density_routed_sheets += 1;
            self.route(
                sheet,
                NativeRoute::NoCompaction,
                prepared.cells,
                prepared.omitted,
                format!("fewer than {MIN_CALAMINE_OMISSIONS} blanks and less than 25 percent safe omission"),
            );
            return Ok(None);
        }
        self.report.omitted_blank_cells += prepared.omitted;
        if prepared.omitted < MIN_CALAMINE_OMISSIONS
            || prepared.omitted < prepared.cells.div_ceil(2)
        {
            self.report.density_routed_sheets += 1;
            self.route(
                sheet,
                NativeRoute::CompactValues,
                prepared.cells,
                prepared.omitted,
                format!(
                    "Calamine scalar reread requires at least {MIN_CALAMINE_OMISSIONS} omitted blanks and 50 percent omission"
                ),
            );
            return Ok(Some(prepared));
        }
        let Some(reader) = self.ensure_reader(package)? else {
            self.route(
                sheet,
                NativeRoute::CompactValues,
                prepared.cells,
                prepared.omitted,
                "Calamine unavailable; compact XML retains canonical scalar parsing",
            );
            return Ok(Some(prepared));
        };
        check_time(limits, started)?;
        let read_started = Instant::now();
        let name = sheet.name_raw.as_deref().unwrap_or(&sheet.name);
        let result = Self::read_values(reader, name, limits, started);
        self.report.calamine_values_micros += micros(read_started);
        let (route, reason) = match result {
            Ok(values) => {
                prepared.values = Some(values);
                self.report.calamine_sheets += 1;
                (
                    NativeRoute::SparseValues,
                    "sufficient measured blank omission for sparse scalar verification",
                )
            }
            Err(CalamineError::Fallback(reason)) => {
                self.fallback(Some(sheet.id.clone()), reason);
                (
                    NativeRoute::CompactValues,
                    "Calamine scalar failure; compact XML retains canonical scalar parsing",
                )
            }
            Err(CalamineError::Package(error)) => return Err(error),
        };
        self.route(sheet, route, prepared.cells, prepared.omitted, reason);
        Ok(Some(prepared))
    }

    fn read_values(
        reader: &mut ScalarReader,
        name: &str,
        limits: &Limits,
        started: Instant,
    ) -> Result<BTreeMap<CellAddress, CellValue>, CalamineError> {
        let mut reader = reader
            .worksheet_cells_reader(name)
            .map_err(|error| CalamineError::Fallback(format!("calamine worksheet: {error}")))?;
        let mut result = BTreeMap::new();
        let mut text_bytes = 0u64;
        let mut records = 0u64;
        while let Some(cell) = reader
            .next_cell()
            .map_err(|error| CalamineError::Fallback(format!("calamine scalar: {error}")))?
        {
            records += 1;
            Limits::check("cells", records, limits.max_cells).map_err(PackageError::from)?;
            check_time(limits, started)?;
            let value = match cell.get_value() {
                DataRef::Empty => continue,
                DataRef::String(s) => CellValue::String(s.clone()),
                DataRef::SharedString(s) => CellValue::String((*s).into()),
                DataRef::Int(n) => CellValue::Number(*n as f64),
                DataRef::Float(n) if n.is_finite() => CellValue::Number(*n),
                DataRef::DateTime(n) if n.as_f64().is_finite() => CellValue::Number(n.as_f64()),
                DataRef::Bool(v) => CellValue::Boolean(*v),
                DataRef::Error(e) => CellValue::Error(e.to_string()),
                DataRef::DateTimeIso(s) => CellValue::Date(s.clone()),
                other => {
                    return Err(CalamineError::Fallback(format!(
                        "calamine scalar type: {other:?}"
                    )));
                }
            };
            let bytes = match &value {
                CellValue::String(s) | CellValue::Error(s) | CellValue::Date(s) => s.len() as u64,
                _ => 0,
            };
            Limits::check("individual string bytes", bytes, limits.max_string_bytes)
                .map_err(PackageError::from)?;
            text_bytes = text_bytes.saturating_add(bytes);
            Limits::check(
                "decoded model text bytes",
                text_bytes,
                limits.max_decoded_text_bytes,
            )
            .map_err(PackageError::from)?;
            let (row, column) = cell.get_position();
            let address = CellAddress::new(row + 1, column + 1).map_err(|_| {
                CalamineError::Fallback("calamine cell outside worksheet bounds".into())
            })?;
            if result.insert(address, value).is_some() {
                return Err(CalamineError::Fallback(
                    "calamine duplicate cell coordinate".into(),
                ));
            }
        }
        Ok(result)
    }

    /// Calamine owns the saved scalar projection where it agrees with the
    /// lexical parser. Differences (notably whitespace and text escapes) retain
    /// the canonical value and are reported; raw numbers and cache state never
    /// come from f64 formatting or an inferred empty value.
    fn apply_values(&mut self, sheet: &mut Sheet, mut values: BTreeMap<CellAddress, CellValue>) {
        let mut differences = 0u64;
        for cell in &mut sheet.cells {
            let value = if let Some(formula) = &mut cell.formula {
                if formula.cache.raw == RawValue::Missing {
                    continue;
                }
                &mut formula.cache.value
            } else {
                &mut cell.stored.value
            };
            let projected = values.remove(&cell.address);
            match (value.as_ref(), projected) {
                (Some(original), Some(projected)) if original == &projected => {
                    *value = Some(projected);
                    self.report.calamine_values += 1;
                }
                (None | Some(CellValue::Blank), None) => (),
                (Some(CellValue::String(text)), None) if text.is_empty() => (),
                _ => {
                    differences += 1;
                    self.report.canonical_values += 1;
                }
            }
        }
        differences += values.len() as u64;
        self.report.scalar_mismatches += differences;
        if differences != 0 {
            self.fallback(Some(sheet.id.clone()), format!(
                "canonical scalar spelling/semantics retained for {differences} reader differences"
            ));
        }
    }
}

#[cfg(not(target_os = "wasi"))]
enum CalamineError {
    Fallback(String),
    Package(PackageError),
}
#[cfg(not(target_os = "wasi"))]
impl From<PackageError> for CalamineError {
    fn from(value: PackageError) -> Self {
        Self::Package(value)
    }
}

#[cfg(not(target_os = "wasi"))]
/// Calamine resolves several initialization parts by fixed filename rather than
/// workbook relationships, and trusts SST/@uniqueCount as Vec::reserve input.
/// Permit it only when those reads refer to already validated canonical parts
/// and its reserve cannot exceed the observed, budgeted string inventory.
fn initialization_preflight(
    package: &Package,
    actual_strings: usize,
    limits: &Limits,
) -> Result<Vec<String>, CalamineError> {
    use CalamineError::Fallback;

    if !package
        .workbook_part()
        .eq_ignore_ascii_case("xl/workbook.xml")
    {
        return Err(Fallback(
            "calamine requires the canonical workbook at its fixed initialization path".into(),
        ));
    }
    let root = package.relationships("")?;
    let mut documents = root.iter().filter(|rel| {
        rel.relationship_type
            .ends_with("/relationships/officeDocument")
    });
    let document = documents.next();
    if documents.next().is_some()
        || document.is_none_or(|rel| {
            rel.target_mode != TargetMode::Internal
                || !matches!(rel.target.as_str(), "xl/workbook.xml" | "/xl/workbook.xml")
        })
    {
        return Err(Fallback(
            "calamine root relationship requires canonical path resolution".into(),
        ));
    }
    let relationships = package.relationships(package.workbook_part())?;
    for (suffix, fixed) in [
        ("styles", "xl/styles.xml"),
        ("sharedStrings", "xl/sharedStrings.xml"),
    ] {
        let mut linked = relationships.iter().filter(|rel| {
            rel.relationship_type
                .rsplit_once('/')
                .is_some_and(|(namespace, kind)| {
                    kind == suffix && matches!(namespace, OFFICE_REL_NS | STRICT_OFFICE_REL_NS)
                })
        });
        let link = linked.next();
        if linked.next().is_some()
            || link.is_some_and(|rel| {
                rel.target_mode != TargetMode::Internal
                    || !rel
                        .resolved_target
                        .as_deref()
                        .is_some_and(|part| part.eq_ignore_ascii_case(fixed))
            })
            || package.contains(fixed) != link.is_some()
        {
            return Err(Fallback(format!(
                "calamine fixed {suffix} path differs from validated workbook relationships"
            )));
        }
    }
    // Calamine joins sheet targets without resolving dot segments or decoding
    // XML entities. Only permit paths for which that yields the same part.
    for rel in &relationships {
        if rel.id.contains('&') || rel.target.contains('&') {
            return Err(Fallback(
                "calamine relationship decoding requires canonical handling".into(),
            ));
        }
        if rel.target_mode == TargetMode::Internal {
            let path = rel
                .target
                .strip_prefix('/')
                .map(str::to_owned)
                .unwrap_or_else(|| format!("xl/{}", rel.target));
            if !rel
                .resolved_target
                .as_deref()
                .is_some_and(|target| target.eq_ignore_ascii_case(&path))
            {
                return Err(Fallback(
                    "calamine relationship target requires canonical path resolution".into(),
                ));
            }
        }
    }
    if package.contains("xl/sharedStrings.xml") {
        let bytes = package.read_part("xl/sharedStrings.xml")?;
        plain_initialization_xml(&bytes, "sst", actual_strings, limits).map_err(Fallback)?;
    }
    let workbook = package.read_part(package.workbook_part())?;
    plain_initialization_xml(&workbook, "workbook", actual_strings, limits).map_err(Fallback)
}

#[cfg(not(target_os = "wasi"))]
fn plain_initialization_xml(
    bytes: &[u8],
    root: &str,
    actual_strings: usize,
    limits: &Limits,
) -> Result<Vec<String>, String> {
    let input =
        std::str::from_utf8(bytes).map_err(|_| "calamine initialization XML is not UTF-8")?;
    let mut reader = NsReader::from_str(input);
    let mut stack = Vec::<String>::new();
    let mut names = Vec::new();
    let mut seen_names = BTreeSet::new();
    let mut strings = 0usize;
    loop {
        let (namespace, event) = reader
            .read_resolved_event()
            .map_err(|_| "calamine initialization XML requires canonical handling")?;
        let spreadsheet = matches!(namespace, ResolveResult::Bound(namespace)
            if matches!(namespace.as_ref(), crate::xml::SPREADSHEET_NS | crate::xml::STRICT_SPREADSHEET_NS));
        let empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(event) | Event::Empty(event) => {
                let local = event.local_name();
                let name = local.as_ref();
                if stack.is_empty() && (name != root || !spreadsheet) {
                    return Err(
                        "calamine initialization XML requires canonical namespace handling".into(),
                    );
                }
                if root == "workbook" && stack.iter().any(|parent| parent == "definedName") {
                    return Err("calamine defined-name text requires canonical handling".into());
                }
                let mut sheet_name = None;
                let mut sheet_ids = 0;
                for attribute in event.attributes() {
                    let attribute =
                        attribute.map_err(|_| "invalid initialization XML attributes")?;
                    if attribute.key.as_namespace_binding().is_some() {
                        if attribute.value.contains('&') {
                            return Err(
                                "calamine initialization namespace requires canonical decoding"
                                    .into(),
                            );
                        }
                    }
                    if root == "sst" && stack.is_empty() && attribute.key.as_ref() == "uniqueCount"
                    {
                        let count = attribute
                            .value
                            .parse::<usize>()
                            .map_err(|_| "calamine shared-string allocation hint is invalid")?;
                        if count > actual_strings || count as u64 > limits.max_shared_strings {
                            return Err("calamine shared-string allocation hint exceeds observed bounded records".into());
                        }
                    }
                    if root == "workbook" && name == "sheet" {
                        if attribute.key.as_ref() == "name" {
                            sheet_name = Some(
                                attribute
                                    .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                    .map_err(|_| "invalid sheet name")?
                                    .into_owned(),
                            );
                        }
                        if attribute.key.local_name().as_ref() == "id" {
                            sheet_ids += 1;
                            if attribute.value.contains('&') {
                                return Err(
                                    "calamine sheet relationship requires canonical decoding"
                                        .into(),
                                );
                            }
                        }
                    }
                }
                // Calamine consumes these local names without checking their
                // namespace. Harmless extension formatting may coexist with
                // standard prefixes; consumed text or sheet fields must have
                // the same standard namespace and direct ancestry as ours.
                if root == "sst" && matches!(name, "sst" | "si" | "r" | "rPh" | "t") {
                    let valid_path = match name {
                        "sst" => stack.is_empty(),
                        "si" => stack.as_slice() == ["sst"],
                        "r" | "rPh" => stack.as_slice() == ["sst", "si"],
                        "t" => {
                            stack.as_slice() == ["sst", "si"]
                                || stack.as_slice() == ["sst", "si", "r"]
                                || stack.as_slice() == ["sst", "si", "rPh"]
                        }
                        _ => false,
                    };
                    if !spreadsheet || !valid_path {
                        return Err(
                            "calamine shared-string content requires canonical handling".into()
                        );
                    }
                    if name == "si" {
                        strings += 1;
                    }
                }
                if root == "workbook"
                    && matches!(
                        name,
                        "workbook" | "workbookPr" | "sheets" | "definedNames" | "definedName"
                    )
                {
                    let valid_path = match name {
                        "workbook" => stack.is_empty(),
                        "workbookPr" | "sheets" | "definedNames" => {
                            stack.as_slice() == ["workbook"]
                        }
                        "definedName" => stack.as_slice() == ["workbook", "definedNames"],
                        _ => false,
                    };
                    if !spreadsheet || !valid_path {
                        return Err("calamine workbook content requires canonical handling".into());
                    }
                }
                if root == "workbook" && name == "sheet" {
                    if !spreadsheet || stack.as_slice() != ["workbook", "sheets"] || sheet_ids != 1
                    {
                        return Err("calamine sheet layout requires canonical handling".into());
                    }
                    let name = sheet_name.ok_or("calamine sheet name is absent")?;
                    if !seen_names.insert(name.clone()) {
                        return Err("calamine sheet names are ambiguous".into());
                    }
                    names.push(name);
                    if names.len() as u64 > limits.max_sheets {
                        return Err(
                            "calamine sheet inventory exceeds configured sheet ceiling".into()
                        );
                    }
                }
                if !empty {
                    stack.push(name.into());
                }
            }
            Event::End(_) => {
                stack.pop();
            }
            Event::DocType(_) => return Err("calamine initialization XML contains a DTD".into()),
            Event::Eof => break,
            _ => (),
        }
    }
    if root == "sst" && strings != actual_strings {
        return Err("calamine shared-string inventory differs from canonical records".into());
    }
    Ok(names)
}

#[cfg(not(target_os = "wasi"))]
fn check_time(limits: &Limits, started: Instant) -> Result<(), PackageError> {
    let elapsed = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    Limits::check(
        "processing milliseconds",
        elapsed.max(1),
        limits.max_processing_millis,
    )?;
    Ok(())
}
