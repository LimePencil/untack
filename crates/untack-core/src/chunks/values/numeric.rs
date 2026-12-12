//! Optional evidence for the context projection. Never substitute a formatted
//! value for a stored number or recalculate a formula.
use super::{CacheFreshness, NumberFormat, Span, ValueKind};
use crate::{address::CellRange, model::FormulaKind};
use std::fmt::Write;

impl Span<'_> {
    fn visible_number(&self) -> bool {
        matches!(self.value_kind, ValueKind::Number)
            && self.saved_number.is_none()
            && self.fragment.is_none()
            && !self.row_hidden
            && !self.column_hidden
            && !self.context
    }

    pub(in crate::chunks) fn write_cache_status(cells: &[Self], out: &mut String) {
        let mut unknown = false;
        let mut verified = false;
        for cache in cells.iter().filter_map(|c| c.formula_cache) {
            match cache.freshness {
                CacheFreshness::Unknown => unknown = true,
                CacheFreshness::IndependentlyVerified => verified = true,
            }
        }
        if unknown {
            out.push_str(if verified {
                " [mixed cache freshness]"
            } else {
                " [cache freshness unknown]"
            });
        }
    }

    pub(in crate::chunks) fn write_numeric_evidence(cells: &[Self], text: &str, out: &mut String) {
        let mut hints = Hints::default();
        let mut remaining = text.len().clamp(1024, 4096);
        for cell in cells.iter().filter(|c| c.visible_number()) {
            if let Some(format) = cell.number_format.filter(|f| f.applied) {
                let raw = &text[cell.text_bytes[0]..cell.text_bytes[1]];
                if let Some((group, value)) = hints.format(format, raw)
                    && !append(group, &mut remaining, cell, &value)
                {
                    hints.omitted = true;
                    break;
                }
            }
            if let Some(value) = cell.sum_hint(cells)
                && !append(&mut hints.sums, &mut remaining, cell, &value)
            {
                hints.omitted = true;
                break;
            }
        }
        hints.write(out);
    }

    // Only a stored, simple, same-sheet range. No expression expansion, string
    // constants, links, names or generated formulas in the context projection.
    fn sum(&self) -> Option<(&str, CellRange)> {
        let formula = self.formula?;
        if !matches!(formula.kind, FormulaKind::Normal | FormulaKind::Shared)
            || formula.text.len() > 48
        {
            return None;
        }
        let text = formula.text.strip_prefix('=').unwrap_or(&formula.text);
        let args = text.get(4..)?.strip_suffix(')')?;
        if !text.get(..4)?.eq_ignore_ascii_case("SUM(") || !args.contains(':') {
            return None;
        }
        let range: CellRange = args.parse().ok()?;
        (!range.contains(self.address) && (2..=64).contains(&range.cell_count()))
            .then_some((text, range))
    }

    // Chunk spans are ordered by row then column. If even one reference is
    // absent, hidden or split, omit the entire hint. Only flag overlap when
    // both the nested SUM and its inputs are in the outer range.
    fn sum_hint(&self, cells: &[Self]) -> Option<String> {
        let (expression, range) = self.sum()?;
        let mut overlap = None;
        for row in range.start().row()..=range.end().row() {
            for column in range.start().column()..=range.end().column() {
                let index = cells
                    .binary_search_by_key(&(row, column), |c| (c.address.row(), c.address.column()))
                    .ok()?;
                let cell = &cells[index];
                if !cell.visible_number() {
                    return None;
                }
                if overlap.is_none()
                    && cell
                        .sum()
                        .is_some_and(|(_, inner)| range.contains_range(inner))
                {
                    overlap = Some(cell.address);
                }
            }
        }
        let mut hint = expression.to_owned();
        if let Some(at) = overlap {
            write!(hint, " [includes {at} and its inputs]").unwrap();
        }
        Some(hint)
    }
}

#[derive(Default)]
struct Hints {
    displays: String,
    units: String,
    symbols: String,
    scales: String,
    sums: String,
    omitted: bool,
}

impl Hints {
    fn format(&mut self, format: NumberFormat<'_>, raw: &str) -> Option<(&mut String, String)> {
        let code = match (format.code, format.id) {
            (Some(code), _) if code.len() <= 192 => code,
            (None, Some(9)) => "0%",
            (None, Some(10)) => "0.00%",
            _ => return None,
        };
        if let Some(places) = percent_places(code) {
            return Some((&mut self.displays, percent(raw, places)?));
        }
        if let Some(unit) = literal_unit(code) {
            return Some((&mut self.units, unit.to_owned()));
        }
        if let Some(symbol) = currency_symbol(code) {
            return Some((&mut self.symbols, symbol.to_owned()));
        }
        // A trailing comma changes the scale. Never attach its suffix directly
        // to the unscaled value, even when the format also names a currency.
        let scale = match code {
            "#," | "0," => "/1000",
            "#,," | "0,," => "/1000000",
            "#,\"천원\"" | "0,\"천원\"" => "/1000(천원)",
            "#,,\"백만원\"" | "0,,\"백만원\"" => "/1000000(백만원)",
            _ => return None,
        };
        Some((&mut self.scales, scale.to_owned()))
    }

    fn write(self, out: &mut String) {
        for (label, values) in [
            ("display", self.displays),
            ("unit", self.units),
            ("currency symbol", self.symbols),
            ("display scale", self.scales),
            ("saved formula", self.sums),
        ] {
            if !values.is_empty() {
                write!(out, "\n[{label}]{values}").unwrap();
            }
        }
        if self.omitted {
            out.push_str("\n[more numeric hints omitted]");
        }
    }
}

fn append(group: &mut String, remaining: &mut usize, cell: &Span<'_>, value: &str) -> bool {
    let before = group.len();
    write!(group, " {}={value}", cell.address).unwrap();
    if let Some(rest) = remaining.checked_sub(group.len() - before) {
        *remaining = rest;
        true
    } else {
        group.truncate(before);
        false
    }
}

fn percent_places(code: &str) -> Option<u32> {
    if code == "0%" {
        return Some(0);
    }
    let decimals = code.strip_prefix("0.")?.strip_suffix('%')?;
    ((1..=9).contains(&decimals.len()) && decimals.bytes().all(|b| b == b'0'))
        .then_some(decimals.len() as u32)
}

// Round the saved decimal spelling once, half away from zero. Binary floating
// point multiplication can move a decimal tie to the wrong side of a boundary.
fn percent(raw: &str, places: u32) -> Option<String> {
    if raw.len() > 64 {
        return None;
    }
    let negative = raw.starts_with('-');
    let unsigned = raw.strip_prefix(['-', '+']).unwrap_or(raw);
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((base, e)) => (base, i32::from(e.parse::<i16>().ok()?)),
        None => (unsigned, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if !(1..=38).contains(&(whole.len() + fraction.len())) {
        return None;
    }
    let digits = whole
        .bytes()
        .chain(fraction.bytes())
        .try_fold(0u128, |acc, b| {
            b.is_ascii_digit().then(|| acc * 10 + u128::from(b - b'0'))
        })?;
    let shift = exponent + 2 + places as i32 - fraction.len() as i32;
    let scaled = if shift >= 0 {
        digits.checked_mul(10u128.checked_pow(shift as u32)?)?
    } else if shift < -38 {
        0
    } else {
        let divisor = 10u128.pow((-shift) as u32);
        digits / divisor + u128::from(digits % divisor >= divisor / 2)
    };
    let sign = if negative && scaled != 0 { "-" } else { "" };
    let rounding = if scaled != 0 || digits == 0 {
        ""
    } else if negative {
        "(rounded from negative)"
    } else {
        "(rounded from nonzero)"
    };
    if places == 0 {
        return Some(format!("{sign}{scaled}%{rounding}"));
    }
    let divisor = 10u128.pow(places);
    let width = places as usize;
    Some(format!(
        "{sign}{}.{:0width$}%{rounding}",
        scaled / divisor,
        scaled % divisor
    ))
}

fn literal_unit(code: &str) -> Option<&str> {
    let (pattern, unit) = code.strip_suffix('"')?.split_once('"')?;
    (matches!(pattern, "#" | "0" | "#,##0" | "#,###")
        && matches!(
            unit,
            "km" | "m" | "kg" | "kWh" | "kwh" | "일" | "박" | "개" | "원"
        ))
    .then_some(unit)
}

// Keep only an explicitly specified symbol, never infer a currency from
// the locale, number-format ID, title, or the magnitude of the value.
fn currency_symbol(code: &str) -> Option<&str> {
    if let Some(inner) = code
        .strip_prefix("\\(\\ ")
        .and_then(|s| s.strip_suffix("\\ \\)"))
        && let Some(symbol) = inner
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix("\"\\ #,##0"))
    {
        return is_currency(symbol).then_some(symbol);
    }
    let mut sections = code.split(';');
    let first = sections.next()?;
    let head = first.strip_prefix("_-").unwrap_or(first);
    let (symbol, tail) = if let Some(tag) = head.strip_prefix("[$") {
        let (symbol, rest) = tag.split_once('-')?;
        let (locale, tail) = rest.split_once(']')?;
        if locale.is_empty() || !locale.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        (symbol, tail)
    } else if let Some(escaped) = head.strip_prefix('\\') {
        let symbol = escaped.chars().next()?;
        escaped.split_at(symbol.len_utf8())
    } else {
        head.strip_prefix('"')?.split_once('"')?
    };
    if !is_currency(symbol) {
        return None;
    }
    if first.starts_with("_-") {
        let amount = head
            .strip_suffix("#,##0_-")
            .or_else(|| head.strip_suffix("#,##0_ "))?;
        if !matches!(
            tail,
            "* #,##0_-" | "* #,##0_ " | "\\ * #,##0_-" | "\\ * #,##0_ "
        ) {
            return None;
        }
        let end = &head[amount.len() + "#,##0".len()..];
        let rest = code.strip_prefix(first)?.strip_prefix(';')?;
        return (rest == format!("\\-{head};_-{amount}\"-\"{end};_-@{end}")).then_some(symbol);
    }
    if !matches!(
        tail,
        "#,##0" | "#,##0.00" | "\\ #,##0" | "#,##0_)" | "#,##0.00_)"
    ) {
        return None;
    }
    if let Some(positive) = first.strip_suffix("_)") {
        return (code == format!("{first};[Red]\\({positive}\\)")).then_some(symbol);
    }
    sections.next().is_none().then_some(symbol)
}

fn is_currency(symbol: &str) -> bool {
    matches!(symbol, "$" | "₩" | "€" | "¥" | "￥" | "£")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_percent_rounding_keeps_ties_sign_and_exponents() {
        for (raw, places, expected) in [
            ("0.270000", 0, "27%"),
            ("1.2151377758182438E-5", 5, "0.00122%"),
            ("3.5033523881166032E-9", 5, "0.00000%(rounded from nonzero)"),
            ("0.01005", 2, "1.01%"),
            ("-1.005e-2", 2, "-1.01%"),
            ("-.005", 0, "-1%"),
            ("-0.0", 1, "0.0%"),
            ("-0.00000001", 2, "0.00%(rounded from negative)"),
            ("+2.345", 1, "234.5%"),
            ("9.9995e-1", 2, "100.00%"),
            ("1e-300", 2, "0.00%(rounded from nonzero)"),
        ] {
            assert_eq!(percent(raw, places).as_deref(), Some(expected), "{raw}");
        }
        for raw in [
            "", ".", "NaN", "1e", "3e999999", "1e300", "1.0.2", "--1", "1%", "1,000", "１２",
        ] {
            assert!(percent(raw, 2).is_none(), "{raw}");
        }
    }

    #[test]
    fn only_unambiguous_formats_supply_evidence() {
        for code in ["0%", "0.0%", "0.00%", "0.00000%"] {
            assert!(percent_places(code).is_some());
        }
        for code in [
            "0\\%",
            "0\"%\"",
            "0%%",
            "0.%",
            "[Red]0%",
            "0%;0",
            "0.0000000000%",
        ] {
            assert!(percent_places(code).is_none(), "{code}");
        }
        assert_eq!(literal_unit("#,##0\"km\""), Some("km"));
        assert_eq!(literal_unit("#,\"천원\""), None);
        assert_eq!(literal_unit("d\"일\""), None);
        assert_eq!(currency_symbol("[$$-409]#,##0"), Some("$"));
        assert_eq!(currency_symbol("[$¥-411]#,##0"), Some("¥"));
        assert_eq!(currency_symbol("\"₩\"#,##0"), Some("₩"));
        assert_eq!(
            currency_symbol("_-\"₩\"* #,##0_-;\\-\"₩\"* #,##0_-;_-\"₩\"* \"-\"_-;_-@_-"),
            Some("₩")
        );
        for code in [
            "[$-409]#,##0",
            "[$€-2]#,##0;0",
            "\"$\"#,##0;\"₩\"#,##0",
            "[$USD-409]#,##0",
            "#,##0",
            "0\"[unit]\"",
        ] {
            assert!(currency_symbol(code).is_none(), "{code}");
        }
    }
}
