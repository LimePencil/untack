use super::{
    Page, QueryError, QueryOptions, QueryResponse, SheetSelector, VisibilityIndex, anchor_selected,
    ordered_sheets, sheet_source, sheet_visible,
};
use crate::{limits::Limits, model::Workbook};
use serde::Serialize;

#[derive(Serialize)]
struct LinksRequest<'a> {
    options: &'a QueryOptions,
    sheet: Option<&'a str>,
    query: Option<&'a str>,
}

/// Page through saved hyperlink records in workbook sheet order and record order.
/// An optional query matches a case-sensitive substring of the saved target,
/// location, display, or tooltip before text windowing.
pub fn links(
    workbook: &Workbook,
    options: &QueryOptions,
    selector: Option<SheetSelector<'_>>,
    query: Option<&str>,
    limits: &Limits,
) -> Result<QueryResponse, QueryError> {
    if let Some(query) = query {
        if query.is_empty() {
            return Err(QueryError::new("empty_query", "query must not be empty"));
        }
        if query.len() as u64 > limits.max_string_bytes {
            return Err(QueryError::new(
                "invalid_limit",
                "query exceeds the configured string byte limit",
            ));
        }
    }
    let request = LinksRequest {
        options,
        sheet: selector.map(|selector| match selector {
            SheetSelector::NameOrId(value) | SheetSelector::Id(value) => value,
        }),
        query,
    };
    let mut page = Page::new(
        workbook, "links", options, &request, limits, selector, false,
    )?;
    let selected = selector
        .map(|selector| selector.resolve(workbook))
        .transpose()?;
    if selected.is_some_and(|sheet| !sheet_visible(sheet, options)) {
        return Err(QueryError::new(
            "hidden_sheet_excluded",
            "selected sheet is hidden. Remove --exclude-hidden to retrieve it",
        ));
    }
    for sheet in ordered_sheets(workbook).into_iter().filter(|sheet| {
        !sheet.hyperlinks.is_empty()
            && selected.is_none_or(|selected| selected.id == sheet.id)
            && sheet_visible(sheet, options)
    }) {
        let visibility = VisibilityIndex::new(sheet, options.include_hidden, || page.check_time())?;
        for link in &sheet.hyperlinks {
            page.check_time()?;
            let source_range = Some(link.range);
            if anchor_selected(source_range, None, &visibility)
                && query.is_none_or(|query| {
                    [&link.target, &link.location, &link.display, &link.tooltip]
                        .into_iter()
                        .flatten()
                        .any(|text| text.contains(query))
                })
            {
                page.add(
                    "hyperlink",
                    sheet_source(workbook, sheet, source_range),
                    link,
                )?;
            }
        }
    }
    page.finish()
}
