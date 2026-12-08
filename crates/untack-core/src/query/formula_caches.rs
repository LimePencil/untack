use super::{
    OrderedCells, Page, QueryError, QueryOptions, QueryResponse, SheetSelector, VisibilityIndex,
    ordered_sheets, sheet_source, sheet_visible,
};
use crate::{
    address::{CellAddress, CellRange},
    limits::Limits,
    model::{CachedResult, CellValue, Sheet, Workbook},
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

/// Page through saved formula caches on one immutable workbook.
pub struct FormulaCachePager<'a> {
    workbook: &'a Workbook,
    memo: Option<FormulaCacheHits<'a>>,
}

impl<'a> FormulaCachePager<'a> {
    /// Start a pager without scanning any cells.
    pub fn new(workbook: &'a Workbook) -> Self {
        Self {
            workbook,
            memo: None,
        }
    }

    /// Return the same page as [`formula_caches`] and reuse a bounded list of hits.
    pub fn page(
        &mut self,
        options: &QueryOptions,
        selector: Option<SheetSelector<'_>>,
        state: Option<FormulaCacheState>,
        limits: &Limits,
    ) -> Result<QueryResponse, QueryError> {
        formula_cache_page(
            self.workbook,
            options,
            selector,
            state,
            limits,
            Some(&mut self.memo),
        )
    }
}

struct FormulaCacheHits<'a> {
    request_hash: String,
    hits: Vec<FormulaCacheHit<'a>>,
}

// At most 512 KiB of hits on 64-bit targets.
const MAX_CACHED_FORMULAS: usize = 16_384;

struct FormulaCacheHit<'a> {
    sheet: &'a Sheet,
    address: CellAddress,
    data: FormulaCache<'a>,
}

impl FormulaCacheHit<'_> {
    fn add_to(&self, page: &mut Page<'_>) -> Result<(), QueryError> {
        page.add(
            "formula_cache",
            sheet_source(
                page.workbook,
                self.sheet,
                Some(CellRange::single(self.address)),
            ),
            &self.data,
        )
    }
}

/// Return saved formula caches in workbook sheet, row, and column order.
pub fn formula_caches(
    workbook: &Workbook,
    options: &QueryOptions,
    selector: Option<SheetSelector<'_>>,
    state: Option<FormulaCacheState>,
    limits: &Limits,
) -> Result<QueryResponse, QueryError> {
    formula_cache_page(workbook, options, selector, state, limits, None)
}

fn formula_cache_page<'a>(
    workbook: &'a Workbook,
    options: &QueryOptions,
    selector: Option<SheetSelector<'_>>,
    state: Option<FormulaCacheState>,
    limits: &Limits,
    memo: Option<&mut Option<FormulaCacheHits<'a>>>,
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
    if let Some(memo) = memo.as_deref().and_then(Option::as_ref)
        && memo.request_hash == page.request_hash
    {
        let prefix = page.skip_unrequested_records(memo.hits.len(), 1)?;
        let mut remaining = &memo.hits[prefix..];
        while let Some((hit, suffix)) = remaining.split_first() {
            hit.add_to(&mut page)?;
            remaining = &suffix[page.skip_unrequested_records(suffix.len(), 1)?..];
        }
        return page.finish();
    }

    let mut pending = memo.is_some().then(Vec::new);
    for sheet in ordered_sheets(workbook).into_iter().filter(|sheet| {
        selected.is_none_or(|selected| selected.id == sheet.id) && sheet_visible(sheet, options)
    }) {
        let visibility = VisibilityIndex::new(sheet, options.include_hidden, || page.check_time())?;
        let cells = OrderedCells::new(&sheet.cells);
        if matches!(cells, OrderedCells::Reordered(_)) {
            pending = None;
        }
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
                let hit = FormulaCacheHit {
                    sheet,
                    address: cell.address,
                    data: FormulaCache {
                        state: cache_state,
                        cache,
                    },
                };
                hit.add_to(&mut page)?;
                if let Some(hits) = &mut pending {
                    if hits.len() == MAX_CACHED_FORMULAS {
                        pending = None;
                    } else {
                        hits.push(hit);
                    }
                }
            }
        }
    }
    let pending = pending.map(|hits| FormulaCacheHits {
        request_hash: page.request_hash.clone(),
        hits,
    });
    let response = page.finish()?;
    if let Some(memo) = memo {
        *memo = pending.filter(|_| response.continuation.is_some());
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        extract::extract_bytes,
        model::{ColumnMetadata, RowMetadata},
        query::bounded_json,
    };

    fn workbook() -> Workbook {
        extract_bytes(
            include_bytes!("../../../../fixtures/synthetic/cell-semantics.cell").to_vec(),
            &Limits::default(),
        )
        .unwrap()
    }

    #[test]
    fn memo_retains_bounded_ordered_hits_and_falls_back_after_overflow_or_reordering() {
        assert!(MAX_CACHED_FORMULAS * size_of::<FormulaCacheHit<'_>>() <= 512 * 1024);
        let mut workbook = workbook();
        let sheet = &mut workbook.sheets[0];
        let template = sheet
            .cells
            .iter()
            .find(|cell| cell.formula.is_some())
            .unwrap()
            .clone();
        sheet.cells = (1..=MAX_CACHED_FORMULAS + 1)
            .map(|row| {
                let mut cell = template.clone();
                cell.address = CellAddress::new(row as u32, 1).unwrap();
                cell
            })
            .collect();
        let limits = Limits::default();
        let selector = Some(SheetSelector::Id("sheet:1"));
        let options = QueryOptions {
            page_size: 1,
            ..QueryOptions::default()
        };
        let mut pager = FormulaCachePager::new(&workbook);
        let first = pager.page(&options, selector, None, &limits).unwrap();
        assert_eq!(first.total_items, MAX_CACHED_FORMULAS as u64 + 1);
        assert!(pager.memo.is_none());
        let continued = QueryOptions {
            continuation: first.continuation,
            ..options.clone()
        };
        let next = pager.page(&continued, selector, None, &limits).unwrap();
        assert_eq!(next.items[0].source.range.unwrap().to_string(), "A2");
        assert_eq!(next.start_index, 1);
        assert!(pager.memo.is_none());
        drop(pager);

        workbook.sheets[0].cells.pop();
        let mut pager = FormulaCachePager::new(&workbook);
        let page = pager.page(&options, selector, None, &limits).unwrap();
        assert_eq!(page.total_items, MAX_CACHED_FORMULAS as u64);
        assert_eq!(pager.memo.as_ref().unwrap().hits.len(), MAX_CACHED_FORMULAS);
        drop(pager);

        workbook.sheets[0].cells.truncate(3);
        workbook.sheets[0].cells.swap(0, 2);
        let mut pager = FormulaCachePager::new(&workbook);
        let page = pager.page(&options, selector, None, &limits).unwrap();
        assert_eq!(page.total_items, 3);
        assert_eq!(page.items[0].source.range.unwrap().to_string(), "A1");
        assert!(pager.memo.is_none());
    }

    #[test]
    fn memo_replays_visible_caches_after_exact_byte_trimming_and_rejected_requests() {
        let mut workbook = workbook();
        workbook.sheets[0].rows.push(RowMetadata {
            row: 2,
            hidden: true,
            ..RowMetadata::default()
        });
        workbook.sheets[0].columns.push(ColumnMetadata {
            first: 4,
            last: 4,
            hidden: true,
            ..ColumnMetadata::default()
        });
        let limits = Limits::default();
        let selector = Some(SheetSelector::Id("sheet:1"));
        let state = Some(FormulaCacheState::Value);
        let mut options = QueryOptions {
            include_hidden: false,
            ..QueryOptions::default()
        };
        let complete = formula_caches(&workbook, &options, selector, state, &limits).unwrap();
        assert_eq!(complete.total_items, 3);
        options.max_output_bytes = bounded_json(&complete, limits.max_output_bytes)
            .unwrap()
            .len() as u64
            - 1;
        let mut pager = FormulaCachePager::new(&workbook);
        let first = pager.page(&options, selector, state, &limits).unwrap();
        assert!(first.items.len() < complete.items.len());
        options.continuation = first.continuation;

        let error = pager
            .page(&options, selector, Some(FormulaCacheState::Empty), &limits)
            .unwrap_err();
        assert_eq!(error.code, "changed_request");
        let error = pager
            .page(
                &options,
                Some(SheetSelector::NameOrId("sheet:1")),
                state,
                &limits,
            )
            .unwrap_err();
        assert_eq!(error.code, "changed_request");
        let expired = Limits {
            max_processing_millis: 0,
            ..limits.clone()
        };
        let error = pager.page(&options, selector, state, &expired).unwrap_err();
        assert_eq!(error.code, "processing_limit");

        let mut recovered = first.items;
        while options.continuation.is_some() {
            let next = pager.page(&options, selector, state, &limits).unwrap();
            let reference = formula_caches(&workbook, &options, selector, state, &limits).unwrap();
            assert_eq!(next.total_items, complete.total_items);
            assert_eq!(next.start_index, recovered.len() as u64);
            assert!(!next.items.is_empty());
            assert_eq!(
                bounded_json(&next, options.max_output_bytes).unwrap(),
                bounded_json(&reference, options.max_output_bytes).unwrap()
            );
            recovered.extend(next.items);
            options.continuation = next.continuation;
        }
        let addresses: Vec<_> = recovered
            .iter()
            .map(|item| item.source.range.unwrap().to_string())
            .collect();
        assert_eq!(addresses, ["C1", "B3", "C3"]);

        let missing = pager
            .page(
                &options,
                selector,
                Some(FormulaCacheState::Missing),
                &limits,
            )
            .unwrap();
        assert_eq!(missing.total_items, 1);
        assert_eq!(missing.items[0].source.range.unwrap().to_string(), "B1");
    }
}
