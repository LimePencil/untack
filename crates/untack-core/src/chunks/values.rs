mod numeric;

use super::{Fragment, Hidden, is_false};
use crate::{
    address::CellAddress,
    date_display::{cell_date_or_time, number_format_applied},
    model::{CacheFreshness, Cell, CellValue, Formula, NumberFormatOrigin, RawValue, Workbook},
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
    #[serde(skip)]
    applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'a str>,
}

impl NumberFormat<'_> {
    fn is_percent(self) -> bool {
        if !self.applied {
            return false;
        }
        match self.code {
            None => matches!(self.id, Some(9 | 10)),
            Some("0%") => true,
            Some(code) => code
                .strip_prefix("0.")
                .and_then(|s| s.strip_suffix('%'))
                .is_some_and(|places| !places.is_empty() && places.bytes().all(|b| b == b'0')),
        }
    }
}

#[derive(Serialize)]
pub(super) struct Span<'a> {
    pub(super) address: CellAddress,
    #[serde(skip)]
    formula: Option<&'a Formula>,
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

impl Span<'_> {
    pub(super) fn is_fragment(&self) -> bool {
        self.fragment.is_some()
    }

    pub(super) fn can_link_merge(&self, text: &str) -> bool {
        !self.row_hidden
            && !self.column_hidden
            && !self.context
            && (self.is_literal_number()
                || self.literal(text).is_some_and(|s| !s.trim().is_empty()))
    }

    pub(super) fn is_literal_number(&self) -> bool {
        matches!(self.value_kind, ValueKind::Number)
            && self.formula_cache.is_none()
            && self.saved_number.is_none()
            && self.fragment.is_none()
            && !self.row_hidden
            && !self.column_hidden
    }

    pub(super) fn mixed_numeric_pair(run: &[Self]) -> bool {
        run.len() == 2
            && run.iter().any(Self::is_literal_number)
            && run.iter().any(|c| {
                c.formula_cache.is_some()
                    && matches!(c.value_kind, ValueKind::Number)
                    && !c.is_fragment()
                    && !c.row_hidden
                    && !c.column_hidden
            })
    }

    fn literal<'a>(&self, text: &'a str) -> Option<&'a str> {
        (self.value_kind.is_string() && self.fragment.is_none() && self.formula_cache.is_none())
            .then(|| &text[self.text_bytes[0]..self.text_bytes[1]])
    }

    /// In positional checklists and runs of quantities, a one-column
    /// shift can silently select the wrong option or period.
    pub(super) fn needs_addresses(run: &[Self], text: &str) -> bool {
        // A long series of numbers has few landmarks for counting columns.
        if run.len() >= 8
            && run.windows(6).any(|series| {
                series
                    .iter()
                    .all(|c| matches!(c.value_kind, ValueKind::Number) && c.saved_number.is_none())
            })
        {
            return true;
        }
        let mut quantities = 0;
        for value in run.iter().filter_map(|cell| cell.literal(text)) {
            let v = value.trim();
            if matches!(
                v,
                "○" | "●"
                    | "◎"
                    | "◯"
                    | "☐"
                    | "☑"
                    | "☒"
                    | "✓"
                    | "✔"
                    | "√"
                    | "×"
                    | "★"
                    | "☆"
            ) {
                return true;
            }
            if v.starts_with(|c: char| c.is_ascii_digit()) && v.ends_with(char::is_alphabetic) {
                quantities += 1;
                if quantities >= 3 {
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn write_context(&self, out: &mut String, text: &str) {
        use std::fmt::Write;
        let value = &text[self.text_bytes[0]..self.text_bytes[1]];
        if self.row_hidden || self.column_hidden {
            out.push_str("[hidden]");
        }
        if self.context {
            out.push_str("[repeated]");
        }
        if self.formula_cache.is_some() {
            out.push_str("[formula cache]");
        }
        super::context::write_fragment(out, &self.fragment);
        match self.value_kind {
            // Leave ordinary words compact. Quote fragments, delimiters,
            // marker-like strings, and text that might be read as a scalar.
            ValueKind::String
                if self.fragment.is_none()
                    && value.starts_with(char::is_alphabetic)
                    && !value.ends_with(' ')
                    && !value.eq_ignore_ascii_case("true")
                    && !value.eq_ignore_ascii_case("false")
                    && !value.eq_ignore_ascii_case("null")
                    && value.chars().all(|ch| ch.is_alphanumeric() || ch == ' ') =>
            {
                out.push_str(value)
            }
            ValueKind::String => write!(out, "{value:?}").unwrap(),
            ValueKind::Error => write!(out, "[error]{value:?}").unwrap(),
            ValueKind::Unsupported => write!(out, "[unsupported]{value:?}").unwrap(),
            ValueKind::Untyped => write!(out, "[untyped]{value:?}").unwrap(),
            ValueKind::Number if self.saved_number.is_some() => {
                write!(out, "[date/time]{value}").unwrap()
            }
            ValueKind::Number if self.number_format.is_some_and(NumberFormat::is_percent) => {
                write!(out, "[percent fraction]{value}").unwrap()
            }
            ValueKind::Date => write!(out, "[date]{value:?}").unwrap(),
            _ => out.push_str(value),
        }
    }
}

pub(super) struct SavedValue<'a> {
    pub(super) index: usize,
    pub(super) address: CellAddress,
    formula: Option<&'a Formula>,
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
            formula: self.formula,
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

    pub(super) fn new(
        index: usize,
        cell: &'a Cell,
        hidden: Hidden,
        workbook: &Workbook,
    ) -> Option<Self> {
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
            index,
            address: cell.address,
            formula: cell.formula.as_deref(),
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
                saved.number_format = number_format(cell, workbook);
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

fn number_format<'a>(cell: &'a Cell, workbook: &Workbook) -> Option<NumberFormat<'a>> {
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
    Some(NumberFormat {
        id,
        code,
        applied: number_format_applied(style, workbook),
    })
}
