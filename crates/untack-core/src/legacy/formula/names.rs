//! Canonical legacy NAME and inert DDE spelling, separate from token decoding.

use super::MAX_EXPRESSION_BYTES;
use crate::address::CellAddress;
use std::collections::BTreeSet;

pub(super) fn valid_name(name: &str) -> bool {
    if name.len() > MAX_EXPRESSION_BYTES {
        return false;
    }
    // XLNameUnicodeString forbids Boolean literals and cell-reference names.
    // Preserve the actual dialect grid: On2 is a genuine BIFF8 NAME (column
    // ON is outside its grid), but would be a Cell8 cell reference.
    if name.eq_ignore_ascii_case("TRUE")
        || name.eq_ignore_ascii_case("FALSE")
        || reference_name(name, false)
    {
        return false;
    }
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|ch| ch.is_alphabetic() || matches!(ch, '_' | '\\'))
        && chars.all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '.' | '\\'))
}

fn reference_name(name: &str, cell8: bool) -> bool {
    let (max_row, max_column) = if cell8 {
        (1_048_576, 16_384)
    } else {
        (65_536, 256)
    };
    if name
        .parse::<CellAddress>()
        .is_ok_and(|address| address.row() <= max_row && address.column() <= max_column)
    {
        return true;
    }
    let bytes = name.as_bytes();
    let Some(first) = bytes.first().map(u8::to_ascii_uppercase) else {
        return false;
    };
    let (second, first_max, second_max) = match first {
        b'R' => (b'C', max_row, max_column),
        b'C' => (b'R', max_column, max_row),
        _ => return false,
    };
    let Some(at) = bytes
        .iter()
        .position(|byte| byte.to_ascii_uppercase() == second)
    else {
        return false;
    };
    let number = |bytes: &[u8], max: u32| {
        !bytes.is_empty()
            && bytes[0] != b'0'
            && bytes.iter().all(u8::is_ascii_digit)
            && std::str::from_utf8(bytes)
                .ok()
                .and_then(|s| s.parse::<u32>().ok())
                .is_some_and(|n| n != 0 && n <= max)
    };
    number(&bytes[1..at], first_max) && number(&bytes[at + 1..], second_max)
}

/// Scope is encoded in the name-index entry, not in PtgName itself. Preserve
/// sheet qualification even for same-sheet use so the result remains unambiguous
/// when a name definition or a formula is inspected outside its original sheet.
pub(in crate::legacy) fn name_reference(name: &str, sheet: Option<&str>) -> Option<String> {
    if !valid_name(name) {
        return None;
    }
    match sheet {
        Some(sheet) if !sheet.is_empty() && sheet.len() <= MAX_EXPRESSION_BYTES => {
            let expression = format!("'{}'!{name}", sheet.replace('\'', "''"));
            (expression.len() <= MAX_EXPRESSION_BYTES).then_some(expression)
        }
        Some(_) => None,
        None => Some(name.into()),
    }
}

pub(in crate::legacy) fn name_case_key(name: &str) -> String {
    name.to_lowercase().to_uppercase()
}

pub(in crate::legacy) fn workbook_name_reference(
    name: &str,
    local_name_keys: &BTreeSet<String>,
) -> Option<String> {
    // MS-OE376 2.1.895 explicitly assigns workbook index zero to the current
    // workbook. Use that canonical formula prefix only when an unqualified
    // name could select a different sheet-local NAME. This does not invent the
    // source workbook's filename or claim original authored spelling.
    if local_name_keys.contains(&name_case_key(name)) {
        name_reference(name, None).map(|name| format!("[0]!{name}"))
    } else {
        name_reference(name, None)
    }
}

pub(super) fn valid_name_reference(name: &str, cell8: bool) -> bool {
    let valid = |name: &str| valid_name(name) && (!cell8 || !reference_name(name, true));
    if let Some(name) = name.strip_prefix("[0]!") {
        return valid(name);
    }
    if valid(name) {
        return true;
    }
    if name.len() > MAX_EXPRESSION_BYTES || !name.starts_with('\'') {
        return false;
    }
    let mut chars = name[1..].char_indices().peekable();
    let mut sheet_length = 0;
    while let Some((offset, ch)) = chars.next() {
        if ch != '\'' {
            sheet_length += 1;
        } else if chars.peek().is_some_and(|(_, next)| *next == '\'') {
            chars.next();
            sheet_length += 1;
        } else {
            return sheet_length != 0 && name[offset + 2..].strip_prefix('!').is_some_and(valid);
        }
    }
    false
}

/// Canonical inert DDE formula identity. All three original components are
/// quoted, so item punctuation cannot become formula operators. This is a
/// derived spelling, never a request to connect to the named service.
pub(in crate::legacy) fn dde_reference(server: &str, topic: &str, item: &str) -> Option<String> {
    if [server, topic, item].iter().any(|part| {
        part.is_empty() || part.encode_utf16().count() > 255 || part.chars().any(char::is_control)
    }) {
        return None;
    }
    let expression = format!(
        "'{}'|'{}'!'{}'",
        server.replace('\'', "''"),
        topic.replace('\'', "''"),
        item.replace('\'', "''")
    );
    (expression.len() <= MAX_EXPRESSION_BYTES).then_some(expression)
}

pub(super) fn valid_dde_reference(reference: &str) -> bool {
    fn quoted(input: &str) -> Option<&str> {
        let input = input.strip_prefix('\'')?;
        let mut chars = input.char_indices().peekable();
        let mut count = 0usize;
        while let Some((at, ch)) = chars.next() {
            if ch == '\'' {
                if chars.peek().is_some_and(|(_, next)| *next == '\'') {
                    chars.next();
                    count += 1;
                } else {
                    return (count != 0 && count <= 255).then(|| &input[at + 1..]);
                }
            } else if ch.is_control() {
                return None;
            } else {
                count += ch.len_utf16();
            }
        }
        None
    }
    quoted(reference)
        .and_then(|tail| tail.strip_prefix('|'))
        .and_then(quoted)
        .and_then(|tail| tail.strip_prefix('!'))
        .and_then(quoted)
        .is_some_and(str::is_empty)
}
