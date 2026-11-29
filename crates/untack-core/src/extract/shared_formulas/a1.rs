//! Lexical A1 translation. Strings, names and qualifiers are never rewritten.
//! This does not evaluate formulas or validate their function/operator grammar.

use crate::address::{CellAddress, MAX_COLUMNS, MAX_ROWS};
use crate::limits::Limits;
use crate::package::PackageError;
use std::ops::Range;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Word,
    Quoted,
    External,
    Literal,
    Colon,
    Bang,
    Open,
    Other,
}

struct Token {
    span: Range<usize>,
    kind: Kind,
    qualifier: bool,
}

#[derive(Clone, Copy)]
struct Axis {
    value: u32,
    absolute: bool,
}

struct Reference {
    span: Range<usize>,
    column: Option<Axis>,
    row: Option<Axis>,
    lowercase: bool,
}

pub(super) struct Template {
    references: Vec<Reference>,
}

fn column(text: &str) -> Option<Axis> {
    let absolute = text.starts_with('$');
    let text = text.strip_prefix('$').unwrap_or(text);
    if text.is_empty() || text.len() > 3 || !text.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let value = text.bytes().fold(0_u32, |n, b| {
        n * 26 + u32::from(b.to_ascii_uppercase() - b'A' + 1)
    });
    (value <= MAX_COLUMNS).then_some(Axis { value, absolute })
}

fn row(text: &str) -> Option<Axis> {
    let absolute = text.starts_with('$');
    let text = text.strip_prefix('$').unwrap_or(text);
    if text.is_empty() || text.starts_with('0') || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value = text.parse().ok()?;
    (value <= MAX_ROWS).then_some(Axis { value, absolute })
}

fn cell(text: &str) -> Option<(Axis, Axis)> {
    let start = usize::from(text.starts_with('$'));
    let end = start
        + text[start..]
            .bytes()
            .take_while(u8::is_ascii_alphabetic)
            .count();
    Some((column(&text[..end])?, row(&text[end..])?))
}

fn word(ch: char) -> bool {
    ch.is_ascii_alphanumeric()
        || matches!(ch, '_' | '.' | '\\' | '$' | '?')
        || (!ch.is_ascii() && !ch.is_whitespace())
}

fn quoted_end(text: &str, start: usize, quote: u8) -> Option<usize> {
    let mut index = start + 1;
    while index < text.len() {
        if text.as_bytes()[index] == quote {
            index += 1;
            if text.as_bytes().get(index) != Some(&quote) {
                return Some(index);
            }
        }
        index += 1;
    }
    None
}

impl Template {
    /// `None` means the syntax cannot be translated without guessing. Work is
    /// linear in the stored master text; references are compiled once per group.
    pub(super) fn compile(
        text: &str,
        mut checkpoint: impl FnMut() -> Result<(), PackageError>,
    ) -> Result<Option<Self>, PackageError> {
        let mut tokens = Vec::<Token>::new();
        let mut index = 0;
        while index < text.len() {
            checkpoint()?;
            let ch = text[index..].chars().next().unwrap();
            if ch.is_whitespace() {
                index += ch.len_utf8();
                continue;
            }
            let start = index;
            let kind = match ch {
                '"' | '\'' => {
                    let Some(end) = quoted_end(text, index, ch as u8) else {
                        return Ok(None);
                    };
                    index = end;
                    if ch == '"' {
                        Kind::Literal
                    } else {
                        Kind::Quoted
                    }
                }
                '[' => {
                    // Only numbered external-workbook qualifiers are recognized.
                    // Structured references have separate copy semantics.
                    index += 1;
                    let digits = index;
                    while text.as_bytes().get(index).is_some_and(u8::is_ascii_digit) {
                        index += 1;
                    }
                    if index == digits || text.as_bytes().get(index) != Some(&b']') {
                        return Ok(None);
                    }
                    index += 1;
                    while let Some(ch) = text[index..].chars().next().filter(|ch| word(*ch)) {
                        index += ch.len_utf8();
                    }
                    Kind::External
                }
                '#' => {
                    let error = [
                        "#GETTING_DATA",
                        "#DIV/0!",
                        "#VALUE!",
                        "#REF!",
                        "#NAME?",
                        "#NUM!",
                        "#NULL!",
                        "#N/A",
                        "#SPILL!",
                        "#CALC!",
                        "#FIELD!",
                        "#BLOCKED!",
                        "#CONNECT!",
                        "#UNKNOWN!",
                    ]
                    .into_iter()
                    .find(|error| text[index..].starts_with(error));
                    if let Some(error) = error {
                        index += error.len();
                        if text[index..].chars().next().is_some_and(word) {
                            return Ok(None);
                        }
                        Kind::Literal
                    } else if tokens.last().is_some_and(|token| {
                        token.kind == Kind::Word || &text[token.span.clone()] == ")"
                    }) {
                        index += 1;
                        Kind::Other // Dynamic-array spill suffix.
                    } else {
                        return Ok(None);
                    }
                }
                ch if word(ch) => {
                    index += ch.len_utf8();
                    while let Some(ch) = text[index..].chars().next().filter(|ch| word(*ch)) {
                        index += ch.len_utf8();
                    }
                    Kind::Word
                }
                ':' | '!' | '(' | ')' | '+' | '-' | '*' | '/' | '^' | '&' | '=' | '<' | '>'
                | '%' | ',' | ';' | '{' | '}' | '@' => {
                    index += 1;
                    match ch {
                        ':' => Kind::Colon,
                        '!' => Kind::Bang,
                        '(' => Kind::Open,
                        _ => Kind::Other,
                    }
                }
                _ => return Ok(None),
            };
            tokens.push(Token {
                span: start..index,
                kind,
                qualifier: false,
            });
        }
        // A qualifier can itself look like a cell address (A1!B2) or a 3-D
        // range (A1:B2!C3). Mark it before considering reference operands.
        for index in 0..tokens.len() {
            checkpoint()?;
            if tokens[index].kind != Kind::Bang {
                continue;
            }
            if index == 0
                || !matches!(
                    tokens[index - 1].kind,
                    Kind::Word | Kind::Quoted | Kind::External
                )
            {
                return Ok(None);
            }
            tokens[index - 1].qualifier = true;
            if index >= 3
                && tokens[index - 2].kind == Kind::Colon
                && (index < 4 || tokens[index - 4].kind != Kind::Bang)
            {
                if !matches!(
                    tokens[index - 3].kind,
                    Kind::Word | Kind::Quoted | Kind::External
                ) {
                    return Ok(None);
                }
                tokens[index - 3].qualifier = true;
            }
        }
        // Whole-axis ranges can qualify either endpoint. Classify the pair
        // together, avoiding isolated names/constants and 3-D sheet ranges.
        let mut axes = vec![0_u8; tokens.len()];
        let mut range_edges = vec![0_u8; tokens.len()];
        for index in 1..tokens.len() {
            checkpoint()?;
            if tokens[index].kind != Kind::Colon || tokens[index - 1].qualifier {
                continue;
            }
            let left = index - 1;
            let mut right = index + 1;
            if tokens.get(right).is_some_and(|token| token.qualifier) {
                while tokens
                    .get(right)
                    .is_some_and(|token| token.qualifier || token.kind == Kind::Colon)
                {
                    right += 1;
                }
                if tokens
                    .get(right)
                    .is_none_or(|token| token.kind != Kind::Bang)
                {
                    return Ok(None);
                }
                right += 1;
            }
            let Some(other) = tokens.get(right).filter(|token| token.kind == Kind::Word) else {
                continue;
            };
            if tokens[left].kind != Kind::Word {
                continue;
            }
            range_edges[left] = range_edges[left].saturating_add(1);
            range_edges[right] = range_edges[right].saturating_add(1);
            let a = &text[tokens[left].span.clone()];
            let b = &text[other.span.clone()];
            let axis = if column(a).is_some() && column(b).is_some() {
                1
            } else if row(a).is_some() && row(b).is_some() {
                2
            } else {
                0
            };
            if axis != 0 {
                axes[left] = axis;
                axes[right] = axis;
            }
        }
        // A chained colon can mix names, full axes and cell ranges. Do not
        // assign an isolated name a column/row meaning from just one neighbor.
        if axes
            .iter()
            .zip(&range_edges)
            .any(|(&axis, &edges)| axis != 0 && edges > 1)
        {
            return Ok(None);
        }
        let mut references = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            checkpoint()?;
            if token.qualifier {
                continue;
            }
            if matches!(token.kind, Kind::Quoted | Kind::External) {
                return Ok(None);
            }
            if token.kind != Kind::Word {
                continue;
            }
            let value = &text[token.span.clone()];
            let parsed = cell(value);
            if tokens
                .get(index + 1)
                .is_some_and(|next| next.kind == Kind::Open)
            {
                // LOG10 is both an A1-looking token and a function name. Other
                // reference-shaped tokens before '(' are left unresolved.
                if parsed.is_some() && !value.eq_ignore_ascii_case("LOG10") {
                    return Ok(None);
                }
                continue;
            }
            let (col, row) = if let Some((col, row)) = parsed {
                (Some(col), Some(row))
            } else {
                // Whole-column/row operands require a compatible endpoint;
                // isolated A or 1 is a name or constant, never a reference.
                if let Some(col) = column(value).filter(|_| axes[index] == 1) {
                    (Some(col), None)
                } else if let Some(row) = row(value).filter(|_| axes[index] == 2) {
                    (None, Some(row))
                } else {
                    if value.contains('$') {
                        return Ok(None);
                    }
                    continue;
                }
            };
            references.push(Reference {
                span: token.span.clone(),
                column: col,
                row,
                lowercase: value
                    .bytes()
                    .filter(u8::is_ascii_alphabetic)
                    .all(|b| b.is_ascii_lowercase()),
            });
        }
        Ok(Some(Self { references }))
    }

    pub(super) fn translate(
        &self,
        text: &str,
        origin: CellAddress,
        target: CellAddress,
        max_bytes: u64,
        mut checkpoint: impl FnMut() -> Result<(), PackageError>,
    ) -> Result<Option<String>, PackageError> {
        let mut output = String::new();
        let mut cursor = 0;
        let mut push = |value: &str| -> Result<(), PackageError> {
            Limits::check(
                "individual string bytes",
                output.len().saturating_add(value.len()) as u64,
                max_bytes,
            )?;
            output.push_str(value);
            Ok(())
        };
        for reference in &self.references {
            checkpoint()?;
            push(&text[cursor..reference.span.start])?;
            let shifted = |axis: Axis, delta: i64, max: u32| {
                let value = i64::from(axis.value) + if axis.absolute { 0 } else { delta };
                (value >= 1 && value <= i64::from(max)).then_some(value as u32)
            };
            if let Some(col) = reference.column {
                let Some(value) = shifted(
                    col,
                    i64::from(target.column()) - i64::from(origin.column()),
                    MAX_COLUMNS,
                ) else {
                    return Ok(None);
                };
                if col.absolute {
                    push("$")?;
                }
                let address = CellAddress::new(1, value).unwrap().to_string();
                let letters = &address[..address.len() - 1];
                if reference.lowercase {
                    push(&letters.to_ascii_lowercase())?;
                } else {
                    push(letters)?;
                }
            }
            if let Some(row) = reference.row {
                let Some(value) = shifted(
                    row,
                    i64::from(target.row()) - i64::from(origin.row()),
                    MAX_ROWS,
                ) else {
                    return Ok(None);
                };
                if row.absolute {
                    push("$")?;
                }
                push(&value.to_string())?;
            }
            cursor = reference.span.end;
        }
        push(&text[cursor..])?;
        checkpoint()?;
        Ok(Some(output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translate(text: &str, from: &str, to: &str) -> Option<String> {
        Template::compile(text, || Ok(()))
            .unwrap()?
            .translate(
                text,
                from.parse().unwrap(),
                to.parse().unwrap(),
                100_000,
                || Ok(()),
            )
            .unwrap()
    }

    #[test]
    fn mixed_axes_ranges_and_constants_translate_from_the_actual_origin() {
        for (source, expected) in [
            ("SUM(A1,$A1,A$1,$A$1,A1:B2)", "SUM(C4,$A4,C$1,$A$1,C4:D5)"),
            ("SUM(A:C,$A:C,1:3,$1:3)", "SUM(C:E,$A:E,4:6,$1:6)"),
            (
                "a1+1+1E10+1e-3+1.25+TRUE+name_A1+A1.name",
                "c4+1+1E10+1e-3+1.25+TRUE+name_A1+A1.name",
            ),
            ("LOG10(A1)+log10(B2)", "LOG10(C4)+log10(D5)"),
            ("@A1+A1#", "@C4+C4#"),
            (
                "IF(A1=\"A1\",\"say \"\"B2\"\"\",#N/A)",
                "IF(C4=\"A1\",\"say \"\"B2\"\"\",#N/A)",
            ),
            ("{1,2;3,4}+A1", "{1,2;3,4}+C4"),
        ] {
            assert_eq!(
                translate(source, "D5", "F8").as_deref(),
                Some(expected),
                "{source}"
            );
        }
        assert_eq!(
            translate("C4+$C4+C$4+$C$4", "F8", "D5").as_deref(),
            Some("A1+$C1+A$4+$C$4")
        );
    }

    #[test]
    fn names_and_sheet_qualifiers_are_not_reference_operands() {
        for (source, expected) in [
            ("A1!B2", "A1!D5"),
            ("A1:B2!C3", "A1:B2!E6"),
            (
                "'A1''B2'!C3+'Sheet 1:Sheet 3'!A1",
                "'A1''B2'!E6+'Sheet 1:Sheet 3'!C4",
            ),
            (
                "[1]A1!B2+'[2]Book Sheet'!$B2",
                "[1]A1!D5+'[2]Book Sheet'!$B5",
            ),
            (
                "Sheet1!name_A1+local_name+名前A1",
                "Sheet1!name_A1+local_name+名前A1",
            ),
            ("SUM(Sheet1!A:C,Sheet1!1:3)", "SUM(Sheet1!C:E,Sheet1!4:6)"),
            (
                "SUM(Sheet1!A:Sheet1!C,Sheet1!1:Sheet1!3)",
                "SUM(Sheet1!C:Sheet1!E,Sheet1!4:Sheet1!6)",
            ),
            ("Sheet1!A1:Sheet1!B2", "Sheet1!C4:Sheet1!D5"),
        ] {
            assert_eq!(
                translate(source, "D5", "F8").as_deref(),
                Some(expected),
                "{source}"
            );
        }
    }

    #[test]
    fn unsupported_or_out_of_grid_translation_is_atomic() {
        for source in [
            "A1+Table1[Column]",
            "A1+[@Column]",
            "A1+\"unterminated",
            "A1+'unterminated",
            "A1+'not a qualifier'",
            "A1+$bad",
            "A1+!B2",
            "#REF!A1",
            "A1(B2)",
            "A:A:A1",
            "A1:A:A",
            "A:B:C",
        ] {
            assert!(translate(source, "D5", "F8").is_none(), "{source}");
        }
        for source in ["A1", "A:A", "1:1"] {
            assert!(translate(source, "B2", "A1").is_none(), "{source}");
        }
        assert!(translate("XFD1048576", "A1", "B2").is_none());
        assert_eq!(
            translate("$XFD$1048576", "A1", "B2").as_deref(),
            Some("$XFD$1048576")
        );
    }

    #[test]
    fn compilation_and_expansion_obey_work_and_string_limits() {
        assert!(
            Template::compile("A1", || Err(PackageError::MalformedPackage("stop".into()))).is_err()
        );
        let template = Template::compile("A9", || Ok(())).unwrap().unwrap();
        let from = "A1".parse().unwrap();
        let to = "A2".parse().unwrap();
        assert_eq!(
            template
                .translate("A9", from, to, 3, || Ok(()))
                .unwrap()
                .as_deref(),
            Some("A10")
        );
        assert!(template.translate("A9", from, to, 2, || Ok(())).is_err());
        assert!(
            template
                .translate("A9", from, to, 3, || Err(PackageError::MalformedPackage(
                    "stop".into()
                )))
                .is_err()
        );
    }
}
