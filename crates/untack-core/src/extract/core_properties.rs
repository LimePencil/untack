//! Discovery and projection of package-level OOXML core properties.

use super::{Budget, Features, copied, diagnostic, malformed, mark, simple_text};
use crate::model::{CoreProperties, Diagnostic, Severity};
use crate::package::{Package, PackageError};
use crate::xml::XmlNode;

const RELATIONSHIP: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";
const CONTENT_TYPE: &str = "application/vnd.openxmlformats-package.core-properties+xml";
const PROPERTIES: &str = "http://schemas.openxmlformats.org/package/2006/metadata/core-properties";
const ELEMENTS: &str = "http://purl.org/dc/elements/1.1/";
const TERMS: &str = "http://purl.org/dc/terms/";
const ROOT_RELATIONSHIPS: &str = "_rels/.rels";
const DEFAULT_PART: &str = "docProps/core.xml";

pub(super) fn find_part<'a>(
    package: &'a Package,
    budget: &mut Budget<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    features: &mut Features,
) -> Result<Option<&'a str>, PackageError> {
    let mut relationships = package
        .all_relationships()
        .find(|(owner, _)| owner.is_empty())
        .into_iter()
        .flat_map(|(_, rels)| rels)
        .filter(|rel| rel.relationship_type == RELATIONSHIP);
    if let Some(relationship) = relationships.next() {
        let issue = if relationships.next().is_some() {
            "Multiple package-level core properties relationships"
        } else {
            match relationship.resolved_target.as_deref() {
                Some(part) if !package.contains(part) => {
                    "Missing core properties relationship target"
                }
                Some(part) if generic_or_core_content_type(package.content_type(part)) => {
                    return Ok(Some(part));
                }
                Some(_) => "Unexpected content type for core properties relationship target",
                None => "Core properties relationship must have an internal target",
            }
        };
        report_unsupported(ROOT_RELATIONSHIPS, issue, budget, diagnostics, features)?;
        return Ok(None);
    }

    let mut typed = package
        .part_names()
        .filter(|part| package.content_type(part) == Some(CONTENT_TYPE));
    if let Some(part) = typed.next() {
        if let Some(other) = typed.next() {
            for other in std::iter::once(other).chain(typed) {
                mark(features, "core_properties", other, true);
            }
            report_unsupported(
                part,
                "Multiple parts declare the core properties content type",
                budget,
                diagnostics,
                features,
            )?;
            return Ok(None);
        }
        return Ok(Some(part));
    }
    Ok(package
        .part_names()
        .find(|part| identified(part, package.content_type(part))))
}

pub(super) fn identified(part: &str, content_type: Option<&str>) -> bool {
    content_type == Some(CONTENT_TYPE)
        || (part.eq_ignore_ascii_case(DEFAULT_PART) && generic_or_core_content_type(content_type))
}

fn generic_or_core_content_type(content_type: Option<&str>) -> bool {
    matches!(
        content_type,
        None | Some(CONTENT_TYPE | "application/xml" | "text/xml")
    )
}

pub(super) fn project(
    part: &str,
    root: &XmlNode,
    budget: &mut Budget<'_>,
) -> Result<CoreProperties, PackageError> {
    if !root.is(PROPERTIES, "coreProperties") {
        return Err(malformed("Invalid OOXML core properties root"));
    }
    budget.metadata_item()?;
    let mut properties = CoreProperties {
        source_part: copied(part, budget)?,
        title: None,
        creator: None,
        description: None,
        created: None,
        modified: None,
    };
    let mut terms_title = None;
    let mut ambiguous_terms_title = false;
    for child in &root.children {
        budget.check_time()?;
        let value = match (child.namespace(), child.local_name()) {
            (Some(ELEMENTS), "title") => &mut properties.title,
            (Some(TERMS), "title") => {
                ambiguous_terms_title |= terms_title.replace(child).is_some();
                continue;
            }
            (Some(ELEMENTS), "creator") => &mut properties.creator,
            (Some(ELEMENTS), "description") => &mut properties.description,
            (Some(TERMS), "created") => &mut properties.created,
            (Some(TERMS), "modified") => &mut properties.modified,
            _ => continue,
        };
        if value.is_some() {
            return Err(malformed(format!(
                "Duplicate OOXML core property {}",
                child.local_name()
            )));
        }
        *value = Some(copied(simple_text(child)?, budget)?);
    }
    if !ambiguous_terms_title
        && properties
            .title
            .as_deref()
            .is_none_or(|title| title.trim().is_empty())
        && let Some(fallback) = terms_title
        && let Ok(title) = simple_text(fallback)
    {
        properties.title = Some(copied(title, budget)?);
    }
    Ok(properties)
}

pub(super) fn report_unsupported(
    part: &str,
    reason: &str,
    budget: &mut Budget<'_>,
    diagnostics: &mut Vec<Diagnostic>,
    features: &mut Features,
) -> Result<(), PackageError> {
    mark(features, "core_properties", part, true);
    diagnostic(
        diagnostics,
        budget,
        "invalid_core_properties",
        reason,
        part,
        None,
        Severity::Warning,
    )
}
