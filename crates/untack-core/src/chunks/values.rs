use super::{Fragment, Hidden, is_false};
use crate::{
    address::CellAddress,
    date_display::cell_date_or_time,
    model::{CacheFreshness, Cell, CellValue, NumberFormatOrigin, RawValue, Workbook},
};
use serde::Serialize;
use std::{borrow::Cow, ops::Range};

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum ValueKind {
    String,
    Number,
    Boolean,
    Date,
    Error,
    Unsupported,
    Untyped,
    Empty,
    Missing,
}

impl ValueKind {
    fn is_string(&self) -> bool {
        matches!(self, Self::String)
    }
}

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum CacheState {
    Missing,
    Empty,
    Text,
}

#[derive(Serialize, Clone, Copy)]
struct FormulaCache {
    state: CacheState,
    freshness: CacheFreshness,
}

#[derive(Serialize, Clone, Copy)]
struct NumberFormat<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'a str>,
}

#[derive(Serialize)]
pub(super) struct Span<'a> {
    address: CellAddress,
    text_bytes: [usize; 2],
    #[serde(skip_serializing_if = "is_false")]
    row_hidden: bool,
    #[serde(skip_serializing_if = "is_false")]
    column_hidden: bool,
    #[serde(skip_serializing_if = "ValueKind::is_string")]
    value_kind: ValueKind,
    #[serde(skip_serializing_if = "is_false")]
    context: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    formula_cache: Option<FormulaCache>,
    #[serde(skip_serializing_if = "Option::is_none")]
    number_format: Option<NumberFormat<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    saved_number: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fragment: Option<Fragment>,
}

pub(super) struct SavedValue<'a> {
    pub(super) address: CellAddress,
    hidden: Hidden,
    pub(super) text: Cow<'a, str>,
    kind: ValueKind,
    formula_cache: Option<FormulaCache>,
    number_format: Option<NumberFormat<'a>>,
    saved_number: Option<&'a str>,
}

impl<'a> SavedValue<'a> {
    pub(super) fn is_label(&self, max_bytes: usize) -> bool {
        self.kind.is_string()
            && self.formula_cache.is_none()
            && self.text.len() <= max_bytes
            && !self.text.contains(['\t', '\n', '\r'])
            && !self.text.trim().is_empty()
    }

    pub(super) fn span(&self, start: usize, window: Range<usize>, context: bool) -> Span<'a> {
        Span {
            address: self.address,
            text_bytes: [start, start + window.len()],
            row_hidden: self.hidden.row,
            column_hidden: self.hidden.column,
            value_kind: self.kind,
            context,
            formula_cache: self.formula_cache,
            number_format: self.number_format,
            saved_number: self.saved_number,
            fragment: Fragment::new(window, self.text.len()),
        }
    }

    pub(super) fn new(cell: &'a Cell, hidden: Hidden, workbook: &Workbook) -> Option<Self> {
        let (value, raw, formula_cache) = match &cell.formula {
            Some(formula) => {
                let state = match formula.cache.raw {
                    RawValue::Missing => CacheState::Missing,
                    RawValue::Empty => CacheState::Empty,
                    RawValue::Text(_) => CacheState::Text,
                };
                (
                    formula.cache.value.as_ref(),
                    &formula.cache.raw,
                    Some(FormulaCache {
                        state,
                        freshness: formula.cache.freshness,
                    }),
                )
            }
            None => (cell.stored.value.as_ref(), &cell.stored.raw_value, None),
        };
        let mut saved = Self {
            address: cell.address,
            hidden,
            text: Cow::Borrowed(""),
            kind: ValueKind::String,
            formula_cache,
            number_format: None,
            saved_number: None,
        };
        if formula_cache.is_some() && *raw == RawValue::Missing {
            saved.kind = ValueKind::Missing;
            saved.text = "[missing saved result]".into();
            return Some(saved);
        }

        let raw = raw.as_text().filter(|text| !text.is_empty());
        let stored_text = cell
            .stored
            .source_text
            .as_deref()
            .filter(|text| formula_cache.is_none() && !text.is_empty());
        let (kind, text): (_, Cow<'_, str>) = match value {
            Some(CellValue::Number(number)) => {
                saved.number_format = number_format(cell);
                const MAX_SAVED_NUMBER_METADATA_BYTES: usize = 512;
                let normalized = raw
                    .filter(|serial| serial.len() <= MAX_SAVED_NUMBER_METADATA_BYTES)
                    .zip(cell.style.as_ref())
                    .and_then(|(serial, style)| {
                        cell_date_or_time(*number, style, workbook).map(|display| (serial, display))
                    });
                let text = if let Some((serial, display)) = normalized {
                    saved.saved_number = Some(serial);
                    display.into()
                } else {
                    raw.map_or_else(|| number.to_string().into(), Cow::Borrowed)
                };
                (ValueKind::Number, text)
            }
            Some(CellValue::Boolean(value)) => (
                ValueKind::Boolean,
                if *value { "true" } else { "false" }.into(),
            ),
            Some(CellValue::Error(text)) => (ValueKind::Error, Cow::Borrowed(text)),
            Some(CellValue::Date(text)) => (ValueKind::Date, Cow::Borrowed(text)),
            Some(CellValue::String(text)) => (ValueKind::String, Cow::Borrowed(text)),
            Some(CellValue::Unsupported { raw: source, .. }) => (
                ValueKind::Unsupported,
                source
                    .as_deref()
                    .filter(|text| !text.is_empty())
                    .or(raw)
                    .or(stored_text)
                    .unwrap_or("[unsupported saved value]")
                    .into(),
            ),
            Some(CellValue::Blank) => (ValueKind::Empty, "".into()),
            None => (ValueKind::Untyped, raw.or(stored_text).unwrap_or("").into()),
        };
        (saved.kind, saved.text) = if text.is_empty() {
            match kind {
                ValueKind::Error => (kind, "[empty error]".into()),
                ValueKind::Date => (kind, "[empty date]".into()),
                _ if formula_cache.is_some() => (ValueKind::Empty, "[empty saved result]".into()),
                ValueKind::String => (ValueKind::Empty, "[empty string]".into()),
                _ => return None,
            }
        } else {
            (kind, text)
        };
        Some(saved)
    }
}

fn number_format(cell: &Cell) -> Option<NumberFormat<'_>> {
    let style = cell.style.as_ref()?;
    let (id, code, origin) = if let Some(effective) = &style.effective_number_format {
        (
            Some(effective.number_format_id),
            effective.number_format_code.as_deref(),
            effective.number_format_origin,
        )
    } else if style.apply_number_format != Some(false) {
        (
            style.number_format_id,
            style.number_format_code.as_deref(),
            style.number_format_origin,
        )
    } else {
        return None;
    };
    if id.is_none_or(|id| id == 0) && (code.is_none() || origin == NumberFormatOrigin::BuiltIn) {
        return None;
    }
    Some(NumberFormat { id, code })
}
