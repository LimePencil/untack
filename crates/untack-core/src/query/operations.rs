use super::*;
use crate::{
    address::{CellRange, MAX_COLUMNS},
    annotations::{self, Annotation, AnnotationSelection},
    date_display::{EXCEL_1900_SERIAL_60, cell_calendar_date},
    export::saved_scalar,
    extract::ExtractOptions,
    limits::Limits,
    model::{Cell, CellValue, RawValue, Sheet, Workbook},
};
use serde::Serialize;
use serde_json::json;
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};
use unicode_normalization::{UnicodeNormalization, is_nfc};

const CHART_COVERAGE_OPERATION: &str = "inspect --charts";

#[derive(Serialize)]
struct ChartsRequest<'a> {
    options: &'a QueryOptions,
    sheet: Option<&'a str>,
}

/// Page through saved charts in workbook sheet order, then saved chart order.
/// Extract with `ExtractOptions::include_charts` to populate the chart model.
pub fn charts(
    workbook: &Workbook,
    options: &QueryOptions,
    selector: Option<SheetSelector<'_>>,
    limits: &Limits,
) -> Result<QueryResponse, QueryError> {
    let request = ChartsRequest {
        options,
        sheet: selector.map(|selector| match selector {
            SheetSelector::NameOrId(value) | SheetSelector::Id(value) => value,
        }),
    };
    let mut page = Page::new(
        workbook, "charts", options, &request, limits, selector, false,
    )?;
    page.coverage_details_operation = CHART_COVERAGE_OPERATION;
    let selected = selector
        .map(|selector| selector.resolve(workbook))
        .transpose()?;
    if selected.is_some_and(|sheet| !sheet_visible(sheet, options)) {
        return Err(QueryError::new(
            "hidden_sheet_excluded",
            "selected sheet is hidden; remove --exclude-hidden to retrieve it",
        ));
    }
    for sheet in ordered_sheets(workbook).into_iter().filter(|sheet| {
        !sheet.charts.is_empty()
            && selected.is_none_or(|selected| selected.id == sheet.id)
            && sheet_visible(sheet, options)
    }) {
        let visibility = VisibilityIndex::new(sheet, options.include_hidden, || page.check_time())?;
        for chart in &sheet.charts {
            page.check_time()?;
            if anchor_selected(chart.anchor, None, &visibility) {
                page.add("chart", sheet_source(workbook, sheet, chart.anchor), chart)?;
            }
        }
    }
    page.finish()
}

/// Inventory all relevant metadata and bounded, explicitly sampled cell previews.
pub fn inspect(
    workbook: &Workbook,
    request: &InspectRequest,
    limits: &Limits,
) -> Result<QueryResponse, QueryError> {
    inspect_workbook(workbook, request, None, limits, false, None)
}

/// Inspect a workbook extracted with `ExtractOptions::include_charts`.
pub fn inspect_with_charts(
    workbook: &Workbook,
    request: &InspectRequest,
    limits: &Limits,
) -> Result<QueryResponse, QueryError> {
    inspect_workbook(workbook, request, None, limits, true, None)
}

/// Inspect exact item kinds in ordinary inspection order.
/// An empty set selects all kinds. Order and duplicates do not affect continuations.
/// Pass `include_charts` for a workbook extracted with chart support.
pub fn inspect_with_kinds<'a>(
    workbook: &Workbook,
    request: &InspectRequest,
    limits: &Limits,
    include_charts: bool,
    kinds: impl IntoIterator<Item = &'a str>,
) -> Result<QueryResponse, QueryError> {
    inspect_selected(workbook, request, None, limits, include_charts, kinds)
}

/// Inspect the selected sheet and applicable workbook metadata in ordinary
/// inspection order. Omit the selector to inspect the entire workbook.
/// An empty kind set selects all kinds.
pub fn inspect_selected<'a>(
    workbook: &Workbook,
    request: &InspectRequest,
    selector: Option<SheetSelector<'_>>,
    limits: &Limits,
    include_charts: bool,
    kinds: impl IntoIterator<Item = &'a str>,
) -> Result<QueryResponse, QueryError> {
    let kinds: BTreeSet<_> = kinds.into_iter().collect();
    let kinds = (!kinds.is_empty()).then_some(&kinds);
    inspect_workbook(workbook, request, selector, limits, include_charts, kinds)
}

#[derive(Serialize)]
struct InspectBinding<'a> {
    #[serde(flatten)]
    request: &'a InspectRequest,
    #[serde(skip_serializing_if = "Option::is_none")]
    include_charts: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kinds: Option<&'a BTreeSet<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sheet: Option<&'a str>,
}

fn inspect_workbook(
    workbook: &Workbook,
    request: &InspectRequest,
    selector: Option<SheetSelector<'_>>,
    limits: &Limits,
    include_charts: bool,
    kinds: Option<&BTreeSet<&str>>,
) -> Result<QueryResponse, QueryError> {
    if request.preview_cells > limits.max_response_items {
        return Err(QueryError::new(
            "invalid_limit",
            format!(
                "preview_cells must be at most {}",
                limits.max_response_items
            ),
        ));
    }
    if request.preview_cells != 0 && request.options.text_limit > limits.max_preview_chars {
        return Err(QueryError::new(
            "invalid_limit",
            format!(
                "inspect preview cap max_preview_chars is {}; use --text-limit at most this cap or --preview-cells 0",
                limits.max_preview_chars
            ),
        ));
    }
    let selected = selector
        .map(|selector| selector.resolve(workbook))
        .transpose();
    let visible_with_hidden_rows =
        |sheet: &Sheet| sheet_visible(sheet, &request.options) && sheet.rows_hidden_by_default;
    let default_hidden_rows = !request.options.include_hidden
        && match &selected {
            Ok(Some(sheet)) => visible_with_hidden_rows(sheet),
            Ok(None) => workbook.sheets.iter().any(visible_with_hidden_rows),
            Err(_) => false,
        };
    let mut page = Page::new(
        workbook,
        "inspect",
        &request.options,
        &InspectBinding {
            request,
            include_charts: include_charts.then_some(true),
            kinds,
            sheet: selector.map(|selector| match selector {
                SheetSelector::NameOrId(value) | SheetSelector::Id(value) => value,
            }),
        },
        limits,
        selector,
        default_hidden_rows,
    )?;
    let selected = selected?;
    if selected.is_some_and(|sheet| !sheet_visible(sheet, &request.options)) {
        return Err(QueryError::new(
            "hidden_sheet_excluded",
            "selected sheet is hidden; remove --exclude-hidden to retrieve it",
        ));
    }
    page.item_kinds = kinds;
    if include_charts {
        page.coverage_details_operation = CHART_COVERAGE_OPERATION;
    }
    add_workbook_metadata(&mut page, selected, ExtensionRecords::Full)?;
    for part in &workbook.package_parts {
        page.add("package_part", document_source(workbook), part)?;
    }
    for format in &workbook.styles.number_formats {
        page.add("number_format", document_source(workbook), format)?;
    }
    for format in &workbook.styles.cell_formats {
        page.add("cell_format", document_source(workbook), format)?;
    }
    for format in &workbook.styles.cell_style_formats {
        page.add("cell_style_format", document_source(workbook), format)?;
    }
    for derived in &workbook.derived {
        page.add("derived", document_source(workbook), derived)?;
    }
    for sheet in selected
        .map_or_else(|| ordered_sheets(workbook), |sheet| vec![sheet])
        .into_iter()
        .filter(|sheet| sheet_visible(sheet, &request.options))
    {
        let visibility =
            VisibilityIndex::new(sheet, request.options.include_hidden, || page.check_time())?;
        add_sheet_metadata(&mut page, sheet, None, &visibility, 0)?;
        if page.includes_kind("preview_policy") {
            page.check_time()?;
            let eligible = if !visibility.has_hidden_coordinates() {
                sheet.cells.len() as u64
            } else {
                let mut eligible = 0;
                for cell in &sheet.cells {
                    page.check_time()?;
                    if visibility.address_visible(cell.address) {
                        eligible += 1;
                    }
                }
                eligible
            };
            page.add("preview_policy", sheet_source(workbook, sheet, sheet.observed_bounds), &json!({
                "eligible_stored_cells": eligible, "preview_cells": request.preview_cells.min(eligible),
                "ordering": "row_then_column", "remaining_cells": "recover with read over observed_bounds",
            }))?;
        }
        if request.preview_cells == 0 || !page.includes_kind("preview_cell") {
            continue;
        }
        let cells = OrderedCells::new(&sheet.cells);
        page.check_time()?;
        let mut previews = 0;
        for cell in cells.iter(None) {
            if previews >= request.preview_cells {
                break;
            }
            page.check_time()?;
            if visibility.address_visible(cell.address) {
                page.add("preview_cell", cell_source(workbook, sheet, cell), cell)?;
                previews += 1;
            }
        }
    }
    page.finish()
}

fn normalized_literal(text: &str, case_sensitive: bool) -> Cow<'_, str> {
    let normalized = if is_nfc(text) {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.nfc().collect::<String>())
    };
    if case_sensitive {
        return normalized;
    }
    let lowercase = normalized.to_lowercase();
    if is_nfc(&lowercase) {
        Cow::Owned(lowercase)
    } else {
        Cow::Owned(lowercase.nfc().collect())
    }
}

pub(super) struct FindMatcher<'a> {
    query: Cow<'a, str>,
    case_sensitive: bool,
    normalize_nfc: bool,
    include_formulas: bool,
    ascii_lowercase: String,
}

impl<'a> FindMatcher<'a> {
    pub(super) fn new(request: &'a FindRequest, normalize_nfc: bool) -> Self {
        Self {
            query: if normalize_nfc {
                normalized_literal(&request.query, request.case_sensitive)
            } else if request.case_sensitive {
                Cow::Borrowed(&request.query)
            } else {
                Cow::Owned(request.query.to_lowercase())
            },
            case_sensitive: request.case_sensitive,
            normalize_nfc,
            include_formulas: request.include_formulas,
            ascii_lowercase: String::new(),
        }
    }

    fn matches_literal(&mut self, text: &str) -> bool {
        if self.normalize_nfc && !text.is_ascii() {
            normalized_literal(text, self.case_sensitive).contains(self.query.as_ref())
        } else if self.case_sensitive
            || text
                .bytes()
                .all(|byte| byte.is_ascii() && !byte.is_ascii_uppercase())
        {
            text.contains(self.query.as_ref())
        } else if text.len() <= 4096 && text.is_ascii() {
            self.ascii_lowercase.clear();
            self.ascii_lowercase.push_str(text);
            self.ascii_lowercase.make_ascii_lowercase();
            self.ascii_lowercase.contains(self.query.as_ref())
        } else {
            text.to_lowercase().contains(self.query.as_ref())
        }
    }

    fn value_matches(&mut self, value: &CellValue) -> bool {
        match value {
            CellValue::String(value) | CellValue::Error(value) | CellValue::Date(value) => {
                self.matches_literal(value)
            }
            CellValue::Boolean(value) => {
                let text = if *value { "true" } else { "false" };
                text.contains(self.query.as_ref())
            }
            CellValue::Number(_) | CellValue::Blank | CellValue::Unsupported { .. } => false,
        }
    }

    pub(super) fn matching_fields(&mut self, cell: &Cell) -> MatchFields {
        let mut fields = MatchFields::default();
        let (value, raw, field, raw_field) = if let Some(formula) = &cell.formula {
            (
                formula.cache.value.as_ref(),
                &formula.cache.raw,
                MatchField::CacheValue,
                MatchField::CacheRaw,
            )
        } else {
            (
                cell.stored.value.as_ref(),
                &cell.stored.raw_value,
                MatchField::StoredValue,
                MatchField::StoredRaw,
            )
        };
        if matches!(value, Some(CellValue::Number(_))) {
            // The f64 interpretation can round integers and decimals. Search the
            // original numeric spelling, including signs, zeros and exponents.
            if let RawValue::Text(text) = raw
                && self.matches_literal(text)
            {
                fields.push(raw_field);
            }
        } else if value.is_some_and(|value| self.value_matches(value)) {
            fields.push(field);
        }
        if self.include_formulas
            && let Some(formula) = &cell.formula
        {
            if self.matches_literal(&formula.text) {
                fields.push(MatchField::FormulaText);
            }
            if formula
                .derived_expression_text()
                .is_some_and(|text| self.matches_literal(text))
            {
                fields.push(MatchField::DerivedExpression);
            }
        }
        fields
    }
}

fn saved_calendar_date(cell: &Cell, workbook: &Workbook) -> Option<String> {
    let (Some(CellValue::Number(number)), RawValue::Text(_)) = saved_scalar(cell) else {
        return None;
    };
    let date = cell_calendar_date(*number, cell.style.as_ref()?, workbook)?;
    (date != EXCEL_1900_SERIAL_60).then_some(date)
}

#[derive(Clone, Copy)]
enum MatchField {
    StoredValue,
    StoredRaw,
    CacheValue,
    CacheRaw,
    FormulaText,
    DerivedExpression,
    CalendarDate,
}

#[derive(Clone, Copy, Default)]
pub(super) struct MatchFields(u8);

impl MatchFields {
    fn push(&mut self, field: MatchField) {
        self.0 |= 1 << field as u8;
    }

    fn contains(self, field: MatchField) -> bool {
        self.0 & (1 << field as u8) != 0
    }

    pub(super) fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(super) fn names(self) -> impl Iterator<Item = &'static str> {
        [
            (MatchField::StoredValue, "stored.value"),
            (MatchField::StoredRaw, "stored.raw_value"),
            (MatchField::CacheValue, "formula.cache.value"),
            (MatchField::CacheRaw, "formula.cache.raw"),
            (MatchField::FormulaText, "formula.text"),
            (
                MatchField::DerivedExpression,
                "formula.derived_expression.value",
            ),
            (MatchField::CalendarDate, "calendar_date"),
        ]
        .into_iter()
        .filter_map(move |(field, name)| self.contains(field).then_some(name))
    }
}

impl Serialize for MatchFields {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.names())
    }
}

/// Literal search of typed stored values/saved results and optionally original
/// formula text or separately labeled derived expressions. Numbers use their raw spelling, without numeric
/// normalization or f64 rounding. Saved formula caches are never recomputed.
pub fn find(
    workbook: &Workbook,
    request: &FindRequest,
    limits: &Limits,
) -> Result<QueryResponse, QueryError> {
    let selector = request.sheet.as_deref().map(SheetSelector::NameOrId);
    find_selected(
        workbook,
        request,
        limits,
        selector,
        FindMode::default(),
        None,
    )
}

/// Run a literal search with `request.sheet` matched only against stable IDs.
/// An absent sheet still searches every eligible sheet.
pub fn find_by_sheet_id(
    workbook: &Workbook,
    request: &FindRequest,
    limits: &Limits,
) -> Result<QueryResponse, QueryError> {
    let selector = request.sheet.as_deref().map(SheetSelector::Id);
    find_selected(
        workbook,
        request,
        limits,
        selector,
        FindMode::default(),
        None,
    )
}

/// Run a literal search over cell evidence and saved comment or drawing text.
/// An explicit selector overrides `request.sheet`, which otherwise matches a
/// sheet name or ID. Annotations follow cell matches on each selected sheet.
pub fn find_with_annotations(
    workbook: &Workbook,
    request: &FindRequest,
    limits: &Limits,
    selector: Option<SheetSelector<'_>>,
) -> Result<QueryResponse, QueryError> {
    FindPager::new(workbook).find_with_annotations(request, limits, selector)
}

/// Find a literal substring after applying Unicode NFC to the query and searched text.
/// Case-insensitive search applies NFC before and after Unicode lowercasing.
/// Returned evidence retains its original text and addresses. Keep this mode
/// when resuming a continuation. An explicit selector overrides `request.sheet`.
/// With `include_annotations`, also search saved comment and drawing text.
pub fn find_with_nfc(
    workbook: &Workbook,
    request: &FindRequest,
    limits: &Limits,
    selector: Option<SheetSelector<'_>>,
    include_annotations: bool,
) -> Result<QueryResponse, QueryError> {
    let selector = selector.or_else(|| request.sheet.as_deref().map(SheetSelector::NameOrId));
    find_selected(
        workbook,
        request,
        limits,
        selector,
        FindMode {
            include_annotations,
            normalize_nfc: true,
            ..FindMode::default()
        },
        None,
    )
}

/// Also search the calendar display of saved numeric cells in recognized date formats.
pub fn find_with_calendar_dates(
    workbook: &Workbook,
    request: &FindRequest,
    limits: &Limits,
    selector: Option<SheetSelector<'_>>,
    include_annotations: bool,
    normalize_nfc: bool,
) -> Result<QueryResponse, QueryError> {
    let selector = selector.or_else(|| request.sheet.as_deref().map(SheetSelector::NameOrId));
    let mode = FindMode {
        include_annotations,
        normalize_nfc,
        calendar_dates: true,
        ..FindMode::default()
    };
    find_selected(workbook, request, limits, selector, mode, None)
}

/// Optional matching modes for a search within a selected rectangle.
#[derive(Default, Clone, Copy)]
pub struct FindRangeOptions {
    pub include_annotations: bool,
    pub normalize_nfc: bool,
    pub calendar_dates: bool,
}

impl FindRangeOptions {
    fn mode(self, range: CellRange, include_charts: bool) -> FindMode {
        FindMode {
            range: Some(range),
            include_annotations: self.include_annotations,
            include_charts: self.include_annotations && include_charts,
            normalize_nfc: self.normalize_nfc,
            calendar_dates: self.calendar_dates,
        }
    }
}

/// Search stored cells within a rectangle on one explicitly selected sheet.
/// Context stays within the rectangle. Optional annotations qualify when their
/// saved anchor intersects it, subject to the requested visibility filter.
pub fn find_in_range(
    workbook: &Workbook,
    request: &FindRequest,
    limits: &Limits,
    selector: SheetSelector<'_>,
    range: CellRange,
    include_annotations: bool,
) -> Result<QueryResponse, QueryError> {
    find_in_range_with_options(
        workbook,
        request,
        limits,
        selector,
        range,
        FindRangeOptions {
            include_annotations,
            ..FindRangeOptions::default()
        },
    )
}

/// Search within a selected rectangle with the specified matching modes.
pub fn find_in_range_with_options(
    workbook: &Workbook,
    request: &FindRequest,
    limits: &Limits,
    selector: SheetSelector<'_>,
    range: CellRange,
    options: FindRangeOptions,
) -> Result<QueryResponse, QueryError> {
    find_selected(
        workbook,
        request,
        limits,
        Some(selector),
        options.mode(range, false),
        None,
    )
}

/// Page through repeated evidence searches on one immutable workbook.
pub struct FindPager<'a> {
    workbook: &'a Workbook,
    hits: Option<FindHits<'a>>,
    extract_options: ExtractOptions,
}

impl<'a> FindPager<'a> {
    /// Start a pager without scanning any cells.
    pub fn new(workbook: &'a Workbook) -> Self {
        Self::new_with_options(workbook, ExtractOptions::default())
    }

    /// Bind annotation continuations to the chart option used to extract the workbook.
    pub fn new_with_options(workbook: &'a Workbook, extract_options: ExtractOptions) -> Self {
        Self {
            workbook,
            hits: None,
            extract_options,
        }
    }

    /// Match `request.sheet` against exact sheet names or stable IDs.
    pub fn find(
        &mut self,
        request: &FindRequest,
        limits: &Limits,
    ) -> Result<QueryResponse, QueryError> {
        let selector = request.sheet.as_deref().map(SheetSelector::NameOrId);
        self.find_selected(request, limits, selector, FindMode::default())
    }

    /// Match `request.sheet` only against stable IDs.
    pub fn find_by_sheet_id(
        &mut self,
        request: &FindRequest,
        limits: &Limits,
    ) -> Result<QueryResponse, QueryError> {
        let selector = request.sheet.as_deref().map(SheetSelector::Id);
        self.find_selected(request, limits, selector, FindMode::default())
    }

    /// Page through a search confined to a rectangle on one selected sheet.
    /// Searches that include annotations do not use the cached cell matches.
    pub fn find_in_range(
        &mut self,
        request: &FindRequest,
        limits: &Limits,
        selector: SheetSelector<'_>,
        range: CellRange,
        include_annotations: bool,
    ) -> Result<QueryResponse, QueryError> {
        self.find_in_range_with_options(
            request,
            limits,
            selector,
            range,
            FindRangeOptions {
                include_annotations,
                ..FindRangeOptions::default()
            },
        )
    }

    /// Search within a selected rectangle with the specified matching modes.
    pub fn find_in_range_with_options(
        &mut self,
        request: &FindRequest,
        limits: &Limits,
        selector: SheetSelector<'_>,
        range: CellRange,
        options: FindRangeOptions,
    ) -> Result<QueryResponse, QueryError> {
        let mode = options.mode(range, self.extract_options.include_charts);
        self.find_selected(request, limits, Some(selector), mode)
    }

    /// Search cell evidence and saved annotations with the workbook's extraction options.
    pub fn find_with_annotations(
        &self,
        request: &FindRequest,
        limits: &Limits,
        selector: Option<SheetSelector<'_>>,
    ) -> Result<QueryResponse, QueryError> {
        let selector = selector.or_else(|| request.sheet.as_deref().map(SheetSelector::NameOrId));
        find_selected(
            self.workbook,
            request,
            limits,
            selector,
            FindMode {
                include_annotations: true,
                include_charts: self.extract_options.include_charts,
                ..FindMode::default()
            },
            None,
        )
    }

    /// Search with Unicode NFC while retaining the original evidence.
    /// An explicit selector overrides `request.sheet`. Cell-only searches can reuse saved hits.
    pub fn find_with_nfc(
        &mut self,
        request: &FindRequest,
        limits: &Limits,
        selector: Option<SheetSelector<'_>>,
        include_annotations: bool,
    ) -> Result<QueryResponse, QueryError> {
        let selector = selector.or_else(|| request.sheet.as_deref().map(SheetSelector::NameOrId));
        let mode = FindMode {
            include_annotations,
            include_charts: include_annotations && self.extract_options.include_charts,
            normalize_nfc: true,
            ..FindMode::default()
        };
        self.find_selected(request, limits, selector, mode)
    }

    /// Search saved numeric values by calendar display as well as original evidence.
    pub fn find_with_calendar_dates(
        &mut self,
        request: &FindRequest,
        limits: &Limits,
        selector: Option<SheetSelector<'_>>,
        include_annotations: bool,
        normalize_nfc: bool,
    ) -> Result<QueryResponse, QueryError> {
        let selector = selector.or_else(|| request.sheet.as_deref().map(SheetSelector::NameOrId));
        let mode = FindMode {
            include_annotations,
            include_charts: include_annotations && self.extract_options.include_charts,
            normalize_nfc,
            calendar_dates: true,
            ..FindMode::default()
        };
        self.find_selected(request, limits, selector, mode)
    }

    fn find_selected(
        &mut self,
        request: &FindRequest,
        limits: &Limits,
        selector: Option<SheetSelector<'_>>,
        mode: FindMode,
    ) -> Result<QueryResponse, QueryError> {
        find_selected(
            self.workbook,
            request,
            limits,
            selector,
            mode,
            (!mode.include_annotations).then_some(&mut self.hits),
        )
    }
}

struct SheetHits<'a> {
    sheet: &'a Sheet,
    matches: Vec<(&'a Cell, MatchFields)>,
}

struct FindHits<'a> {
    request_hash: String,
    sheets: Vec<SheetHits<'a>>,
    count: usize,
}

// A cell pointer and field flags use a quarter of the former tuple size.
const MAX_CACHED_FIND_HITS: usize = 32_768;
const MAX_CACHED_FIND_SHEETS: usize = 8_192;

fn add_match(
    page: &mut Page<'_>,
    sheet: &Sheet,
    cells: &OrderedCells<'_>,
    visibility: &VisibilityIndex,
    (cell, fields): (&Cell, &MatchFields),
    radius: u32,
    range: Option<CellRange>,
) -> Result<(), QueryError> {
    let workbook = page.workbook;
    page.add_lazy("match", cell_source(workbook, sheet, cell), || {
        let context: Vec<_> = cells
            .neighbors(cell.address, radius)
            .filter(|other| {
                range.is_none_or(|range| range.contains(other.address))
                    && visibility.address_visible(other.address)
            })
            .map(|other| {
                let source = cell_source(workbook, sheet, other).into_owned();
                json!({ "source": source, "cell": other })
            })
            .collect();
        let mut data = json!({
            "sheet_name": sheet.name, "matched_fields": fields,
            "cell": cell, "context": context
        });
        if fields.contains(MatchField::CalendarDate) {
            let date = saved_calendar_date(cell, workbook).expect("matched saved calendar date");
            data["calendar_date"] = json!(date);
        }
        Ok(data)
    })
}

#[derive(Default, Clone, Copy)]
struct FindMode {
    range: Option<CellRange>,
    include_annotations: bool,
    include_charts: bool,
    normalize_nfc: bool,
    calendar_dates: bool,
}

#[derive(Serialize)]
struct FindCursorRequest<'a> {
    #[serde(flatten)]
    request: &'a FindRequest,
    #[serde(skip_serializing_if = "Option::is_none")]
    annotation_order: Option<&'static str>,
    #[serde(flatten)]
    sheet: Option<FindSheetBinding<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    normalization: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    range: Option<CellRange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    calendar_dates: Option<&'static str>,
}

#[derive(Serialize)]
struct FindSheetBinding<'a> {
    selected_sheet: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    include_charts: Option<bool>,
}

#[derive(Serialize)]
struct AnnotationMatch<'a> {
    sheet_name: &'a str,
    matched_fields: [&'static str; 1],
    #[serde(flatten)]
    annotation: Annotation<'a>,
    text: &'a str,
}

fn find_selected<'a>(
    workbook: &'a Workbook,
    request: &FindRequest,
    limits: &Limits,
    selector: Option<SheetSelector<'_>>,
    mode: FindMode,
    memo: Option<&mut Option<FindHits<'a>>>,
) -> Result<QueryResponse, QueryError> {
    if request.query.is_empty() {
        return Err(QueryError::new("empty_query", "query must not be empty"));
    }
    if request.query.len() as u64 > limits.max_string_bytes {
        return Err(QueryError::new(
            "invalid_limit",
            "query exceeds the configured string byte limit",
        ));
    }
    if request.context_radius > 10 {
        return Err(QueryError::new(
            "invalid_limit",
            "context radius must be at most 10",
        ));
    }
    let cursor_request = FindCursorRequest {
        request,
        annotation_order: mode
            .include_annotations
            .then_some("cells_then_annotations_v1"),
        sheet: (mode.include_annotations
            || mode.normalize_nfc
            || mode.range.is_some()
            || mode.calendar_dates)
            .then(|| FindSheetBinding {
                selected_sheet: selector.map(|selector| match selector {
                    SheetSelector::Id(sheet) | SheetSelector::NameOrId(sheet) => sheet,
                }),
                include_charts: mode.include_charts.then_some(true),
            }),
        normalization: mode.normalize_nfc.then_some("nfc_v1"),
        range: mode.range,
        calendar_dates: mode.calendar_dates.then_some("calendar_date_v1"),
    };
    let mut page = Page::new(
        workbook,
        "find",
        &request.options,
        &cursor_request,
        limits,
        selector,
        false,
    )?;
    let selected = selector
        .map(|selector| selector.resolve(workbook))
        .transpose()?;
    if selected.is_some_and(|sheet| !sheet_visible(sheet, &request.options)) {
        return Err(QueryError::new(
            "hidden_sheet_excluded",
            "selected sheet is hidden; remove --exclude-hidden to retrieve it",
        ));
    }
    if let Some(memo) = memo.as_deref().and_then(Option::as_ref)
        && memo.request_hash == page.request_hash
    {
        page.check_time()?;
        for hits in &memo.sheets {
            let skipped = page.skip_unrequested_records(hits.matches.len(), 1)?;
            let mut remaining = &hits.matches[skipped..];
            if remaining.is_empty() {
                continue;
            }
            let visibility =
                VisibilityIndex::new(hits.sheet, request.options.include_hidden, || {
                    page.check_time()
                })?;
            let cells = OrderedCells::Stored(&hits.sheet.cells);
            while let Some(((cell, fields), suffix)) = remaining.split_first() {
                add_match(
                    &mut page,
                    hits.sheet,
                    &cells,
                    &visibility,
                    (cell, fields),
                    request.context_radius,
                    mode.range,
                )?;
                remaining = &suffix[page.skip_unrequested_records(suffix.len(), 1)?..];
            }
        }
        return page.finish();
    }

    let mut pending = memo.is_some().then(|| FindHits {
        request_hash: page.request_hash.clone(),
        sheets: Vec::new(),
        count: 0,
    });
    let mut matcher = FindMatcher::new(request, mode.normalize_nfc);
    let rows = mode
        .range
        .map(|range| range.start().row()..=range.end().row());
    for sheet in ordered_sheets(workbook).into_iter().filter(|sheet| {
        selected.is_none_or(|selected| selected.id == sheet.id)
            && sheet_visible(sheet, &request.options)
    }) {
        let visibility =
            VisibilityIndex::new(sheet, request.options.include_hidden, || page.check_time())?;
        let cells = OrderedCells::new(&sheet.cells);
        let mut sheet_matches = Vec::new();
        if matches!(cells, OrderedCells::Reordered(_)) {
            pending = None;
        }
        for cell in cells.iter(rows.clone()) {
            page.check_time()?;
            if mode
                .range
                .is_some_and(|range| !range.contains(cell.address))
                || !visibility.address_visible(cell.address)
            {
                continue;
            }
            let mut fields = matcher.matching_fields(cell);
            if mode.calendar_dates
                && saved_calendar_date(cell, workbook)
                    .is_some_and(|date| matcher.matches_literal(&date))
            {
                fields.push(MatchField::CalendarDate);
            }
            if fields.is_empty() {
                continue;
            }
            add_match(
                &mut page,
                sheet,
                &cells,
                &visibility,
                (cell, &fields),
                request.context_radius,
                mode.range,
            )?;
            if let Some(snapshot) = &mut pending {
                if snapshot.count == MAX_CACHED_FIND_HITS {
                    pending = None;
                    sheet_matches.clear();
                } else {
                    snapshot.count += 1;
                    sheet_matches.push((cell, fields));
                }
            }
        }
        if mode.include_annotations {
            annotations::visit(
                sheet,
                cells.iter(rows.clone()),
                &AnnotationSelection {
                    visibility: &visibility,
                    range: mode.range,
                    include_hidden: request.options.include_hidden,
                },
                &mut page,
                Page::check_time,
                |page, text, annotation, _| {
                    if !matcher.matches_literal(text) {
                        return Ok(());
                    }
                    page.add(
                        "annotation_match",
                        sheet_source(workbook, sheet, annotation.range()),
                        &AnnotationMatch {
                            sheet_name: &sheet.name,
                            matched_fields: ["text"],
                            annotation,
                            text,
                        },
                    )
                },
            )?;
        }
        if let Some(snapshot) = &mut pending
            && !sheet_matches.is_empty()
        {
            if snapshot.sheets.len() == MAX_CACHED_FIND_SHEETS {
                pending = None;
            } else {
                snapshot.sheets.push(SheetHits {
                    sheet,
                    matches: sheet_matches,
                });
            }
        }
    }
    let response = page.finish()?;
    if let Some(memo) = memo {
        *memo = pending.filter(|_| response.continuation.is_some());
    }
    Ok(response)
}

/// Return explicit stored cells inside an A1 range first, then relevant metadata.
/// Even A1:XFD1048576 never allocates or walks the requested rectangular grid.
pub fn read(
    workbook: &Workbook,
    request: &ReadRequest,
    limits: &Limits,
) -> Result<QueryResponse, QueryError> {
    read_selected(
        workbook,
        request.into(),
        limits,
        SheetSelector::NameOrId(&request.sheet),
        None,
        None,
        ExtensionRecords::Full,
    )
}

/// Read a range with `request.sheet` matched only against stable IDs.
pub fn read_by_sheet_id(
    workbook: &Workbook,
    request: &ReadRequest,
    limits: &Limits,
) -> Result<QueryResponse, QueryError> {
    read_selected(
        workbook,
        request.into(),
        limits,
        SheetSelector::Id(&request.sheet),
        None,
        None,
        ExtensionRecords::Full,
    )
}

#[derive(Default)]
struct ReadCache<'a> {
    sheets: SheetQueryCache<'a>,
    selection: Option<ReadIndex<'a>>,
}

// Prefix counts for one immutable selection. Every block covers stored
// records (including duplicates), never the potentially huge A1 rectangle.
struct ReadIndex<'a> {
    sheet: &'a Sheet,
    range: CellRange,
    include_hidden: bool,
    stride: usize,
    before: Vec<usize>,
    total: usize,
}

impl<'a> ReadIndex<'a> {
    fn new(sheet: &'a Sheet, request: &ReadRequest) -> Self {
        // At most 16,384 counters, even with custom extraction limits.
        let stride = sheet.cells.len().div_ceil(16_384).max(256);
        Self {
            sheet,
            range: request.range,
            include_hidden: request.options.include_hidden,
            stride,
            before: Vec::new(),
            total: 0,
        }
    }

    fn matches(&self, sheet: &Sheet, request: &ReadRequest) -> bool {
        std::ptr::eq(self.sheet, sheet)
            && self.range == request.range
            && self.include_hidden == request.options.include_hidden
    }

    fn add_page<'c>(
        &self,
        page: &mut Page<'_>,
        cells: impl Iterator<Item = &'c Cell>,
        visibility: &VisibilityIndex,
    ) -> Result<(), QueryError> {
        // Metadata follows the exact selected cell count.
        if page.start >= self.total as u64 {
            page.skip_unrequested_records(self.total, 1)?;
            return Ok(());
        }
        // Block zero starts at zero. Choosing the last tie skips empty blocks.
        let block = self.before.partition_point(|&n| n as u64 <= page.start) - 1;
        page.skip_unrequested_records(self.before[block], 1)?;
        for cell in cells.skip(block * self.stride) {
            page.check_time()?;
            if !self.range.contains(cell.address) || !visibility.address_visible(cell.address) {
                continue;
            }
            page.add("cell", cell_source(page.workbook, self.sheet, cell), cell)?;
            if page.count >= page.start {
                let remaining = self.total - page.count as usize;
                if remaining == 0 || page.skip_unrequested_records(remaining, 1)? != 0 {
                    break;
                }
            }
        }
        Ok(())
    }
}

/// Read ranges repeatedly from an immutable workbook, reusing cell order,
/// visibility lookups, extension ownership, and the last filtered range index.
pub struct RangeReader<'a> {
    workbook: &'a Workbook,
    cache: ReadCache<'a>,
    extension_index: ExtensionIndex,
    include_charts: bool,
}

impl<'a> RangeReader<'a> {
    /// Start a reader without checking any sheet's cell order yet.
    pub fn new(workbook: &'a Workbook) -> Self {
        Self::new_with_options(workbook, ExtractOptions::default())
    }

    /// Bind read continuations to the chart option used to extract the workbook.
    pub fn new_with_options(workbook: &'a Workbook, options: ExtractOptions) -> Self {
        Self {
            workbook,
            cache: ReadCache::default(),
            extension_index: ExtensionIndex::default(),
            include_charts: options.include_charts,
        }
    }

    /// Match `request.sheet` against exact sheet names or stable IDs.
    pub fn read(
        &mut self,
        request: &ReadRequest,
        limits: &Limits,
    ) -> Result<QueryResponse, QueryError> {
        self.read_selected(request, limits, SheetSelector::NameOrId(&request.sheet))
    }

    /// Match `request.sheet` only against stable IDs.
    pub fn read_by_sheet_id(
        &mut self,
        request: &ReadRequest,
        limits: &Limits,
    ) -> Result<QueryResponse, QueryError> {
        self.read_selected(request, limits, SheetSelector::Id(&request.sheet))
    }

    fn read_selected(
        &mut self,
        request: &ReadRequest,
        limits: &Limits,
        selector: SheetSelector<'_>,
    ) -> Result<QueryResponse, QueryError> {
        read_selected(
            self.workbook,
            ReadBinding {
                request,
                include_charts: self.include_charts.then_some(true),
            },
            limits,
            selector,
            Some(&mut self.cache),
            None,
            ExtensionRecords::Cached(&mut self.extension_index),
        )
    }
}

pub(crate) fn read_range_snapshot(
    workbook: &Workbook,
    request: &ReadRequest,
    limits: &Limits,
    selector: SheetSelector<'_>,
    omitted: &BTreeMap<u32, u64>,
    repeated_rows: &BTreeMap<usize, Vec<u64>>,
) -> Result<QueryResponse, QueryError> {
    read_selected(
        workbook,
        request.into(),
        limits,
        selector,
        None,
        Some(omitted),
        ExtensionRecords::Range(repeated_rows),
    )
}

#[derive(Serialize)]
struct ReadBinding<'a> {
    #[serde(flatten)]
    request: &'a ReadRequest,
    #[serde(skip_serializing_if = "Option::is_none")]
    include_charts: Option<bool>,
}

impl<'a> From<&'a ReadRequest> for ReadBinding<'a> {
    fn from(request: &'a ReadRequest) -> Self {
        Self {
            request,
            include_charts: None,
        }
    }
}

fn read_selected<'a>(
    workbook: &'a Workbook,
    binding: ReadBinding<'_>,
    limits: &Limits,
    selector: SheetSelector<'_>,
    cache: Option<&mut ReadCache<'a>>,
    omitted: Option<&BTreeMap<u32, u64>>,
    extension_records: ExtensionRecords<'_>,
) -> Result<QueryResponse, QueryError> {
    let request = binding.request;
    let (cache, index) = match cache {
        Some(cache) => (Some(&mut cache.sheets), Some(&mut cache.selection)),
        None => (None, None),
    };
    let selected = selector.resolve(workbook);
    // OOXML cells always have explicit rows, so only metadata can change item offsets.
    let default_hidden_rows = !request.options.include_hidden
        && !request.cells_only
        && selected
            .as_ref()
            .is_ok_and(|sheet| sheet.rows_hidden_by_default);
    let mut page = Page::new(
        workbook,
        "read",
        &request.options,
        &binding,
        limits,
        Some(selector),
        default_hidden_rows,
    )?;
    let sheet = selected?;
    if !sheet_visible(sheet, &request.options) {
        return Err(QueryError::new(
            "hidden_sheet_excluded",
            "selected sheet is hidden; remove --exclude-hidden to retrieve it",
        ));
    }
    let uncached_cells;
    let uncached_visibility;
    let (cells, visibility) = match cache {
        Some(cache) if !request.options.include_hidden => {
            cache.ordered_with_visibility(sheet, || page.check_time())?
        }
        cache => {
            uncached_visibility =
                VisibilityIndex::new(sheet, request.options.include_hidden, || page.check_time())?;
            let cells = match cache {
                Some(cache) => cache.ordered(sheet),
                None => {
                    uncached_cells = OrderedCells::new(&sheet.cells);
                    &uncached_cells
                }
            };
            (cells, &uncached_visibility)
        }
    };
    page.check_time()?;
    let rows = request.range.start().row()..=request.range.end().row();
    let selected_cells = cells.iter(Some(rows));
    let (count, upper) = selected_cells.size_hint();
    if request.range.width() == MAX_COLUMNS
        && !visibility.has_hidden_coordinates()
        && upper == Some(count)
    {
        let prefix = page.skip_unrequested_records(count, 1)?;
        let mut remaining = count - prefix;
        for cell in selected_cells.skip(prefix) {
            page.add("cell", cell_source(workbook, sheet, cell), cell)?;
            remaining -= 1;
            if page.skip_unrequested_records(remaining, 1)? != 0 {
                break;
            }
        }
    } else if let Some(index) = index.as_deref().and_then(Option::as_ref)
        && index.matches(sheet, request)
    {
        index.add_page(&mut page, selected_cells, visibility)?;
    } else {
        let mut pending = index.as_ref().map(|_| ReadIndex::new(sheet, request));
        for (offset, cell) in selected_cells.enumerate() {
            page.check_time()?;
            if let Some(index) = &mut pending
                && offset % index.stride == 0
            {
                index.before.push(page.count as usize);
            }
            if request.range.contains(cell.address) && visibility.address_visible(cell.address) {
                page.add("cell", cell_source(workbook, sheet, cell), cell)?;
            }
        }
        if let (Some(slot), Some(mut pending)) = (index, pending) {
            pending.total = page.count as usize;
            *slot = Some(pending);
        }
    }
    if request.cells_only {
        page.read_scope = Some(ReadScope {
            cells_only: true,
            sheet_id: sheet.id.clone(),
            range: request.range,
            sheet_visibility: sheet.visibility,
            date_system: workbook.date_system,
            metadata_operation: "read without --cells-only, or inspect".into(),
        });
    } else {
        add_workbook_metadata(&mut page, Some(sheet), extension_records)?;
        let omitted_cells = omitted
            .and_then(|counts| counts.get(&sheet.order))
            .copied()
            .unwrap_or_default();
        add_sheet_metadata(
            &mut page,
            sheet,
            Some(request.range),
            visibility,
            omitted_cells,
        )?;
    }
    page.finish()
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cell, find_request, workbook};
    use super::*;

    #[test]
    fn find_memo_retains_more_hits_with_the_previous_reference_budget() {
        assert!(
            MAX_CACHED_FIND_HITS * size_of::<(&Cell, MatchFields)>()
                <= 8_192 * size_of::<(&Cell, ([&str; 3], usize))>()
        );
        let mut workbook = workbook();
        let capacity = 32_768;
        let cells = &mut workbook.sheets[0].cells;
        *cells = (1..=capacity)
            .map(|row| cell(&format!("A{row}"), "approved"))
            .collect();
        cells.push(cell("A32769", "approve"));

        let mut request = find_request("approved");
        request.options.page_size = 1;
        let limits = Limits::default();
        let mut pager = FindPager::new(&workbook);
        let response = pager.find(&request, &limits).unwrap();
        assert_eq!(response.total_items, capacity as u64);
        assert_eq!(pager.hits.as_ref().unwrap().count, capacity);
        request.query = "approve".into();
        let too_many = pager.find(&request, &limits).unwrap();
        assert_eq!(too_many.total_items, capacity as u64 + 1);
        assert!(pager.hits.is_none());
    }
}
