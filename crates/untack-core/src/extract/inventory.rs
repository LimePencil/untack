//! Coverage inventory for OOXML parts and raw XML features.

use super::{
    Budget, Features, REL_NS, SPREADSHEET_NS, STRICT_REL_NS, STRICT_SPREADSHEET_NS, cell_metadata,
    copied, copied_option, core_properties, extensions, malformed, mark, spreadsheet,
    standard_relationship, vendor_extensions,
};
use crate::limits::Limits;
use crate::model::{CoverageStatus, OpaqueExtensionContent, PackagePart, Workbook};
use crate::package::{Package, PackageError, TargetMode};
use crate::xml::{XmlDocument, XmlError, XmlNode};
use std::collections::{BTreeMap, BTreeSet};

const MACRO_SPREADSHEET_NS: &str = "http://schemas.microsoft.com/office/excel/2006/main";

fn has_text_escape(node: &XmlNode) -> bool {
    crate::xml::has_ooxml_escape(&node.text) || node.children.iter().any(has_text_escape)
}

pub(super) fn inventory_xml(
    document: &XmlDocument,
    part: &str,
    features: &mut Features,
    budget: &Budget<'_>,
) {
    cell_metadata::inventory(document, part, features);
    vendor_extensions::inventory(document, part, features);
    // Macro sheets have their own root namespace but contain SpreadsheetML
    // cell tables. Their values stay unextracted and their presence must remain
    // visible; calcChain/c is a different record despite sharing the QName.
    let cell_table = (spreadsheet(&document.root) && document.root.local_name() == "worksheet")
        || document.root.is(MACRO_SPREADSHEET_NS, "macrosheet");
    if spreadsheet(&document.root) && document.root.local_name() == "calcChain" {
        mark(features, "calculation_chain", part, true);
    }
    let foreign_spreadsheet_namespace = spreadsheet(&document.root)
        && document.namespace_uris.iter().any(|uri| {
            !matches!(
                uri.as_str(),
                SPREADSHEET_NS
                    | STRICT_SPREADSHEET_NS
                    | REL_NS
                    | STRICT_REL_NS
                    | "http://schemas.openxmlformats.org/markup-compatibility/2006"
                    | "http://www.w3.org/XML/1998/namespace"
                    | "http://www.w3.org/2000/xmlns/"
            )
        });
    let has_alternatives = document.raw_elements.iter().any(|(namespace, local)| {
        namespace.as_deref() == Some(crate::xml::MC_NS) && local == "AlternateContent"
    });
    if document.extension_elements != 0
        || document.alternate_unsupported != 0
        || foreign_spreadsheet_namespace
        || has_alternatives
        || document.namespace_uris.iter().any(|uri| {
            uri.contains("haansoft")
                || uri.contains("hancom")
                || uri.contains("/spreadsheetml/2009/")
                || uri.contains("/spreadsheetml/2010/")
                || uri.contains("/spreadsheetml/2014/")
        })
    {
        mark(features, "extensions", part, true);
    }
    // Only actual typed projections discharge raw escape contexts. The count
    // also covers streamed/unselected nodes and repeated inventory of this part.
    let decoded_contexts = budget
        .decoded_escape_contexts
        .get(part)
        .copied()
        .unwrap_or(0);
    if decoded_contexts != 0 {
        mark(features, "ooxml_text_escapes", part, false);
    }
    // Selecting compatibility text can join fragments into an escape that is
    // absent from the original text contexts.
    if document.ooxml_escape_contexts > decoded_contexts || has_text_escape(&document.root) {
        mark(features, "ooxml_text_escapes", part, true);
    }
    if document.rich_text_nodes > budget.rich_text_nodes.get(part).copied().unwrap_or(0) {
        mark(features, "rich_text_formatting", part, true);
    }
    // Raw inventory is retained even when a row is streamed and discarded or a
    // compatibility branch is not selected. Names alone cannot identify which
    // rule groups survived selection, so parts with alternatives remain partial.
    for (namespace, local) in &document.raw_elements {
        if namespace.as_deref()
            == Some("http://schemas.microsoft.com/office/spreadsheetml/2009/9/main")
        {
            let feature = match local.as_str() {
                "dataValidations" => Some("data_validation_extensions"),
                _ => None,
            };
            if let Some(feature) = feature {
                let consumed = features
                    .get(feature)
                    .is_some_and(|(_, parts)| parts.contains(part));
                if !consumed || has_alternatives {
                    mark(features, feature, part, true);
                }
            }
        }
        if !crate::xml::is_spreadsheet_namespace(namespace.as_deref()) {
            continue;
        }
        let feature = match local.as_str() {
            "tableParts" => Some("tables"),
            "drawing" | "legacyDrawing" | "legacyDrawingHF" | "picture" | "oleObjects"
            | "controls" => Some("drawings"),
            "pivotTableParts" | "pivotCaches" => Some("pivot_tables"),
            "externalReferences" => Some("external_references"),
            "extLst" => Some("extensions"),
            _ => None,
        };
        if let Some(feature) = feature {
            mark(features, feature, part, true);
        }
        let extracted_feature = match local.as_str() {
            "dataValidations" => Some("data_validation"),
            // The same SpreadsheetML c name also occurs in calculation
            // chains. Raw cell-table inventory still includes MC branches
            // discarded before extraction, including streamed worksheet rows.
            "c" if cell_table => Some("cells"),
            "f" if cell_table => Some("formulas"),
            "mergeCell" => Some("merged_ranges"),
            "definedName" => Some("defined_names"),
            "hyperlink" => Some("hyperlinks"),
            "comment" => Some("comments"),
            "calcPr" => Some("calculation_properties"),
            _ => None,
        };
        if let Some(feature) = extracted_feature {
            let consumed = features
                .get(feature)
                .is_some_and(|(_, parts)| parts.contains(part));
            let unselected_rules = has_alternatives && feature == "data_validation";
            if !consumed || unselected_rules {
                mark(features, feature, part, true);
            }
        }
    }
}

fn omitted_parts<'a>(
    package: &'a Package,
    sheet_parts: &BTreeSet<&'a str>,
    supported: &BTreeSet<String>,
    unavailable: &'a BTreeSet<String>,
    budget: &Budget<'_>,
) -> Result<BTreeSet<&'a str>, PackageError> {
    if sheet_parts.is_empty() && unavailable.is_empty() {
        return Ok(BTreeSet::new());
    }
    let graph: BTreeMap<_, _> = package.all_relationships().collect();
    let targets = |owner: &str| {
        graph
            .get(owner)
            .into_iter()
            .flat_map(|rels| rels.iter())
            .filter_map(|rel| rel.resolved_target.as_deref())
    };
    let roots: BTreeSet<_> = sheet_parts
        .iter()
        .copied()
        .chain(unavailable.iter().map(String::as_str))
        .filter(|part| !supported.contains(*part))
        .collect();
    let mut omitted = roots.clone();
    let mut pending: Vec<_> = roots.iter().copied().collect();
    while let Some(owner) = pending.pop() {
        budget.check_time()?;
        for target in targets(owner) {
            if !supported.contains(target) && omitted.insert(target) {
                pending.push(target);
            }
        }
    }
    // A part shared with a retained worksheet or workbook resource still has
    // an owner outside the omitted sheets. Keep it and its dependencies.
    for owner in graph.keys().filter(|owner| !omitted.contains(**owner)) {
        pending.extend(targets(owner));
    }
    while let Some(part) = pending.pop() {
        budget.check_time()?;
        if !roots.contains(part) && omitted.remove(part) {
            pending.extend(targets(part));
        }
    }
    omitted.retain(|part| !unavailable.contains(*part));
    Ok(omitted)
}

pub(super) fn inventory_package(
    package: &Package,
    supported: &BTreeSet<String>,
    inventoried_worksheets: &BTreeSet<String>,
    mut observed_worksheets: BTreeMap<String, extensions::ObservedPart>,
    unavailable_sheet_parts: &BTreeSet<String>,
    unselected_sheet_parts: &BTreeSet<&str>,
    budget: &mut Budget<'_>,
    features: &mut Features,
    workbook: &mut Workbook,
) -> Result<Vec<PackagePart>, PackageError> {
    let mut result = Vec::new();
    let mut chart_targets = BTreeSet::new();
    let core_properties_part =
        match core_properties::find_part(package, budget, &mut workbook.diagnostics, features)? {
            Some(part) if supported.contains(part) => {
                core_properties::report_unsupported(
                    part,
                    "Core properties target is already used as a workbook or worksheet part",
                    budget,
                    &mut workbook.diagnostics,
                    features,
                )?;
                None
            }
            part => part,
        };
    // Inventory relationships first so each target's PackagePart coverage
    // includes features identified independently of its path/content type.
    let omitted = omitted_parts(
        package,
        unselected_sheet_parts,
        supported,
        unavailable_sheet_parts,
        budget,
    )?;
    for (owner, relationships) in package.all_relationships() {
        if omitted.contains(owner)
            || (unavailable_sheet_parts.contains(owner) && !supported.contains(owner))
        {
            continue;
        }
        for rel in relationships {
            if budget.include_charts
                && standard_relationship(rel, "chart")
                && let Some(target) = rel.resolved_target.as_deref()
            {
                chart_targets.insert(target);
            }
            let kind = rel.relationship_type.rsplit('/').next().unwrap_or("");
            let feature = match kind {
                "vbaProject" | "vbsProject" | "xlMacrosheet" | "xlIntlMacrosheet" => Some("macros"),
                "chart" | "chartsheet" => Some("charts"),
                "drawing" | "image" | "vmlDrawing" | "oleObject" | "control" => Some("drawings"),
                "pivotTable" | "pivotCacheDefinition" | "pivotCacheRecords" => Some("pivot_tables"),
                "externalLink" | "externalLinkPath" => Some("external_references"),
                "table" => Some("tables"),
                "threadedComment" => Some("threaded_comments"),
                "person" => Some("people"),
                "calcChain" if standard_relationship(rel, "calcChain") => Some("calculation_chain"),
                _ => None,
            };
            if let Some(feature) = feature {
                let target = rel.resolved_target.as_deref().unwrap_or(owner);
                // A part that an extracted feature read in full is not
                // unsupported content.
                let consumer = match (feature, kind) {
                    ("threaded_comments" | "people", _) => Some(feature),
                    ("drawings", "image") => Some("images"),
                    _ => None,
                };
                let consumed = consumer.is_some_and(|consumer| {
                    features
                        .get(consumer)
                        .is_some_and(|(_, parts)| parts.contains(target))
                });
                if !consumed {
                    mark(features, feature, target, true);
                }
            }
            // Ordinary external hyperlinks are supported, not workbook references.
            if rel.target_mode == TargetMode::External && kind != "hyperlink" {
                mark(features, "external_references", owner, true);
            }
        }
    }
    for part in package.part_names() {
        budget.check_time()?;
        if omitted.contains(part) {
            result.push(PackagePart {
                path: copied(part, budget)?,
                content_type: copied_option(package.content_type(part), budget)?,
                size_bytes: package.part_size(part).unwrap_or(0),
                coverage: CoverageStatus::Unverified,
            });
            continue;
        }
        let lower = part.to_ascii_lowercase();
        let mut unsupported = false;
        let extracted_picture = features
            .get("images")
            .is_some_and(|(_, parts)| parts.contains(part));
        for (feature, present) in [
            (
                "macros",
                lower.contains("vbaproject")
                    || lower.contains("vbsproject")
                    || lower.contains("macrosheet"),
            ),
            (
                "charts",
                lower.contains("/charts/") || lower.contains("chartsheet"),
            ),
            (
                "drawings",
                lower.contains("/drawings/")
                    || (lower.contains("/media/") && !extracted_picture)
                    || lower.ends_with(".vml")
                    || lower.contains("/embeddings/"),
            ),
            ("pivot_tables", lower.contains("pivot")),
            ("external_references", lower.contains("externallink")),
            ("tables", lower.contains("/tables/")),
            ("calculation_chain", lower.ends_with("calcchain.xml")),
        ] {
            if present {
                mark(features, feature, part, true);
                unsupported = true;
            }
        }
        let content_type = package.content_type(part);
        let content_lower = content_type.unwrap_or("").to_ascii_lowercase();
        for (feature, present) in [
            (
                "macros",
                content_lower.contains("vbaproject")
                    || content_lower.contains("vbsproject")
                    || content_lower.contains("macrosheet"),
            ),
            ("charts", content_lower.contains("chart")),
            (
                "drawings",
                content_lower.contains("drawing")
                    || (content_lower.starts_with("image/") && !extracted_picture)
                    || content_lower.contains("oleobject"),
            ),
            ("pivot_tables", content_lower.contains("pivot")),
            (
                "external_references",
                content_lower.contains("externallink"),
            ),
            ("tables", content_lower.contains("spreadsheetml.table")),
            (
                "calculation_chain",
                content_lower.contains("spreadsheetml.calcchain+xml"),
            ),
            (
                "threaded_comments",
                content_lower.contains("threadedcomment") && !supported.contains(part),
            ),
            (
                "people",
                content_lower.contains("person+xml") && !supported.contains(part),
            ),
            (
                "comments",
                content_lower.contains("comments+xml") && !supported.contains(part),
            ),
            (
                "shared_strings",
                content_lower.contains("sharedstrings") && !supported.contains(part),
            ),
        ] {
            if present {
                mark(features, feature, part, true);
                unsupported = true;
            }
        }
        let is_vml = lower.ends_with(".vml")
            || content_type == Some("application/vnd.openxmlformats-officedocument.vmlDrawing");
        let is_core_properties = Some(part) == core_properties_part;
        let is_xml = is_core_properties
            || lower.ends_with(".xml")
            || lower.ends_with(".rels")
            || is_vml
            || content_type.is_some_and(|content_type| {
                content_type.ends_with("+xml") || content_type == "application/xml"
            });
        let presentation_part = !is_core_properties
            && (chart_targets.contains(part)
                || lower.contains("/charts/")
                || lower.contains("/theme/")
                || content_lower.contains("chart")
                || content_lower.contains("theme"));
        let extension_content = &mut workbook.extension_content;
        if let Some(observed) = is_xml.then(|| observed_worksheets.remove(part)).flatten() {
            // The worksheet's single extraction pass already observed these
            // bytes. Its extraction inventory and support status make the
            // reparsed document's remaining uses below inapplicable.
            debug_assert!(inventoried_worksheets.contains(part) && supported.contains(part));
            extensions::replay(observed, part, extension_content, budget, features)?;
            budget.check_time()?;
        } else if unavailable_sheet_parts.contains(part) && !supported.contains(part) {
            mark(features, "cells", part, true);
            unsupported = true;
        } else if budget.unavailable_optional_parts.contains(part) && !supported.contains(part) {
            unsupported = true;
        } else if is_xml && !presentation_part && !extracted_picture {
            let bytes = package.read_part(part)?;
            let prior_entries = extension_content.len();
            let document =
                match extensions::inventory(&bytes, part, extension_content, budget, features) {
                    Ok(document) => Some(document),
                    Err(PackageError::Xml(
                        error @ (XmlError::Malformed(_) | XmlError::Unsupported(_)),
                    )) if is_core_properties || core_properties::identified(part, content_type) => {
                        extension_content.truncate(prior_entries);
                        core_properties::report_unsupported(
                            part,
                            &error.to_string(),
                            budget,
                            &mut workbook.diagnostics,
                            features,
                        )?;
                        None
                    }
                    Err(PackageError::Xml(XmlError::Malformed(reason))) if is_vml => {
                        // Do not claim that the successfully parsed prefix is a complete
                        // tree. Accounting already spent on it remains conservative.
                        extension_content.truncate(prior_entries);
                        budget.metadata_item()?;
                        let hex_len = (bytes.len() as u64)
                            .checked_mul(2)
                            .ok_or_else(|| malformed("opaque VML size overflow"))?;
                        Limits::check(
                            "individual string bytes",
                            hex_len,
                            budget.limits.max_string_bytes,
                        )?;
                        Limits::check(
                            "decoded model text bytes",
                            budget.decoded_text.saturating_add(hex_len),
                            budget.limits.max_decoded_text_bytes,
                        )?;
                        let raw_hex = hex::encode(&bytes);
                        budget.text(&raw_hex)?;
                        workbook.opaque_extensions.push(OpaqueExtensionContent {
                            source_part: copied(part, budget)?,
                            content_type: copied_option(content_type, budget)?,
                            raw_hex,
                            reason: copied(&reason, budget)?,
                        });
                        mark(features, "opaque_extensions", part, false);
                        mark(features, "extensions", part, true);
                        unsupported = true;
                        None
                    }
                    Err(error) => return Err(error),
                };
            budget.check_time()?;
            if let Some(document) = document {
                if is_core_properties {
                    match core_properties::project(part, &document.root, budget) {
                        Ok(properties) => {
                            workbook.core_properties = Some(properties);
                            mark(features, "core_properties", part, false);
                        }
                        Err(PackageError::MalformedPackage(reason)) => {
                            core_properties::report_unsupported(
                                part,
                                &reason,
                                budget,
                                &mut workbook.diagnostics,
                                features,
                            )?;
                        }
                        Err(error) => return Err(error),
                    }
                }
                if !inventoried_worksheets.contains(part) {
                    inventory_xml(&document, part, features, budget);
                }
                if spreadsheet(&document.root) && !supported.contains(part) {
                    let feature = match document.root.local_name() {
                        "comments" => Some("comments"),
                        "sst" => Some("shared_strings"),
                        "worksheet" => Some("cells"),
                        "styleSheet" => Some("number_formats"),
                        _ => None,
                    };
                    if let Some(feature) = feature {
                        mark(features, feature, part, true);
                        unsupported = true;
                    }
                }
            }
        }
        if features.values().any(|(status, parts)| {
            *status == CoverageStatus::PresentButUnsupported && parts.contains(part)
        }) {
            unsupported = true;
        }
        let bookkeeping = part == "[Content_Types].xml"
            || lower.ends_with(".rels")
            || lower.starts_with("docprops/")
            || lower.contains("/theme/")
            || lower.contains("/printersettings/");
        let extracted =
            supported.contains(part) || (is_core_properties && workbook.core_properties.is_some());
        if !extracted && !bookkeeping && !unsupported {
            mark(features, "unrecognized_parts", part, true);
            unsupported = true;
        }
        result.push(PackagePart {
            path: copied(part, budget)?,
            content_type: copied_option(content_type, budget)?,
            size_bytes: package.part_size(part).unwrap_or(0),
            coverage: if unsupported {
                CoverageStatus::PresentButUnsupported
            } else if extracted || lower.ends_with(".rels") || part == "[Content_Types].xml" {
                CoverageStatus::Extracted
            } else {
                CoverageStatus::Unverified
            },
        });
    }
    Ok(result)
}
