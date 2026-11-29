//! Saved threaded conversations. XML vocabulary and part
//! relationships follow MS-XLSX 2.1.17–18, 2.6.203–207 and 2.6.6–9.
//! <https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/adb84732-9fc8-48b6-bddc-6b0bcdaad940>
//! <https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/6b28a993-e0fd-451d-860e-35097c6baa77>

use super::strings::{decoded_attribute, decoded_string};
use super::*;

const THREADED: &str = "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";
const PERSON_REL: &str = "http://schemas.microsoft.com/office/2017/10/relationships/person";
const COMMENT_REL: &str =
    "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment";

fn property(
    node: &XmlNode,
    budget: &mut Budget<'_>,
) -> Result<ExtendedMetadataElement, PackageError> {
    budget.metadata_item()?;
    let mut children = Vec::new();
    for child in &node.children {
        children.push(property(child, budget)?);
    }
    Ok(ExtendedMetadataElement {
        name: copied(node.local_name(), budget)?,
        namespace: copied_option(node.namespace(), budget)?,
        attributes: counted_attributes(node, budget)?,
        text: copied(&node.text, budget)?,
        children,
    })
}

fn properties(
    node: &XmlNode,
    budget: &mut Budget<'_>,
) -> Result<Vec<ExtendedMetadataElement>, PackageError> {
    node.children
        .iter()
        .map(|child| property(child, budget))
        .collect()
}

fn nodes<'a>(
    node: &'a XmlNode,
    namespace: &'a str,
    name: &'a str,
) -> impl Iterator<Item = &'a XmlNode> {
    node.children
        .iter()
        .filter(move |child| child.is(namespace, name))
}

fn one<'a>(
    node: &'a XmlNode,
    namespace: &str,
    name: &str,
) -> Result<Option<&'a XmlNode>, PackageError> {
    let mut found = node
        .children
        .iter()
        .filter(|child| child.is(namespace, name));
    let first = found.next();
    if found.next().is_some() {
        return Err(malformed(format!(
            "duplicate {name} in {}",
            node.local_name()
        )));
    }
    Ok(first)
}

fn parsed_single_reference(reference: Option<&str>) -> Option<CellRange> {
    reference
        .and_then(|text| scalar_text(text).parse::<CellRange>().ok())
        .filter(|range| range.is_single())
}

fn has_alternatives(document: &XmlDocument) -> bool {
    document.raw_elements.iter().any(|(namespace, local)| {
        namespace.as_deref() == Some(crate::xml::MC_NS) && local == "AlternateContent"
    })
}

fn warn(
    diagnostics: &mut Vec<Diagnostic>,
    budget: &mut Budget<'_>,
    code: &str,
    message: &str,
    part: &str,
) -> Result<(), PackageError> {
    diagnostic(
        diagnostics,
        budget,
        code,
        message,
        part,
        None,
        Severity::Warning,
    )
}

pub(super) fn extract_workbook(
    package: &Package,
    relationships: &[Relationship],
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
    supported: &mut BTreeSet<String>,
    features: &mut Features,
) -> Result<(), PackageError> {
    for rel in relationships
        .iter()
        .filter(|rel| rel.relationship_type == PERSON_REL)
    {
        if rel.target_mode == TargetMode::External {
            mark(features, "people", package.workbook_part(), true);
            warn(
                &mut workbook.diagnostics,
                budget,
                "external_person_part",
                &format!(
                    "Person relationship id={}, type={}, target={} is external; these saved fields are retained without opening the target",
                    rel.id, rel.relationship_type, rel.target
                ),
                package.workbook_part(),
            )?;
            continue;
        }
        let part = internal_target(rel)?;
        let document = xml_part(package, part, budget)?;
        if !document.root.is(THREADED, "personList") {
            return Err(malformed(format!("invalid personList root in {part}")));
        }
        // Effective identities omit unselected MC branches. The independent
        // source inventory keeps them, but typed people coverage stays partial.
        let mut incomplete = has_alternatives(&document);
        for person in nodes(&document.root, THREADED, "person") {
            budget.metadata_item()?;
            if person.attr("id").is_none() || person.attr("displayName").is_none() {
                incomplete = true;
                warn(
                    &mut workbook.diagnostics,
                    budget,
                    "incomplete_person_identity",
                    "Saved person lacks a required id or displayName; original attributes are retained without inventing an identity",
                    part,
                )?;
            }
            workbook.people.push(Person {
                source_part: copied(part, budget)?,
                relationship_id: copied(&rel.id, budget)?,
                id: copied_option(person.attr("id"), budget)?,
                display_name: decoded_attribute(person, "displayName", budget)?,
                user_id: decoded_attribute(person, "userId", budget)?,
                provider_id: decoded_attribute(person, "providerId", budget)?,
                attributes: counted_attributes(person, budget)?,
                properties: properties(person, budget)?,
            });
        }
        supported.insert(part.to_owned());
        mark(features, "people", part, incomplete);
    }
    Ok(())
}

fn mention(
    node: &XmlNode,
    budget: &mut Budget<'_>,
) -> Result<ThreadedCommentMention, PackageError> {
    budget.metadata_item()?;
    Ok(ThreadedCommentMention {
        person_id: copied_option(node.attr("mentionpersonId"), budget)?,
        id: copied_option(node.attr("mentionId"), budget)?,
        start_index: node
            .attr("startIndex")
            .and_then(|value| scalar_text(value).parse().ok()),
        length: node
            .attr("length")
            .and_then(|value| scalar_text(value).parse().ok()),
        attributes: counted_attributes(node, budget)?,
    })
}

fn threaded_comments(
    package: &Package,
    rel: &Relationship,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<String, PackageError> {
    let part = internal_target(rel)?;
    let document = xml_part(package, part, budget)?;
    if !document.root.is(THREADED, "ThreadedComments") {
        return Err(malformed(format!(
            "invalid ThreadedComments root in {part}"
        )));
    }
    // A consumed part alone does not prove every physical conversation was
    // selected. Keep the distinction visible beside complete raw XML evidence.
    let mut incomplete = has_alternatives(&document);
    for node in nodes(&document.root, THREADED, "threadedComment") {
        budget.metadata_item()?;
        let reference = copied_option(node.attr("ref"), budget)?;
        let range = parsed_single_reference(reference.as_deref());
        let done = node
            .attr("done")
            .and_then(|value| boolean(scalar_text(value), "threaded comment done").ok());
        if reference.is_some() && range.is_none() {
            incomplete = true;
            warn(
                &mut sheet.diagnostics,
                budget,
                "invalid_threaded_comment_reference",
                "Threaded comment anchor is not one supported cell reference; its original spelling and thread identity remain saved",
                part,
            )?;
        }
        if node.attr("id").is_none()
            || node.attr("personId").is_none()
            || node.attr("done").is_some() && done.is_none()
        {
            incomplete = true;
            warn(
                &mut sheet.diagnostics,
                budget,
                "incomplete_threaded_comment_metadata",
                "Threaded comment has missing identity fields or an invalid done flag; original attributes are retained",
                part,
            )?;
        }
        let text = one(node, THREADED, "text")?;
        let source_text = text
            .map(simple_text)
            .transpose()?
            .map(|text| copied(text, budget))
            .transpose()?;
        let decoded = source_text
            .as_deref()
            .map(|text| decoded_string(text, budget))
            .transpose()?;
        let mut mentions = Vec::new();
        if let Some(collection) = one(node, THREADED, "mentions")? {
            for item in nodes(collection, THREADED, "mention") {
                let parsed = mention(item, budget)?;
                if parsed.id.is_none()
                    || parsed.person_id.is_none()
                    || parsed.start_index.is_none()
                    || parsed.length.is_none()
                {
                    incomplete = true;
                    warn(
                        &mut sheet.diagnostics,
                        budget,
                        "incomplete_threaded_comment_mention",
                        "Mention identifiers or source indices are missing or invalid; original mention attributes remain saved",
                        part,
                    )?;
                }
                mentions.push(parsed);
            }
        }
        sheet.threaded_comments.push(ThreadedComment {
            source_part: copied(part, budget)?,
            relationship_id: copied(&rel.id, budget)?,
            reference,
            range,
            person_id: copied_option(node.attr("personId"), budget)?,
            id: copied_option(node.attr("id"), budget)?,
            parent_id: copied_option(node.attr("parentId"), budget)?,
            date_time: copied_option(node.attr("dT"), budget)?,
            done,
            source_text,
            text: decoded,
            mentions,
            attributes: counted_attributes(node, budget)?,
            properties: properties(node, budget)?,
        });
    }
    mark(features, "threaded_comments", part, incomplete);
    Ok(part.to_owned())
}

pub(super) fn extract_sheet(
    package: &Package,
    _root: &XmlNode,
    relationships: &[Relationship],
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<Vec<String>, PackageError> {
    let mut parts = Vec::new();
    for rel in relationships
        .iter()
        .filter(|rel| rel.relationship_type == COMMENT_REL)
    {
        if rel.target_mode == TargetMode::External {
            mark(features, "threaded_comments", &sheet.part, true);
            warn(
                &mut sheet.diagnostics,
                budget,
                "external_threaded_comment_part",
                &format!(
                    "Threaded comment relationship id={}, type={}, target={} is external; these saved fields are retained without opening the target",
                    rel.id, rel.relationship_type, rel.target
                ),
                &sheet.part,
            )?;
            continue;
        }
        parts.push(threaded_comments(package, rel, sheet, budget, features)?);
    }
    Ok(parts)
}
