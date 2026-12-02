//! SpreadsheetML string projection and rich-text evidence.

use super::{
    Budget, WorkbookResource, children, global_time_error, malformed, remaining_xml_limits,
    simple_text, spreadsheet,
};
use crate::limits::Limits;
use crate::model::{PhoneticRun, RichText, RichTextProperty, RichTextRun, RichTextSpan};
use crate::package::{Package, PackageError};
use crate::xml::{XmlNode, parse_xml_records};
use std::collections::BTreeMap;

/// Cache shared rich evidence once; each retained cell is budgeted before a
/// concrete model copy is made. The two projections preserve lexical text and
/// optional SpreadsheetML escape decoding independently.
pub(super) struct SharedString {
    pub(super) lexical_text: String,
    pub(super) decoded_text: Option<String>,
    pub(super) rich_text: Option<Box<RichText>>,
    pub(super) source_nodes_recorded: std::cell::Cell<bool>,
}

pub(super) fn decoded_string(value: &str, budget: &mut Budget<'_>) -> Result<String, PackageError> {
    let text = crate::xstring::decode(value);
    budget.text(&text)?;
    Ok(text.into_owned())
}

pub(super) fn decoded_attribute(
    node: &XmlNode,
    attribute: &str,
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    node.attr(attribute)
        .map(|value| decoded_string(value, budget))
        .transpose()
}

/// Collect only spreadsheet text elements: phonetic hints and formatting nodes
/// are not part of a cell's literal text.
pub(super) fn rich_text(node: &XmlNode, limit: u64) -> Result<String, PackageError> {
    rich_text_projection(node, limit, false)
}

pub(super) fn rich_text_projection(
    node: &XmlNode,
    limit: u64,
    decode: bool,
) -> Result<String, PackageError> {
    if !node.text.trim().is_empty() {
        return Err(malformed(format!(
            "{} has text outside spreadsheet text elements",
            node.local_name()
        )));
    }
    let mut result = String::new();
    let mut append = |text: &str| -> Result<(), PackageError> {
        let size = result
            .len()
            .checked_add(text.len())
            .ok_or_else(|| malformed("rich string byte counter overflow"))?;
        Limits::check("individual string bytes", size as u64, limit)?;
        if decode {
            result.push_str(&crate::xstring::decode(text));
        } else {
            result.push_str(text);
        }
        Ok(())
    };
    for entry in &node.children {
        if !spreadsheet(entry) {
            continue;
        }
        match entry.local_name() {
            "t" => append(simple_text(entry)?)?,
            "r" => {
                if !entry.text.trim().is_empty() {
                    return Err(malformed("rich string run has text outside t elements"));
                }
                if entry
                    .children
                    .iter()
                    .any(|node| spreadsheet(node) && !matches!(node.local_name(), "t" | "rPr"))
                {
                    return Err(malformed(
                        "rich string run contains unsupported standard child elements",
                    ));
                }
                for text in children(entry, "t") {
                    append(simple_text(text)?)?;
                }
            }
            "rPh" | "phoneticPr" => (),
            _ => {
                return Err(malformed(format!(
                    "unsupported standard element {} in rich string",
                    entry.local_name()
                )));
            }
        }
    }
    Ok(result)
}

fn rich_attributes(node: &XmlNode) -> BTreeMap<String, String> {
    node.attributes
        .iter()
        .map(|attribute| {
            let key = match &attribute.name.namespace {
                Some(namespace) => format!("{{{namespace}}}{}", attribute.name.local_name),
                None => attribute.name.local_name.clone(),
            };
            (key, attribute.value.clone())
        })
        .collect()
}

fn rich_property(node: &XmlNode) -> RichTextProperty {
    let mut attributes = rich_attributes(node);
    if spreadsheet(node) && node.local_name() == "phoneticPr" {
        attributes.remove("fontId");
        attributes.remove("alignment");
    }
    RichTextProperty {
        name: node.local_name().to_owned(),
        namespace: node.namespace().map(str::to_owned),
        attributes,
        text: node.text.clone(),
        children: node.children.iter().map(rich_property).collect(),
    }
}

fn rich_run(node: &XmlNode, start: u64, limit: u64) -> Result<RichTextRun, PackageError> {
    let mut run = RichTextRun {
        kind: node.local_name().to_owned(),
        start_character: start,
        end_character: start,
        attributes: if node.local_name() == "r" {
            rich_attributes(node)
        } else {
            BTreeMap::new()
        },
        ..RichTextRun::default()
    };
    let texts = if node.local_name() == "t" {
        std::slice::from_ref(node)
    } else {
        &node.children
    };
    let mut source_characters = 0u64;
    let mut characters = 0u64;
    for text in texts
        .iter()
        .filter(|text| text.local_name() == "t" && spreadsheet(text))
    {
        let source_text = simple_text(text)?;
        let decoded = crate::xstring::decode(source_text);
        let source_end = source_characters
            .checked_add(source_text.chars().count() as u64)
            .ok_or_else(|| malformed("rich string character counter overflow"))?;
        let end = characters
            .checked_add(decoded.chars().count() as u64)
            .ok_or_else(|| malformed("rich string character counter overflow"))?;
        Limits::check(
            "individual string bytes",
            run.source_text.len().saturating_add(source_text.len()) as u64,
            limit,
        )?;
        Limits::check(
            "individual string bytes",
            run.text.len().saturating_add(decoded.len()) as u64,
            limit,
        )?;
        run.source_text.push_str(source_text);
        run.text.push_str(&decoded);
        run.text_spans.push(RichTextSpan {
            start_character: characters,
            end_character: end,
            source_start_character: source_characters,
            source_end_character: source_end,
            attributes: rich_attributes(text),
        });
        source_characters = source_end;
        characters = end;
    }
    run.end_character = start
        .checked_add(characters)
        .ok_or_else(|| malformed("rich string character counter overflow"))?;
    Ok(run)
}

/// Preserve explicit runs and phonetics only. Ordinary strings continue to use
/// the scalar projection without allocating redundant run evidence.
pub(super) fn rich_text_evidence(
    node: &XmlNode,
    part: &str,
    limit: u64,
) -> Result<Option<RichText>, PackageError> {
    if !node
        .children
        .iter()
        .any(|child| spreadsheet(child) && matches!(child.local_name(), "r" | "rPh" | "phoneticPr"))
    {
        return Ok(None);
    }
    let mut result = RichText {
        source_part: part.to_owned(),
        ..RichText::default()
    };
    let mut position = 0;
    for entry in node.children.iter().filter(|child| spreadsheet(child)) {
        match entry.local_name() {
            "t" | "r" => {
                let run = rich_run(entry, position, limit)?;
                position = run.end_character;
                result.runs.push(run);
            }
            "rPh" => {
                let run = rich_run(entry, 0, limit)?;
                result.phonetic_runs.push(PhoneticRun {
                    source_text: run.source_text,
                    text: run.text,
                    attributes: rich_attributes(entry),
                    text_spans: run.text_spans,
                });
            }
            "phoneticPr" => {
                if result.phonetic_properties.is_some() {
                    return Err(malformed("duplicate phoneticPr element"));
                }
                result.phonetic_properties = Some(rich_property(entry));
            }
            _ => (),
        }
    }
    Ok(Some(result))
}

pub(super) fn count_rich_text(
    rich: &RichText,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    rich.account_usage(|text, structure_bytes| {
        if structure_bytes != 0 {
            budget.metadata_item()?;
        }
        budget.text(text)?;
        Ok(())
    })
}

/// Raw XML inventory counts source nodes, so a repeated shared-string reference
/// contributes only on its first use even though every model copy is budgeted.
pub(super) fn record_rich_text(
    rich: &RichText,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    let nodes = rich.runs.iter().filter(|run| run.kind == "r").count() as u64
        + rich.phonetic_runs.len() as u64
        + u64::from(rich.phonetic_properties.is_some());
    if let Some(count) = budget.rich_text_nodes.get_mut(rich.source_part.as_str()) {
        *count = count
            .checked_add(nodes)
            .ok_or_else(|| malformed("rich string source counter overflow"))?;
    } else {
        budget.text(&rich.source_part)?;
        budget
            .rich_text_nodes
            .insert(rich.source_part.clone(), nodes);
    }
    Ok(())
}

pub(super) fn parse_strings(
    package: &Package,
    resource: WorkbookResource<'_>,
    budget: &mut Budget<'_>,
) -> Result<Option<Vec<SharedString>>, PackageError> {
    let part = resource.part;
    budget.check_time()?;
    let bytes = package.read_part_bytes(part)?;
    let remaining = remaining_xml_limits(budget)?;
    let mut total = 0u64;
    let mut strings = Vec::new();
    let parsed = parse_xml_records(&bytes, &remaining, "sst", "si", |item| {
        Limits::check(
            "shared strings",
            strings.len() as u64 + 1,
            budget.limits.max_shared_strings,
        )?;
        let text = rich_text(item, budget.limits.max_string_bytes)?;
        Limits::check(
            "individual shared string bytes",
            text.len() as u64,
            budget.limits.max_string_bytes,
        )?;
        total = total
            .checked_add(text.len() as u64)
            .ok_or_else(|| malformed("shared string counter overflow"))?;
        Limits::check(
            "shared string bytes",
            total,
            budget.limits.max_shared_string_bytes,
        )?;
        budget.check_time()?;
        let decoded = if text.contains("_x") {
            let decoded = rich_text_projection(item, budget.limits.max_string_bytes, true)?;
            (decoded != text).then_some(decoded)
        } else {
            None
        };
        total = total
            .checked_add(decoded.as_ref().map_or(0, |text| text.len()) as u64)
            .ok_or_else(|| malformed("shared string counter overflow"))?;
        Limits::check(
            "shared string bytes",
            total,
            budget.limits.max_shared_string_bytes,
        )?;
        let rich = rich_text_evidence(item, part, budget.limits.max_string_bytes)?;
        if let Some(rich) = &rich {
            rich.account_usage(|text, structure_bytes| -> Result<(), PackageError> {
                if structure_bytes != 0 {
                    budget.metadata_item()?;
                }
                Limits::check(
                    "individual string bytes",
                    text.len() as u64,
                    budget.limits.max_string_bytes,
                )?;
                total = total
                    .checked_add(text.len() as u64)
                    .and_then(|value| value.checked_add(structure_bytes as u64))
                    .ok_or_else(|| malformed("shared rich string counter overflow"))?;
                Limits::check(
                    "shared string bytes",
                    total,
                    budget.limits.max_shared_string_bytes,
                )?;
                Ok(())
            })?;
        }
        strings.push(SharedString {
            lexical_text: text,
            decoded_text: decoded,
            rich_text: rich.map(Box::new),
            source_nodes_recorded: std::cell::Cell::new(false),
        });
        Ok::<_, PackageError>(())
    });
    let document = parsed.map_err(|error| global_time_error(error, budget))?;
    budget.check_time()?;
    if !resource.matches_root(&document.root, "sst", "shared string")? {
        return Ok(None);
    }
    budget
        .observed_xml_parts
        .remember_plain_shared_strings(part, bytes.len(), document);
    Ok(Some(strings))
}
