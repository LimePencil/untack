//! Supporting workbook identities; external targets are never opened.
//!
//! SUPBOOK and VirtualPath follow MS-XLS 2.4.271 and 2.5.277. Cell8 uses
//! its verified direct UTF-16 string layout, including zero encoding flags.

use super::{
    Budget,
    record::{Record, malformed, read_u16},
    strings,
};
use crate::{
    model::{ExternalPathBase, ExternalVirtualPath},
    package::PackageError,
};

#[derive(Debug)]
pub(super) struct SupportingBook {
    pub self_reference: bool,
    pub addin: bool,
    pub target: Option<String>,
    pub virtual_path: Option<ExternalVirtualPath>,
    pub formula_index: Option<usize>,
    pub sheets: Vec<String>,
    pub encoded_target: Option<String>,
    /// Inert service/topic identity from VirtualPath's ole-link grammar.
    pub dde: Option<(String, String)>,
    pub offset: usize,
}

pub(super) fn parse(
    record: Record<'_>,
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<SupportingBook, PackageError> {
    let b = record.data;
    let count = read_u16(b, 0)? as usize;
    let kind = read_u16(b, 2)?;
    let mut result = SupportingBook {
        self_reference: kind == 0x0401 && b.len() == 4,
        addin: kind == 0x3a01 && b.len() == 4,
        target: None,
        virtual_path: None,
        formula_index: None,
        sheets: Vec::new(),
        encoded_target: None,
        dde: None,
        offset: record.offset,
    };
    if matches!(kind, 0x0401 | 0x3a01) {
        if b.len() != 4 {
            return Err(malformed("trailing bytes in special SUPBOOK"));
        }
        return Ok(result);
    }
    if !(1..=255).contains(&kind) {
        // Preserve an unknown link kind without assuming it is external/local.
        return Ok(result);
    }
    let mut pos = 2;
    let encoded = string(b, &mut pos, cell8, budget)?;
    result.target = decode_path(&encoded);
    result.dde = dde_target(&encoded);
    result.virtual_path = virtual_path(&encoded);
    if let Some(path) = &result.virtual_path {
        budget.text(&path.relative_path)?;
    }
    if result.dde.is_some() && (count != 0 || pos != b.len()) {
        return Err(malformed("invalid DDE/OLE SUPBOOK field count"));
    }
    if let Some(target) = &result.target {
        budget.text(target)?;
    }
    // Installation-relative identities retain their base without inventing
    // an installation directory. Their sheet list uses the ordinary layout.
    if result.target.is_some() || result.virtual_path.is_some() || encoded == " " {
        // ctab describes a referenced workbook, not sheets extracted from this
        // file. Its u16 count, actual bytes, time and decoded-text budgets bound
        // this sparse metadata independently of the host's max_sheets limit.
        if count > b.len().saturating_sub(pos) / 3 {
            return Err(malformed("truncated SUPBOOK sheet names"));
        }
        for _ in 0..count {
            budget.time()?;
            result.sheets.push(string(b, &mut pos, cell8, budget)?);
        }
        if pos != b.len() {
            return Err(malformed("trailing bytes in SUPBOOK sheet names"));
        }
    }
    result.encoded_target = Some(encoded);
    Ok(result)
}

/// Decode the identity of EXTERNNAME, not the referenced definition or cache.
/// MS-XLS 2.4.105, 2.5.1 AddinUdf, 2.5.106 ExternDocName and
/// 2.5.105/107 DDE items. Only identities are decoded; no link is activated.
pub(super) fn name_reference(
    record: Record<'_>,
    book: &SupportingBook,
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    // No Cell8 witness currently establishes its EXTERNNAME layout.
    if cell8
        || book.self_reference
        || (!book.addin
            && book.target.is_none()
            && book.formula_index.is_none()
            && book.dde.is_none())
    {
        return Ok(None);
    }
    let b = record.data;
    let flags = read_u16(b, 0)?;
    if let Some((server, topic)) = &book.dde {
        // fBuiltIn, fOleLink and fIcon cannot specify a DDE item. In
        // particular, an OLE storage identifier must not become a DDE target.
        if flags & 0x8011 != 0 {
            return Ok(None);
        }
        if b.get(2..6) != Some(&[0, 0, 0, 0]) {
            return Err(malformed("nonzero DDE EXTERNNAME storage/reserved field"));
        }
        let (name, end) = short_string(b, 6, budget)?;
        if flags & 8 != 0 && (name != "StdDocumentName" || end != b.len()) {
            return Err(malformed("invalid ExternDdeLinkNoOper item"));
        }
        // ExternOleDdeLink's optional MOper is a saved external result,
        // retained in the existing raw source diagnostic, never evaluated.
        let reference = super::formula::dde_reference(server, topic, &name);
        if let Some(reference) = &reference {
            budget.text(reference)?;
        }
        return Ok(reference);
    }
    // Only ordinary user-defined names and add-in names have this body.
    if flags != 0 {
        return Ok(None);
    }
    let scope = read_u16(b, 2)?;
    let name_data = b
        .get(6..)
        .ok_or_else(|| malformed("short EXTERNNAME body"))?;
    let length = usize::from(
        *name_data
            .first()
            .ok_or_else(|| malformed("missing EXTERNNAME length"))?,
    );
    let flag = *name_data
        .get(1)
        .ok_or_else(|| malformed("missing EXTERNNAME string flag"))?;
    let end = 2 + length * if flag & 1 != 0 { 2 } else { 1 };
    let name = strings::simple(
        name_data
            .get(..end)
            .ok_or_else(|| malformed("truncated EXTERNNAME"))?,
        false,
        true,
        budget,
    )?;
    let Some(name) = super::formula::name_reference(&name, None) else {
        return Ok(None);
    };
    let tail = &name_data[end..];
    let ancillary = usize::from(read_u16(tail, 0)?);
    if tail.len() != ancillary + 2 {
        return Err(malformed("invalid EXTERNNAME formula/unused byte count"));
    }
    if book.addin {
        // The first four bytes of AddinUdf are reserved, not a scope index.
        return Ok(Some(name));
    }
    if let Some(index) = book.formula_index {
        let reference = if scope == 0 {
            format!("[{index}]!{name}")
        } else {
            let Some(prefix) = sheet_prefix(book, scope - 1, scope - 1, budget)? else {
                return Ok(None);
            };
            format!("{prefix}{name}")
        };
        budget.text(&reference)?;
        return Ok(Some(reference));
    }
    let target = book.target.as_ref().unwrap();
    if scope == 0 {
        // Workbook-scoped names use a workbook prefix, not an empty-sheet
        // bracket prefix. Excel's defined-name link syntax is Book.xls!Name.
        let reference = format!("'{}'!{name}", target.replace('\'', "''"));
        budget.text(&reference)?;
        return Ok(Some(reference));
    }
    let scope = {
        let Some(sheet) = book.sheets.get(usize::from(scope) - 1) else {
            return Ok(None);
        };
        if sheet.is_empty()
            || sheet
                .chars()
                .any(|c| c.is_control() || "[]:*?/\\".contains(c))
        {
            return Ok(None);
        }
        sheet.clone()
    };
    let (directory, file) = target
        .rfind(['\\', '/'])
        .map_or(("", target.as_str()), |p| target.split_at(p + 1));
    let reference = format!(
        "'{}[{}]{}'!{name}",
        directory.replace('\'', "''"),
        file.replace('\'', "''"),
        scope.replace('\'', "''")
    );
    budget.text(&reference)?;
    Ok(Some(reference))
}

/// VirtualPath ole-link = path-string U+0003 path-string. Do not accept a
/// workbook path's leading marker, a third component, or a guessed filename.
pub(super) fn dde_target(encoded: &str) -> Option<(String, String)> {
    let (server, topic) = encoded.split_once('\u{3}')?;
    let valid = |part: &str| {
        !part.is_empty()
            && part.chars().all(|c| {
                matches!(c as u32,
                    0x20..=0x21 | 0x23..=0x29 | 0x2b..=0x2e | 0x30..=0x39 |
                    0x3b | 0x3d | 0x40..=0x5b | 0x5d..=0x7b | 0x7d..=0xffff)
            })
    };
    (valid(server) && valid(topic)).then(|| (server.into(), topic.into()))
}

fn short_string(
    b: &[u8],
    at: usize,
    budget: &mut Budget<'_>,
) -> Result<(String, usize), PackageError> {
    let n = usize::from(
        *b.get(at)
            .ok_or_else(|| malformed("missing DDE item length"))?,
    );
    let flag = *b
        .get(at + 1)
        .ok_or_else(|| malformed("missing DDE item string flag"))?;
    if flag & !1 != 0 {
        return Err(malformed("invalid DDE item string flag"));
    }
    let end = at + 2 + n * if flag & 1 != 0 { 2 } else { 1 };
    let bytes = b
        .get(at..end)
        .ok_or_else(|| malformed("truncated DDE item"))?;
    Ok((strings::simple(bytes, false, true, budget)?, end))
}

fn string(
    b: &[u8],
    pos: &mut usize,
    cell8: bool,
    budget: &mut Budget<'_>,
) -> Result<String, PackageError> {
    let count = read_u16(b, *pos)? as usize;
    let flag = *b
        .get(*pos + 2)
        .ok_or_else(|| malformed("truncated SUPBOOK string flag"))?;
    let end = pos
        .checked_add(3 + count * if cell8 || flag & 1 != 0 { 2 } else { 1 })
        .ok_or_else(|| malformed("SUPBOOK string overflow"))?;
    let bytes = b
        .get(*pos..end)
        .ok_or_else(|| malformed("truncated SUPBOOK string"))?;
    let value = strings::simple(bytes, cell8, false, budget)?;
    *pos = end;
    Ok(value)
}

/// Decode only path forms with a deterministic textual identity. Startup,
/// library and OLE/DDE forms need separate semantics and remain unresolved.
pub(super) fn decode_path(encoded: &str) -> Option<String> {
    let has_marker = encoded.starts_with('\u{1}');
    let input = encoded.strip_prefix('\u{1}').unwrap_or(encoded);
    if input.is_empty() || input == " " || input.contains(['[', ']']) {
        return None;
    }
    let target = if has_marker && input.starts_with('\u{1}') {
        let mut chars = input[1..].chars();
        let drive = chars.next()?;
        let rest = chars.as_str();
        if drive == '@' {
            format!("\\\\{}", path(rest, 3)?)
        } else if drive.is_ascii_alphabetic() {
            format!("{drive}:\\{}", path(rest, 1)?)
        } else {
            return None;
        }
    } else if has_marker && input.starts_with('\u{2}') {
        format!("\\{}", path(&input[1..], 1)?)
    } else if has_marker && input.starts_with("\u{3}\u{3}") {
        // Producer compatibility: as in LibreOffice DecodeUrl, translate
        // each encoded separator, including a leading UNC pair.
        // Keep the same computer/share/file checks as the standard @ form;
        // empty components elsewhere still do not acquire a path identity.
        format!("\\\\{}", path(&input[2..], 3)?)
    } else if has_marker && input.starts_with('\u{5}') {
        let mut chars = input[1..].chars();
        let count = chars.next()? as usize;
        let url = chars.as_str();
        if count > 255
            || url.encode_utf16().count() != count
            || !["http://", "https://", "ftp://"]
                .iter()
                .any(|p| url.starts_with(p))
        {
            return None;
        }
        // Genuine Excel files store literal URL separators, query strings and
        // sometimes backslashes here. Preserve that explicitly counted transfer
        // identity verbatim, rather than applying local path conversion rules.
        let (_, address) = url.split_once("://")?;
        if address.is_empty() || address.starts_with(['/', '\\']) {
            return None;
        }
        url.to_owned()
    } else {
        // Without the leading path marker, a separator may instead mean OLE/DDE.
        if !has_marker && input.contains('\u{3}') {
            return None;
        }
        path(input, 1)?
    };
    if target.is_empty() || target.chars().any(char::is_control) || target.ends_with(['\\', '/']) {
        None
    } else {
        Some(target)
    }
}

/// MS-XLS 2.5.277 startup/alt-startup/library paths. The actual base directory
/// belongs to the external application's environment and is absent from the file.
pub(super) fn virtual_path(encoded: &str) -> Option<ExternalVirtualPath> {
    let mut chars = encoded.strip_prefix('\u{1}')?.chars();
    let base = match chars.next()? {
        '\u{6}' => ExternalPathBase::Startup,
        '\u{7}' => ExternalPathBase::AlternateStartup,
        '\u{8}' => ExternalPathBase::Library,
        _ => return None,
    };
    Some(ExternalVirtualPath {
        base,
        relative_path: path(chars.as_str(), 1)?,
    })
}

/// VirtualPath's relative-path consists of nonempty directory components
/// separated by U+0003. A UNC base additionally needs computer, share and file.
fn path(input: &str, minimum_components: usize) -> Option<String> {
    let mut count = 0usize;
    for component in input.split('\u{3}') {
        if component.is_empty()
            || component
                .chars()
                .any(|c| c.is_control() || "\"*/:<>?\\|[]".contains(c))
        {
            return None;
        }
        count += 1;
    }
    (count >= minimum_components).then(|| input.replace('\u{3}', "\\"))
}

pub(super) fn sheet_prefix(
    book: &SupportingBook,
    first: u16,
    last: u16,
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    if first > last {
        return Ok(None);
    }
    if book.target.is_none() && book.formula_index.is_none() {
        return Ok(None);
    }
    let (Some(first_name), Some(last_name)) = (
        book.sheets.get(first as usize),
        book.sheets.get(last as usize),
    ) else {
        return Ok(None);
    };
    if [first_name, last_name]
        .iter()
        .any(|s| s.is_empty() || s.chars().any(|c| c.is_control() || "[]:*?/\\".contains(c)))
    {
        return Ok(None);
    }
    let sheet = if first == last {
        first_name.clone()
    } else {
        format!("{first_name}:{last_name}")
    };
    qualified_sheet_prefix(book, &sheet, budget).map(Some)
}

/// BIFF8 XTI -1/-1 explicitly marks missing external sheets. Keep the known
/// workbook identity and the broken-sheet marker; -2 workbook scope is distinct.
pub(super) fn missing_sheet_prefix(
    book: &SupportingBook,
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    if book.target.is_none() && book.formula_index.is_none() {
        return Ok(None);
    }
    qualified_sheet_prefix(book, "#REF", budget).map(Some)
}

fn qualified_sheet_prefix(
    book: &SupportingBook,
    sheet: &str,
    budget: &mut Budget<'_>,
) -> Result<String, PackageError> {
    if let Some(index) = book.formula_index {
        let prefix = format!("'[{index}]{}'!", sheet.replace('\'', "''"));
        budget.text(&prefix)?;
        return Ok(prefix);
    }
    let target = book.target.as_ref().unwrap();
    let (directory, file) = target
        .rfind(['\\', '/'])
        .map_or(("", target.as_str()), |p| target.split_at(p + 1));
    let prefix = format!(
        "'{}[{}]{}'!",
        directory.replace('\'', "''"),
        file.replace('\'', "''"),
        sheet.replace('\'', "''")
    );
    budget.text(&prefix)?;
    Ok(prefix)
}

pub(super) fn local_sheet_span_prefix(
    sheets: &[String],
    first: u16,
    last: u16,
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    if first == last {
        return Ok(None);
    }
    let (Some(first), Some(last)) = (sheets.get(first as usize), sheets.get(last as usize)) else {
        return Ok(None);
    };
    if [first, last].iter().any(|name| {
        name.is_empty()
            || name
                .chars()
                .any(|c| c.is_control() || "[]:*?/\\".contains(c))
    }) {
        return Ok(None);
    }
    let prefix = format!(
        "'{}:{}'!",
        first.replace('\'', "''"),
        last.replace('\'', "''")
    );
    budget.text(&prefix)?;
    Ok(Some(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::Limits;
    use std::time::Instant;
    fn unicode(s: &str, cell8: bool) -> Vec<u8> {
        let mut b = (s.encode_utf16().count() as u16).to_le_bytes().to_vec();
        b.push(u8::from(!cell8));
        for c in s.encode_utf16() {
            b.extend(c.to_le_bytes());
        }
        b
    }
    #[test]
    fn missing_external_sheet_prefix_keeps_virtual_identity_and_text_limits() {
        let limits = Limits::default();
        let mut budget = Budget {
            limits: &limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        let mut data = vec![0, 0];
        data.extend(unicode("\u{1}\u{6}Library.xls", false));
        let mut book = parse(
            Record {
                id: 0x1ae,
                offset: 0,
                header_size: 4,
                data: &data,
            },
            false,
            &mut budget,
        )
        .unwrap();
        book.formula_index = Some(3);
        let before = budget.text_bytes;
        let value = missing_sheet_prefix(&book, &mut budget).unwrap().unwrap();
        assert_eq!(value, "'[3]#REF'!");
        assert_eq!(budget.text_bytes - before, value.len() as u64);
        for limited in [
            Limits {
                max_string_bytes: value.len() as u64 - 1,
                ..limits.clone()
            },
            Limits {
                max_decoded_text_bytes: value.len() as u64 - 1,
                ..limits.clone()
            },
        ] {
            let mut budget = Budget {
                limits: &limited,
                started: Instant::now(),
                text_bytes: 0,
                cells: 0,
                metadata_items: 0,
            };
            assert!(matches!(
                missing_sheet_prefix(&book, &mut budget),
                Err(PackageError::Limit(_))
            ));
        }
    }

    #[test]
    fn external_book_and_sheet_names_preserve_quoting_and_dialect() {
        for cell8 in [false, true] {
            let limits = Limits::default();
            let mut budget = Budget {
                limits: &limits,
                started: Instant::now(),
                text_bytes: 0,
                cells: 0,
                metadata_items: 0,
            };
            let mut bytes = 2u16.to_le_bytes().to_vec();
            bytes.extend(unicode("\u{1}자료's.cell", cell8));
            bytes.extend(unicode("첫장", cell8));
            bytes.extend(unicode("마지막", cell8));
            let book = parse(
                Record {
                    id: 0x1ae,
                    offset: 12,
                    header_size: 4,
                    data: &bytes,
                },
                cell8,
                &mut budget,
            )
            .unwrap();
            assert!(!book.self_reference);
            assert_eq!(book.target.as_deref(), Some("자료's.cell"));
            assert_eq!(
                sheet_prefix(&book, 0, 1, &mut budget).unwrap().as_deref(),
                Some("'[자료''s.cell]첫장:마지막'!")
            );
            assert!(sheet_prefix(&book, 0, 2, &mut budget).unwrap().is_none());
            for end in 0..bytes.len() {
                assert!(
                    parse(
                        Record {
                            id: 0x1ae,
                            offset: 0,
                            header_size: 4,
                            data: &bytes[..end]
                        },
                        cell8,
                        &mut budget
                    )
                    .is_err()
                );
            }
        }
    }
    #[test]
    fn installation_relative_sheet_lists_are_bounded_in_both_string_dialects() {
        for cell8 in [false, true] {
            for marker in ['\u{6}', '\u{7}', '\u{8}'] {
                let limits = Limits::default();
                let mut budget = Budget {
                    limits: &limits,
                    started: Instant::now(),
                    text_bytes: 0,
                    cells: 0,
                    metadata_items: 0,
                };
                let encoded = format!("\u{1}{marker}자료\u{3}a.xla");
                let mut bytes = vec![1, 0];
                bytes.extend(unicode(&encoded, cell8));
                bytes.extend(unicode("장", cell8));
                let record = Record {
                    id: 0x1ae,
                    offset: 12,
                    header_size: 4,
                    data: &bytes,
                };
                let mut book = parse(record, cell8, &mut budget).unwrap();
                assert!(book.target.is_none());
                assert_eq!(book.encoded_target.as_deref(), Some(encoded.as_str()));
                assert_eq!(
                    book.virtual_path.as_ref().unwrap().relative_path,
                    "자료\\a.xla"
                );
                // The parser cannot invent a formula index before the collection is bound.
                assert!(sheet_prefix(&book, 0, 0, &mut budget).unwrap().is_none());
                book.formula_index = Some(2);
                assert_eq!(
                    sheet_prefix(&book, 0, 0, &mut budget).unwrap().as_deref(),
                    Some("'[2]장'!")
                );
                assert!(sheet_prefix(&book, 0, 1, &mut budget).unwrap().is_none());
                for end in 0..bytes.len() {
                    assert!(
                        parse(
                            Record {
                                data: &bytes[..end],
                                ..record
                            },
                            cell8,
                            &mut budget
                        )
                        .is_err()
                    );
                }
                let mut trailing = bytes.clone();
                trailing.push(0);
                assert!(
                    parse(
                        Record {
                            data: &trailing,
                            ..record
                        },
                        cell8,
                        &mut budget
                    )
                    .is_err()
                );
                let limited = Limits {
                    max_decoded_text_bytes: encoded.len() as u64,
                    ..Limits::default()
                };
                let mut budget = Budget {
                    limits: &limited,
                    started: Instant::now(),
                    text_bytes: 0,
                    cells: 0,
                    metadata_items: 0,
                };
                assert!(matches!(
                    parse(record, cell8, &mut budget),
                    Err(PackageError::Limit(_))
                ));
            }
        }
    }

    #[test]
    fn leading_separator_network_roots_require_computer_share_and_file() {
        for rest in [
            "server\u{3}share\u{3}book.xls",
            "서버\u{3}공유\u{3}자료's\u{3}book.xls",
        ] {
            assert_eq!(
                decode_path(&format!("\u{1}\u{3}\u{3}{rest}")),
                decode_path(&format!("\u{1}\u{1}@{rest}"))
            );
            assert!(decode_path(&format!("\u{1}\u{3}\u{3}{rest}")).is_some());
        }
        for encoded in [
            "\u{3}\u{3}server\u{3}share\u{3}book.xls", // No encoded-path marker.
            "\u{1}\u{3}server\u{3}share\u{3}book.xls", // Single separator is not UNC.
            "\u{1}\u{3}\u{3}",
            "\u{1}\u{3}\u{3}server\u{3}book.xls",
            "\u{1}\u{3}\u{3}\u{3}server\u{3}share\u{3}book.xls",
            "\u{1}\u{3}\u{3}server\u{3}\u{3}book.xls",
            "\u{1}\u{3}\u{3}server\u{3}share\u{3}",
            "\u{1}\u{3}\u{3}server\u{3}share\u{3}book?.xls",
            "\u{1}folder\u{3}\u{3}book.xls",
        ] {
            assert!(decode_path(encoded).is_none(), "{encoded:?}");
        }
    }

    #[test]
    fn network_root_sheet_lists_keep_text_limits_and_string_dialects() {
        for cell8 in [false, true] {
            let encoded = "\u{1}\u{3}\u{3}server\u{3}share\u{3}資料's.xls";
            let target = "\\\\server\\share\\資料's.xls";
            let mut bytes = vec![1, 0];
            bytes.extend(unicode(encoded, cell8));
            bytes.extend(unicode("帳's", cell8));
            let record = Record {
                id: 0x1ae,
                offset: 12,
                header_size: 4,
                data: &bytes,
            };
            for short in [false, true] {
                let limits = Limits {
                    max_decoded_text_bytes: (encoded.len() + target.len() + "帳's".len()
                        - usize::from(short)) as u64,
                    ..Limits::default()
                };
                let mut budget = Budget {
                    limits: &limits,
                    started: Instant::now(),
                    text_bytes: 0,
                    cells: 0,
                    metadata_items: 0,
                };
                let result = parse(record, cell8, &mut budget);
                if short {
                    assert!(matches!(result, Err(PackageError::Limit(_))));
                } else {
                    let book = result.unwrap();
                    assert_eq!(book.target.as_deref(), Some(target));
                    assert_eq!(book.sheets, ["帳's"]);
                    assert_eq!(book.encoded_target.as_deref(), Some(encoded));
                }
            }
            let limits = Limits::default();
            let mut budget = Budget {
                limits: &limits,
                started: Instant::now(),
                text_bytes: 0,
                cells: 0,
                metadata_items: 0,
            };
            for end in 0..bytes.len() {
                assert!(
                    parse(
                        Record {
                            data: &bytes[..end],
                            ..record
                        },
                        cell8,
                        &mut budget
                    )
                    .is_err()
                );
            }
            let book = parse(record, cell8, &mut budget).unwrap();
            assert_eq!(
                sheet_prefix(&book, 0, 0, &mut budget).unwrap().as_deref(),
                Some("'\\\\server\\share\\[資料''s.xls]帳''s'!")
            );
            let mut trailing = bytes.clone();
            trailing.push(0);
            assert!(
                parse(
                    Record {
                        data: &trailing,
                        ..record
                    },
                    cell8,
                    &mut budget
                )
                .is_err()
            );
        }
    }

    #[test]
    fn virtual_paths_keep_external_identity_without_resolving_environment() {
        assert_eq!(decode_path("\u{1}book.xls").as_deref(), Some("book.xls"));
        assert_eq!(
            decode_path("\u{1}\u{1}Cfolder\u{3}book.xls").as_deref(),
            Some("C:\\folder\\book.xls")
        );
        assert_eq!(
            decode_path("\u{1}\u{1}@server\u{3}share\u{3}book.xls").as_deref(),
            Some("\\\\server\\share\\book.xls")
        );
        assert_eq!(
            decode_path("\u{1}\u{2}folder\u{3}book.xls").as_deref(),
            Some("\\folder\\book.xls")
        );
        let url = "https://example.invalid/book.xls";
        assert_eq!(
            decode_path(&format!("\u{1}\u{5}{}{url}", char::from(url.len() as u8))).as_deref(),
            Some(url)
        );
        for path in [
            "",
            " ",
            "\0",
            "app\u{3}topic",
            "\u{1}\u{6}book.xls",
            "\u{1}\u{7}book.xls",
            "\u{1}\u{8}book.xls",
            "\u{1}\u{5}\0http://x",
            "[book.xls]sheet",
        ] {
            assert!(decode_path(path).is_none(), "{path:?}");
        }
    }

    #[test]
    fn malformed_virtual_paths_do_not_acquire_external_identities() {
        for encoded in [
            "\u{1}\u{1}@server\u{3}book.xls", // UNC lacks share + file.
            "\u{1}\u{1}@\u{3}share\u{3}book.xls",
            "\u{1}folder\u{3}\u{3}book.xls",
            "\u{1}\u{1}C\u{3}book.xls",
            "\u{1}\u{2}folder\u{3}",
            "\u{1}book|name.xls",
            "\u{1}book:name.xls",
            "\u{1}book/name.xls",
            "\u{1}book\\name.xls",
            "\u{1}book?.xls",
        ] {
            assert!(decode_path(encoded).is_none(), "{encoded:?}");
        }
        assert_eq!(
            decode_path("\u{1}folder\u{3}a+b;=é.xls").as_deref(),
            Some("folder\\a+b;=é.xls")
        );
        for url in [
            "http://example.invalid/book.xls",
            "https://example.invalid/book.xls?filename=book.xls&value=1",
            "ftp://example.invalid/Folder\\book.xls",
        ] {
            assert_eq!(
                decode_path(&format!("\u{1}\u{5}{}{url}", char::from(url.len() as u8))).as_deref(),
                Some(url)
            );
        }
        let no_authority = "https:///book.xls";
        assert!(
            decode_path(&format!(
                "\u{1}\u{5}{}{no_authority}",
                char::from(no_authority.len() as u8)
            ))
            .is_none()
        );
    }

    #[test]
    fn referenced_sheet_metadata_is_independent_of_host_sheet_limit_and_bounded() {
        let limits = Limits {
            max_sheets: 1,
            ..Limits::default()
        };
        let mut budget = Budget {
            limits: &limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        let mut bytes = 322u16.to_le_bytes().to_vec();
        bytes.extend(unicode("\u{1}book.xls", false));
        for _ in 0..322 {
            bytes.extend(unicode("Sheet", false));
        }
        let record = Record {
            id: 0x1ae,
            offset: 0,
            header_size: 4,
            data: &bytes,
        };
        assert_eq!(parse(record, false, &mut budget).unwrap().sheets.len(), 322);
        let limits = Limits {
            max_decoded_text_bytes: 100,
            ..limits
        };
        let mut budget = Budget {
            limits: &limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        assert!(parse(record, false, &mut budget).is_err());
        let mut short = 322u16.to_le_bytes().to_vec();
        short.extend(unicode("\u{1}book.xls", false));
        assert!(
            parse(
                Record {
                    data: &short,
                    ..record
                },
                false,
                &mut budget
            )
            .is_err()
        );
    }

    #[test]
    fn externname_identity_uses_book_kind_scope_and_bounded_original_fields() {
        let limits = Limits::default();
        let mut budget = Budget {
            limits: &limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        let mut book = SupportingBook {
            self_reference: false,
            addin: true,
            target: None,
            virtual_path: None,
            formula_index: None,
            sheets: vec![],
            encoded_target: None,
            dde: None,
            offset: 0,
        };
        // Original ComplexFunctionTestCaseData.xls EXTERNNAME, not a generated workbook.
        let addin = hex::decode("0000000000000700434f4d504c455802001c17").unwrap();
        let record = Record {
            id: 0x23,
            offset: 0,
            header_size: 4,
            data: &addin,
        };
        assert_eq!(
            name_reference(record, &book, false, &mut budget)
                .unwrap()
                .as_deref(),
            Some("COMPLEX")
        );
        assert!(
            name_reference(record, &book, true, &mut budget)
                .unwrap()
                .is_none()
        );
        for end in 0..addin.len() {
            assert!(
                name_reference(
                    Record {
                        data: &addin[..end],
                        ..record
                    },
                    &book,
                    false,
                    &mut budget
                )
                .is_err()
            );
        }
        let mut invalid = addin.clone();
        invalid[0] = 8;
        assert!(
            name_reference(
                Record {
                    data: &invalid,
                    ..record
                },
                &book,
                false,
                &mut budget
            )
            .unwrap()
            .is_none()
        );
        book.addin = false;
        book.target = Some("dir\\O'Brien.xls".into());
        book.sheets = vec!["Local Sheet".into()];
        let mut external = hex::decode("00000100000004005261746502001c17").unwrap();
        assert_eq!(
            name_reference(
                Record {
                    data: &external,
                    ..record
                },
                &book,
                false,
                &mut budget
            )
            .unwrap()
            .as_deref(),
            Some("'dir\\[O''Brien.xls]Local Sheet'!Rate")
        );
        external[2] = 0;
        assert_eq!(
            name_reference(
                Record {
                    data: &external,
                    ..record
                },
                &book,
                false,
                &mut budget
            )
            .unwrap()
            .as_deref(),
            Some("'dir\\O''Brien.xls'!Rate")
        );
        external[2] = 2;
        assert!(
            name_reference(
                Record {
                    data: &external,
                    ..record
                },
                &book,
                false,
                &mut budget
            )
            .unwrap()
            .is_none()
        );
        book.target = None;
        assert!(
            name_reference(record, &book, false, &mut budget)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn original_dde_items_resolve_without_reinterpreting_ole_or_opening_services() {
        let limits = Limits::default();
        let mut budget = Budget {
            limits: &limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        // Unchanged POI 49219.xls, Workbook byte 11687. ctab is zero;
        // VirtualPath's separator identifies server MTX and topic DATA.
        let bytes = hex::decode("00000800004d54580344415441").unwrap();
        let record = Record {
            id: 0x1ae,
            offset: 11687,
            header_size: 4,
            data: &bytes,
        };
        let book = parse(record, false, &mut budget).unwrap();
        assert_eq!(book.dde, Some(("MTX".into(), "DATA".into())));
        assert_eq!(book.target, None);
        assert!(book.sheets.is_empty());
        // Original EXTERNNAME at Workbook byte 11704. Optional MOper is
        // absent, and cf=-1 / fWantAdvise are metadata, not missing identity.
        let item = hex::decode("e27f00000000090041444247522e534f4e").unwrap();
        let item_record = Record {
            id: 0x23,
            offset: 11704,
            data: &item,
            ..record
        };
        assert_eq!(
            name_reference(item_record, &book, false, &mut budget)
                .unwrap()
                .as_deref(),
            Some("'MTX'|'DATA'!'ADBGR.SON'")
        );
        assert!(
            name_reference(item_record, &book, true, &mut budget)
                .unwrap()
                .is_none()
        );
        for end in 0..item.len() {
            assert!(
                name_reference(
                    Record {
                        data: &item[..end],
                        ..item_record
                    },
                    &book,
                    false,
                    &mut budget
                )
                .is_err()
            );
        }
        let mut ole = item.clone();
        ole[0] |= 0x10;
        assert!(
            name_reference(
                Record {
                    data: &ole,
                    ..item_record
                },
                &book,
                false,
                &mut budget
            )
            .unwrap()
            .is_none()
        );
        let std = hex::decode("ea7f000000000f00537464446f63756d656e744e616d65").unwrap();
        assert_eq!(
            name_reference(
                Record {
                    data: &std,
                    ..item_record
                },
                &book,
                false,
                &mut budget
            )
            .unwrap()
            .as_deref(),
            Some("'MTX'|'DATA'!'StdDocumentName'")
        );
        let mut invalid = std.clone();
        invalid.push(0);
        assert!(
            name_reference(
                Record {
                    data: &invalid,
                    ..item_record
                },
                &book,
                false,
                &mut budget
            )
            .is_err()
        );
        for encoded in [
            "MTX\u{3}",
            "\u{3}DATA",
            "MTX\u{3}DATA\u{3}OTHER",
            "\u{1}MTX\u{3}DATA",
            "MTX|Other\u{3}DATA",
        ] {
            assert!(dde_target(encoded).is_none(), "{encoded:?}");
        }
        assert_eq!(decode_path("MTX\u{3}DATA"), None);
    }
}
