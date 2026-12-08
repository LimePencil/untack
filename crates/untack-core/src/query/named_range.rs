use super::{QueryError, SheetSelector};
use crate::{
    address::CellRange,
    model::{DetectedFormat, NameScope, SheetVisibility, Workbook},
};
use std::borrow::Cow;

/// Resolve a saved OOXML defined name to one absolute range on the selected sheet.
pub fn resolve_defined_name_range<'a>(
    workbook: &'a Workbook,
    selector: SheetSelector<'_>,
    name: &str,
    include_hidden: bool,
) -> Result<(&'a str, CellRange), QueryError> {
    if workbook.format != DetectedFormat::OoxmlSpreadsheet {
        return Err(QueryError::new(
            "unsupported_defined_name",
            "--defined-name requires a saved OOXML defined name",
        ));
    }
    let sheet = selector.resolve(workbook)?;
    if !include_hidden && sheet.visibility != SheetVisibility::Visible {
        return Err(QueryError::new(
            "hidden_sheet_excluded",
            "selected sheet is hidden; remove --exclude-hidden to retrieve it",
        ));
    }

    let mut definition = None;
    let mut ambiguous = false;
    for candidate in workbook
        .defined_names
        .iter()
        .filter(|candidate| candidate.name == name)
    {
        match &candidate.scope {
            NameScope::Sheet { sheet_id } if *sheet_id != sheet.id => continue,
            NameScope::Unresolved { .. } => {
                return Err(QueryError::new(
                    "unresolved_defined_name_scope",
                    format!("defined name {name:?} has unresolved sheet scope"),
                ));
            }
            _ => {}
        }
        ambiguous |= definition.replace(candidate.definition.as_str()).is_some();
    }
    if ambiguous {
        return Err(QueryError::new(
            "ambiguous_defined_name",
            format!("multiple definitions of {name:?} apply to the selected sheet"),
        ));
    }
    let definition = definition.ok_or_else(|| {
        QueryError::new(
            "unknown_defined_name",
            format!("no defined name {name:?} applies to the selected sheet"),
        )
    })?;
    let decoded = crate::xstring::decoded_if_complete(definition);
    let expression = decoded.as_deref().unwrap_or(definition);
    let (target, range) = parse_reference(expression).ok_or_else(|| {
        QueryError::new(
            "unsupported_defined_name",
            format!(
                "defined name {name:?} must contain one sheet-qualified absolute A1 cell or range"
            ),
        )
    })?;
    if target != sheet.name {
        return Err(QueryError::new(
            "defined_name_sheet_mismatch",
            format!(
                "defined name {name:?} targets {target:?}; the selected sheet is {:?}",
                sheet.name
            ),
        ));
    }
    if workbook
        .sheets
        .iter()
        .filter(|candidate| candidate.name == sheet.name)
        .nth(1)
        .is_some()
    {
        return Err(QueryError::new(
            "ambiguous_defined_name_target",
            format!("defined name {name:?} targets a sheet name that occurs more than once"),
        ));
    }
    Ok((&sheet.id, range))
}

fn parse_reference(definition: &str) -> Option<(Cow<'_, str>, CellRange)> {
    let (qualifier, range) = definition.rsplit_once('!')?;
    if !range.split(':').all(absolute_cell) {
        return None;
    }
    Some((sheet_name(qualifier)?, range.parse().ok()?))
}

fn absolute_cell(cell: &str) -> bool {
    let Some((column, row)) = cell.strip_prefix('$').and_then(|cell| cell.split_once('$')) else {
        return false;
    };
    !column.is_empty()
        && column.bytes().all(|byte| byte.is_ascii_alphabetic())
        && matches!(row.as_bytes().first(), Some(b'1'..=b'9'))
        && row.bytes().all(|byte| byte.is_ascii_digit())
}

fn sheet_name(qualifier: &str) -> Option<Cow<'_, str>> {
    if qualifier.is_empty()
        || qualifier.contains(|ch: char| {
            !matches!(ch, '\t' | '\n' | '\r' | ' '..='\u{fffd}' | '\u{10000}'..)
                || matches!(ch, '[' | ']' | ':' | '/' | '\\' | '?' | '*')
        })
    {
        return None;
    }
    let Some(quoted) = qualifier.strip_prefix('\'') else {
        return (!qualifier.contains(|ch: char| {
            ch.is_control()
                || matches!(
                    ch,
                    ' ' | '\'' | '!' | '^' | '+' | '-' | '&' | '=' | '<' | '>' | '%' | ','
                )
        }))
        .then_some(Cow::Borrowed(qualifier));
    };
    let mut rest = quoted.strip_suffix('\'')?;
    if rest.is_empty() || rest.starts_with('\'') || rest.ends_with('\'') {
        return None;
    }
    let mut name = String::with_capacity(rest.len());
    while let Some((part, suffix)) = rest.split_once('\'') {
        rest = suffix.strip_prefix('\'')?;
        name.push_str(part);
        name.push('\'');
    }
    name.push_str(rest);
    Some(Cow::Owned(name))
}
