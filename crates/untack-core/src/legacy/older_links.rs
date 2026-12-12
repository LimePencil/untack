//! BIFF2–7 link-table identities. External content is never opened.
//! OpenOffice Excel File Format §§2.5.9,4.10.1–2,5.39–41.
use super::*;

pub(super) struct Links {
    pub prefixes: Vec<Option<String>>,
    pub names: formula::ExternalNames,
    pub local_sheets: Vec<Option<usize>>,
    pub references: Vec<ExternalReference>,
}

impl Links {
    pub(super) fn formula_context<'a>(
        &'a self,
        sheet_names: &'a [String],
        defined_names: &'a [String],
    ) -> formula::FormulaContext<'a> {
        formula::FormulaContext {
            cell8: false,
            origin: CellAddress::new(1, 1).unwrap(),
            sheet_names,
            extern_sheets: &[],
            defined_names,
            repeat_names: None,
            repeat_links: None,
            external_sheet_prefixes: &self.prefixes,
            deleted_sheets: &[],
            external_names: Some(&self.names),
        }
    }
}

struct Link {
    target: Option<String>,
    formula_index: Option<usize>,
    virtual_sheet: bool,
    prefix: Option<String>,
    sheet: Option<usize>,
    local: bool,
    addin: bool,
    dde: Option<(String, String)>,
    names: Vec<Option<String>>,
    definitions: Vec<Option<String>>,
    self_link: bool,
}

pub(super) struct Scope<'a> {
    pub(super) sheet_names: &'a [String],
    pub(super) current_sheet: Option<usize>,
    pub(super) reference_base: usize,
}

pub(super) fn extract(
    records: &[Record<'_>],
    stream_name: &str,
    version: Version,
    codepage: CodePage,
    scope: Scope<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    budget: &mut Budget<'_>,
) -> Result<Links, PackageError> {
    let Scope {
        sheet_names,
        current_sheet,
        reference_base,
    } = scope;
    let mut links = Vec::<Link>::new();
    let mut references = Vec::new();
    let mut depth = 0usize;
    let mut local_definitions = Vec::new();
    for record in records {
        budget.time()?;
        if is_bof(record.id) {
            depth += 1;
            continue;
        }
        if record.id == 10 && depth > 0 {
            depth -= 1;
            continue;
        }
        if depth > 0 {
            continue;
        }
        match record.id {
            0x0017 => {
                budget.metadata_item()?;
                let b = record.data;
                let count = usize::from(
                    *b.first()
                        .ok_or_else(|| malformed("short older EXTERNSHEET"))?,
                );
                let own_sheet = version.workbook() && b.get(1) == Some(&3);
                let end = 1 + count + usize::from(own_sheet);
                let encoded = codepage.decode(
                    b.get(1..end)
                        .ok_or_else(|| malformed("truncated older EXTERNSHEET"))?,
                    budget,
                )?;
                let mut link = Link {
                    target: None,
                    formula_index: None,
                    virtual_sheet: false,
                    prefix: None,
                    sheet: None,
                    local: false,
                    addin: encoded == ":",
                    dde: if !version.workbook() {
                        older_dde_target(&encoded)
                    } else {
                        super::super::external::dde_target(&encoded)
                    },
                    names: Vec::new(),
                    definitions: Vec::new(),
                    self_link: encoded == "\u{2}",
                };
                if encoded == "\0" {
                    link.local = true;
                    link.prefix = Some("!".into());
                } else if encoded == "\u{2}" {
                    link.local = true;
                    link.sheet = current_sheet;
                    link.prefix = current_sheet
                        .and_then(|i| sheet_names.get(i))
                        .map(|s| format!("'{}'!", s.replace('\'', "''")));
                } else if version == Version::Four
                    && let Some(name) = encoded.strip_prefix("\u{1}\u{9}")
                    && !name.is_empty()
                    && !name.chars().any(char::is_control)
                {
                    // Excel 4 SDK EXTERNSHEET chWorkbook: a bound document
                    // in the same workbook. Keep its saved identity even when
                    // this decoder is reading just one embedded substream.
                    let prefix = format!("'{}'!", name.replace('\'', "''"));
                    budget.text(&prefix)?;
                    link.local = true;
                    link.sheet = sheet_names.iter().position(|sheet| sheet == name);
                    link.prefix = Some(prefix);
                } else if version.workbook() && encoded.starts_with('\u{3}') {
                    link.local = true;
                    link.sheet = sheet_names.iter().position(|name| name == &encoded[1..]);
                    link.prefix = link
                        .sheet
                        .map(|i| format!("'{}'!", sheet_names[i].replace('\'', "''")));
                } else if version.workbook() && encoded == "\u{4}" {
                    link.local = true;
                } else if !link.addin && link.dde.is_none() {
                    if !version.workbook()
                        && let Some((virtual_path, sheet)) = decode_virtual_target(&encoded)
                    {
                        // The formula index selects the final emitted reference
                        // list, including preceding BIFF4W child documents.
                        let formula_index = reference_base
                            .checked_add(references.len())
                            .and_then(|index| index.checked_add(1))
                            .ok_or_else(|| malformed("older external-reference index overflow"))?;
                        let prefix = format!(
                            "'[{formula_index}]{}'!",
                            sheet.as_deref().unwrap_or("").replace('\'', "''")
                        );
                        budget.text(&prefix)?;
                        budget.text(&virtual_path.relative_path)?;
                        link.prefix = Some(prefix);
                        link.formula_index = Some(formula_index);
                        link.virtual_sheet = sheet.is_some();
                        references.push(ExternalReference {
                            formula_index: Some(formula_index),
                            virtual_path: Some(virtual_path),
                            relationship_id: Some(format!("legacy-old-link-{}", record.offset)),
                            target: None,
                            part: Some(stream_name.into()),
                        });
                    } else if let Some((target, sheet)) = decode_target(&encoded) {
                        let prefix = if let Some(sheet) = sheet {
                            let (directory, file) = target
                                .rfind(['\\', '/'])
                                .map_or(("", target.as_str()), |p| target.split_at(p + 1));
                            format!(
                                "'{}[{}]{}'!",
                                directory.replace('\'', "''"),
                                file.replace('\'', "''"),
                                sheet.replace('\'', "''")
                            )
                        } else {
                            format!("'{}'!", target.replace('\'', "''"))
                        };
                        budget.text(&prefix)?;
                        budget.text(&target)?;
                        link.prefix = Some(prefix);
                        link.target = Some(target);
                    }
                }
                let index = links.len();
                if let Some(target) = &link.target {
                    references.push(ExternalReference {
                        formula_index: None,
                        virtual_path: None,
                        relationship_id: Some(format!("legacy-old-link-{}", record.offset)),
                        target: Some(target.clone()),
                        part: Some(stream_name.into()),
                    });
                }
                source(
                    record,
                    stream_name,
                    format!(
                        "EXTERNSHEET one-based index {}; encoded identity {encoded:?}; decoded target {:?}; trailing bytes {}",
                        index + 1,
                        link.target,
                        b.len().saturating_sub(end)
                    ),
                    diagnostics,
                    budget,
                )?;
                links.push(link);
            }
            0x0023 | 0x0223 => {
                budget.metadata_item()?;
                let index = links.len().checked_sub(1);
                let mut definition = None;
                let parsed = if let Some(index) = index {
                    let book = &links[index];
                    let b = record.data;
                    let flags = if version == Version::Two {
                        0
                    } else {
                        read_u16(b, 0)?
                    };
                    let at = if version == Version::Two {
                        0
                    } else if version.workbook() {
                        6
                    } else {
                        2
                    };
                    let (name, end) = codepage.counted(b, at, false, budget)?;
                    let length_bytes = if version == Version::Two { 1 } else { 2 };
                    if !version.workbook()
                        && !book.addin
                        && book.dde.is_none()
                        && (flags == 0 && hidden_name(&name) || flags == 1 && name.len() == 1)
                        && let Some(prefix) = &book.prefix
                        && let Some(tail) = b.get(end..)
                        && tail.len() >= length_bytes
                        && (if version == Version::Two {
                            usize::from(tail[0])
                        } else {
                            usize::from(read_u16(tail, 0)?)
                        }) == tail.len() - length_bytes
                    {
                        definition = absolute_name_reference(
                            &tail[length_bytes..],
                            version,
                            Some(prefix),
                            budget,
                        )?;
                    }
                    if let Some((server, topic)) = &book.dde {
                        // OpenOffice §§5.39.1–3: the item uses the dialect's
                        // counted byte string. BIFF5's four preceding bytes
                        // are DDE-reserved, not a NAME scope or OLE storage.
                        if flags & 0x8011 != 0
                            || version.workbook() && b.get(2..6) != Some(&[0, 0, 0, 0])
                            || version.workbook() && flags & 8 != 0 && name != "StdDocumentName"
                        {
                            None
                        } else {
                            formula::dde_reference(server, topic, &name)
                        }
                    } else if flags != 0 {
                        None
                    } else if book.addin {
                        formula::name_reference(&name, None)
                    } else if let Some(index) = book.formula_index {
                        formula::name_reference(&name, None).map(|name| {
                            if book.virtual_sheet {
                                format!("{}{name}", book.prefix.as_deref().unwrap())
                            } else {
                                format!("[{index}]!{name}")
                            }
                        })
                    } else if version.workbook() {
                        let name = formula::name_reference(&name, None);
                        let scope = usize::from(read_u16(b, 2)?);
                        let prefix = if scope == 0 {
                            book.target
                                .as_ref()
                                .map(|target| format!("'{}'!", target.replace('\'', "''")))
                        } else {
                            links.get(scope - 1).and_then(|link| link.prefix.clone())
                        };
                        prefix
                            .zip(name)
                            .map(|(prefix, name)| format!("{prefix}{name}"))
                    } else {
                        let name = formula::name_reference(&name, None);
                        book.prefix
                            .as_ref()
                            .zip(name)
                            .map(|(prefix, name)| format!("{prefix}{name}"))
                    }
                } else {
                    None
                };
                if let Some(name) = &parsed {
                    budget.text(name)?;
                }
                let ordinal = index.map(|i| {
                    links[i].names.push(parsed.clone());
                    links[i].definitions.push(definition);
                    links[i].names.len()
                });
                source(
                    record,
                    stream_name,
                    format!(
                        "EXTERNNAME preceding EXTERNSHEET {:?}; one-based name index {ordinal:?}; reconstructed identity {parsed:?}; cached data/definition is not evaluated",
                        index.map(|i| i + 1)
                    ),
                    diagnostics,
                    budget,
                )?;
            }
            0x0018 | 0x0218 if !version.workbook() => {
                // Retain physical NAME ordering, including unusable entries.
                let b = record.data;
                let at = if version == Version::Two { 5 } else { 6 };
                let definition = (|| -> Result<Option<String>, PackageError> {
                    let Some(&length) = b.get(3) else {
                        return Ok(None);
                    };
                    let count = if version == Version::Two {
                        usize::from(*b.get(4).unwrap_or(&0))
                    } else if b.len() >= 6 {
                        usize::from(read_u16(b, 4)?)
                    } else {
                        return Ok(None);
                    };
                    let start = at + usize::from(length);
                    let Some(name) = b.get(at..start) else {
                        return Ok(None);
                    };
                    if b.first().is_none_or(|flags| flags & 1 == 0)
                        || name.first() != Some(&1)
                        || name.len() < 2
                        || name[1..].iter().any(|b| *b < 32)
                    {
                        return Ok(None);
                    }
                    let Some(tokens) = b.get(start..start + count) else {
                        return Ok(None);
                    };
                    absolute_name_reference(tokens, version, None, budget)
                })()?;
                local_definitions.push(definition);
            }
            0x0016 | 0x0059 | 0x005a => {
                budget.metadata_item()?;
                source(
                    record,
                    stream_name,
                    "Original older link count/cache source; cached external data is not evaluated"
                        .into(),
                    diagnostics,
                    budget,
                )?;
            }
            _ => {}
        }
    }
    Ok(Links {
        prefixes: links.iter().map(|link| link.prefix.clone()).collect(),
        local_sheets: links.iter().map(|link| link.sheet).collect(),
        names: formula::ExternalNames {
            older: (!version.workbook()).then(|| formula::OlderNameDefinitions {
                local: local_definitions,
                external: links
                    .iter_mut()
                    .map(|link| std::mem::take(&mut link.definitions))
                    .collect(),
                self_links: links.iter().map(|link| link.self_link).collect(),
                indexed_links: links
                    .iter()
                    .map(|link| link.formula_index.is_some())
                    .collect(),
            }),
            xti_books: (0..links.len()).map(Some).collect(),
            local_books: links.iter().map(|link| link.local).collect(),
            names: links.into_iter().map(|link| link.names).collect(),
        },
        references,
    })
}

fn hidden_name(name: &str) -> bool {
    name.strip_prefix('\u{1}')
        .is_some_and(|tail| !tail.is_empty() && !tail.chars().any(char::is_control))
}

/// Saved absolute reference definitions have no caller-dependent origin. Never
/// inline arithmetic, names, relative references or trailing ancillary bytes.
pub(super) fn absolute_name_reference(
    tokens: &[u8],
    version: Version,
    prefix: Option<&str>,
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    let Some(&token) = tokens.first() else {
        return Ok(None);
    };
    if !(0x20..=0x7f).contains(&token) {
        return Ok(None);
    }
    let kind = token & 0x1f | 0x20;
    let size = match kind {
        0x24 | 0x2a | 0x2c => 4,
        0x25 | 0x2b | 0x2d => 7,
        _ => return Ok(None),
    };
    if tokens.len() != size {
        return Ok(None);
    }
    let context = formula::FormulaContext {
        cell8: false,
        origin: CellAddress::new(1, 1).unwrap(),
        sheet_names: &[],
        extern_sheets: &[],
        defined_names: &[],
        repeat_names: None,
        repeat_links: None,
        external_sheet_prefixes: &[],
        deleted_sheets: &[],
        external_names: None,
    };
    let Ok(decoded) = formula::decode_older(
        tokens,
        &[],
        &context,
        version.formula_version(),
        true,
        &mut |_| unreachable!(),
    ) else {
        return Ok(None);
    };
    let expression = format!(
        "{}{local}",
        prefix.unwrap_or(""),
        local = decoded.expression
    );
    budget.text(&expression)?;
    Ok(Some(expression))
}

/// The Excel 4 SDK EXTERNSHEET description translates only the DDE pipe
/// into byte 3. Unlike BIFF8 VirtualPath, DOS topic punctuation stays literal.
/// Do not reinterpret encoded workbook paths or accept additional separators.
fn older_dde_target(encoded: &str) -> Option<(String, String)> {
    let (server, topic) = encoded.split_once('\u{3}')?;
    let valid = |part: &str| !part.is_empty() && !part.chars().any(char::is_control);
    (valid(server) && valid(topic)).then(|| (server.into(), topic.into()))
}

fn source(
    record: &Record<'_>,
    stream_name: &str,
    detail: String,
    diagnostics: &mut Vec<Diagnostic>,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    let message = format!(
        "{detail}; record 0x{:04x} at Workbook byte {}; raw_hex={}",
        record.id,
        record.offset,
        budget.hex(record.data)?
    );
    budget.text(&message)?;
    let mut diagnostic = Diagnostic::new("legacy_older_link_source", Severity::Info, message);
    diagnostic.part = Some(stream_name.into());
    diagnostics.push(diagnostic);
    Ok(())
}

fn split_target(encoded: &str) -> Option<(String, Option<String>)> {
    if encoded.is_empty() || !encoded.starts_with('\u{1}') && encoded.chars().any(char::is_control)
    {
        return None;
    }
    let (file, sheet) = if let Some(start) = encoded.find('[') {
        let end = encoded[start + 1..].find(']')? + start + 1;
        let sheet = &encoded[end + 1..];
        if sheet.is_empty()
            || sheet
                .chars()
                .any(|c| c.is_control() || "[]:*?/\\".contains(c))
        {
            return None;
        }
        (
            format!("{}{}", &encoded[..start], &encoded[start + 1..end]),
            Some(sheet.into()),
        )
    } else {
        (encoded.into(), None)
    };
    Some((file, sheet))
}

/// Excel 4 SDK EXTERNSHEET chStartupDir/chAltStartupDir/chLibDir use the same
/// saved base markers and directory separator as the later VirtualPath grammar.
fn decode_virtual_target(encoded: &str) -> Option<(ExternalVirtualPath, Option<String>)> {
    let (file, sheet) = split_target(encoded)?;
    super::super::external::virtual_path(&file).map(|path| (path, sheet))
}

fn decode_target(encoded: &str) -> Option<(String, Option<String>)> {
    let (file, sheet) = split_target(encoded)?;
    // Parent-directory marker is an explicit directory component in pre-BIFF8.
    let file = file.replace('\u{4}', "..\u{3}");
    let target = super::super::external::decode_path(&file).or_else(|| {
        (!file.chars().any(char::is_control)
            && !file.contains(['[', ']'])
            && !file.ends_with(['\\', '/']))
        .then_some(file.clone())
    })?;
    Some((target, sheet))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn biff5_dde_items_keep_indices_and_do_not_turn_into_workbook_paths() {
        let limits = Limits::default();
        let mut budget = Budget {
            limits: &limits,
            started: Instant::now(),
            text_bytes: 0,
            cells: 0,
            metadata_items: 0,
        };
        let target = b"\x08MTX\x03DATA";
        let mut opaque = vec![0xf2, 0x7f, 1, 0, 0, 0, 7];
        opaque.extend(b"Price,1");
        let mut item = vec![0xe2, 0x7f, 0, 0, 0, 0, 7];
        item.extend(b"Price,1");
        fn record(id: u16, offset: usize, data: &[u8]) -> Record<'_> {
            Record {
                id,
                offset,
                header_size: 4,
                data,
            }
        }
        let mut diagnostics = Vec::new();
        let links = extract(
            &[
                record(0x17, 20, target),
                record(0x23, 33, &opaque),
                record(0x23, 51, &item),
            ],
            "Book",
            Version::Five,
            CodePage(1252),
            Scope {
                sheet_names: &[],
                current_sheet: None,
                reference_base: 0,
            },
            &mut diagnostics,
            &mut budget,
        )
        .unwrap();
        assert!(links.references.is_empty());
        assert_eq!(links.prefixes, vec![None]);
        assert_eq!(
            links.names.names,
            vec![vec![None, Some("'MTX'|'DATA'!'Price,1'".into())]]
        );
        assert!(diagnostics[2].message.contains(&hex::encode(&item)));
        let ctx = formula::FormulaContext {
            cell8: false,
            origin: "A1".parse().unwrap(),
            sheet_names: &[],
            extern_sheets: &[],
            defined_names: &[],
            repeat_names: None,
            repeat_links: None,
            external_sheet_prefixes: &[],
            deleted_sheets: &[],
            external_names: Some(&links.names),
        };
        let mut tokens = vec![0x59, 1, 0];
        tokens.extend([0; 8]);
        tokens.extend(2u16.to_le_bytes());
        tokens.extend([0; 12]);
        let expression =
            formula::decode_older(&tokens, &[], &ctx, 5, false, &mut |_| unreachable!()).unwrap();
        assert_eq!(expression.expression, "'MTX'|'DATA'!'Price,1'");
    }
}
