use super::{
    OrderedCells, Page, QueryError, QueryOptions, QueryResponse, SheetSelector, VisibilityIndex,
    cell_source, ordered_sheets, sheet_visible,
};
use crate::{
    limits::Limits,
    model::{CachedResult, CellValue, Workbook},
};
use serde::Serialize;

/// Presence and type of a formula's saved result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FormulaCacheState {
    /// The original cache record has no value.
    Missing,
    /// The original cache is present and empty.
    Empty,
    /// A nonempty cache interpreted as a spreadsheet error.
    Error,
    /// Any other nonempty cache, including values without a typed interpretation.
    Value,
}

#[derive(Serialize)]
struct FormulaCachesRequest<'a> {
    options: &'a QueryOptions,
    sheet: Option<&'a str>,
    state: Option<FormulaCacheState>,
}

#[derive(Serialize)]
struct FormulaCache<'a> {
    state: FormulaCacheState,
    cache: &'a CachedResult,
}

/// Return saved formula caches in workbook sheet, row, and column order.
pub fn formula_caches(
    workbook: &Workbook,
    options: &QueryOptions,
    selector: Option<SheetSelector<'_>>,
    state: Option<FormulaCacheState>,
    limits: &Limits,
) -> Result<QueryResponse, QueryError> {
    let request = FormulaCachesRequest {
        options,
        sheet: selector.map(|selector| match selector {
            SheetSelector::NameOrId(value) | SheetSelector::Id(value) => value,
        }),
        state,
    };
    let mut page = Page::new(
        workbook,
        "formula-caches",
        options,
        &request,
        limits,
        selector,
        false,
    )?;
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
        selected.is_none_or(|selected| selected.id == sheet.id) && sheet_visible(sheet, options)
    }) {
        let visibility = VisibilityIndex::new(sheet, options.include_hidden, || page.check_time())?;
        let cells = OrderedCells::new(&sheet.cells);
        for cell in cells.iter(None) {
            page.check_time()?;
            let Some(formula) = &cell.formula else {
                continue;
            };
            if !visibility.address_visible(cell.address) {
                continue;
            }
            let cache = &formula.cache;
            let cache_state = match cache.raw.as_text() {
                None => FormulaCacheState::Missing,
                Some("") => FormulaCacheState::Empty,
                Some(_) if matches!(cache.value, Some(CellValue::Error(_))) => {
                    FormulaCacheState::Error
                }
                Some(_) => FormulaCacheState::Value,
            };
            if state.is_none_or(|state| state == cache_state) {
                page.add(
                    "formula_cache",
                    cell_source(workbook, sheet, cell),
                    &FormulaCache {
                        state: cache_state,
                        cache,
                    },
                )?;
            }
        }
    }
    page.finish()
}
