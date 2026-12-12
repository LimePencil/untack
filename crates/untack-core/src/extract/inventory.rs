//! Coverage inventory for OOXML parts and raw XML features.

use super::{
    Budget, Features, REL_NS, SPREADSHEET_NS, STRICT_REL_NS, STRICT_SPREADSHEET_NS,
    StyledBlankRetention, cell_metadata, copied, copied_option, core_properties, extensions,
    malformed, mark, spreadsheet, standard_relationship, vendor_extensions,
};
use crate::limits::Limits;
use crate::model::{CoverageStatus, OpaqueExtensionContent, PackagePart, Workbook};
use crate::package::{Package, PackageError, TargetMode};
use crate::xml::{XmlDocument, XmlError, XmlNode, parse_xml, parse_xml_with_observer};
use std::collections::{BTreeMap, BTreeSet};

const MAX_SUMMARY_BYTES: u64 = 32 * 1024;
const MAX_STYLE_OBSERVATION_BYTES: usize = 32 * 1024;
const MACRO_SPREADSHEET_NS: &str = "http://schemas.microsoft.com/office/excel/2006/main";

#[derive(Default)]
pub(super) struct ObservedXmlParts {
    source_bytes: usize,
    summary_bytes: u64,
    style_observations: Option<(String, extensions::ObservedPart)>,
    plain_shared_strings: Option<Box<(String, ObservedXml)>>,
    parts: BTreeMap<String, ObservedXml>,
}

pub(super) struct CacheCharge {
    source_bytes: usize,
    inventory_bytes: u64,
    observations: Option<extensions::ObservedPart>,
}

struct ObservedXml {
    document: XmlDocument,
    has_normalized_text_escape: bool,
}

impl ObservedXmlParts {
    pub(super) fn remember_plain_shared_strings(
        &mut self,
        part: &str,
        source_bytes: usize,
        document: XmlDocument,
    ) {
        let namespace = document.root.namespace();
        // The raw sets include streamed records. This vocabulary and these
        // namespaces cannot contribute extension or cell metadata observations.
        if source_bytes < 256 * 1024
            || !matches!(namespace, Some(SPREADSHEET_NS | STRICT_SPREADSHEET_NS))
            || !document.root.children.is_empty()
            || !document.root.text.trim().is_empty()
            || document.namespace_uris.iter().any(|uri| {
                Some(uri.as_str()) != namespace && uri != "http://www.w3.org/XML/1998/namespace"
            })
            || document.raw_elements.iter().any(|(uri, name)| {
                uri.as_deref() != namespace || !matches!(name.as_str(), "sst" | "si" | "t")
            })
        {
            return;
        }
        let namespace_bytes: usize = document
            .namespace_uris
            .iter()
            .map(|uri| 3 * size_of::<String>() + 2 * uri.capacity())
            .sum();
        let element_bytes: usize = document
            .raw_elements
            .iter()
            .map(|(uri, name)| {
                3 * size_of::<(Option<String>, String)>()
                    + 2 * (name.capacity() + uri.as_ref().map_or(0, String::capacity))
            })
            .sum();
        if let Some(summary) =
            self.bounded_summary(part, document, (namespace_bytes + element_bytes) as u64)
        {
            self.plain_shared_strings = Some(Box::new((part.to_owned(), summary)));
        }
    }

    fn take(&mut self, part: &str) -> Option<ObservedXml> {
        if let Some(entry) = self.plain_shared_strings.take_if(|entry| entry.0 == part) {
            return Some(entry.1);
        }
        self.parts.remove(part)
    }

    fn parse(
        &self,
        bytes: &[u8],
        limits: &Limits,
        part: &str,
        capture: Capture,
    ) -> Result<(XmlDocument, Option<CacheCharge>), XmlError> {
        const MAX_CACHED_PARTS: usize = 2;
        const MIN_OBSERVED_SOURCE_BYTES: usize = 2 * 1024;
        const MAX_OBSERVED_SOURCE_BYTES: usize = 256 * 1024;
        if self.parts.len() >= MAX_CACHED_PARTS
            || bytes.len() < MIN_OBSERVED_SOURCE_BYTES
            || self.source_bytes.saturating_add(bytes.len()) > MAX_OBSERVED_SOURCE_BYTES
            || self.parts.contains_key(part)
        {
            return parse_xml(bytes, limits).map(|document| (document, None));
        }
        let mut remaining = MAX_STYLE_OBSERVATION_BYTES
            .min(2 * bytes.len())
            .saturating_sub(part.len());
        let mut observations = match capture {
            Capture::Styles
                if self.style_observations.is_none()
                    && bytes.len() <= MAX_STYLE_OBSERVATION_BYTES =>
            {
                Some(extensions::ObservedPart::default())
            }
            _ => None,
        };
        let mut cacheable = true;
        let (document, inventory_bytes) =
            parse_xml_with_observer(bytes, limits, |node, ancestors| {
                if cacheable {
                    cacheable = match &mut observations {
                        Some(observed) => observed.observe_bounded(node, ancestors, &mut remaining),
                        None => !extensions::has_observation(node, ancestors),
                    };
                    if !cacheable {
                        observations = None;
                    }
                }
            })?;
        let charge = CacheCharge {
            source_bytes: bytes.len(),
            inventory_bytes,
            observations: observations.filter(|observed| !observed.is_empty()),
        };
        Ok((document, cacheable.then_some(charge)))
    }

    pub(super) fn remember(
        &mut self,
        part: &str,
        document: XmlDocument,
        charge: Option<CacheCharge>,
    ) {
        let Some(charge) = charge else { return };
        let Some(summary) = self.bounded_summary(part, document, charge.inventory_bytes) else {
            return;
        };
        self.source_bytes = self.source_bytes.saturating_add(charge.source_bytes);
        if let Some(observations) = charge.observations {
            self.style_observations = Some((part.to_owned(), observations));
        }
        self.parts.insert(part.to_owned(), summary);
    }

    fn bounded_summary(
        &mut self,
        part: &str,
        mut document: XmlDocument,
        inventory_bytes: u64,
    ) -> Option<ObservedXml> {
        let summary_bytes = self
            .summary_bytes
            .saturating_add(inventory_bytes)
            .saturating_add(part.len() as u64)
            .saturating_add(3 * size_of::<(String, ObservedXml)>() as u64)
            .saturating_add(document.root.name.local_name.capacity() as u64)
            .saturating_add(
                document
                    .root
                    .name
                    .namespace
                    .as_ref()
                    .map_or(0, String::capacity) as u64,
            );
        if summary_bytes > MAX_SUMMARY_BYTES {
            return None;
        }
        // The raw count already sees all original element text. Only a
        // selected compatibility branch can introduce new text contexts.
        let has_normalized_text_escape = (document.ooxml_escape_contexts != 0
            || document.alternate_choices != 0
            || document.alternate_fallbacks != 0)
            && has_text_escape(&document.root);
        // Release retained attributes, text and children before caching.
        document.root.discard_content();
        self.summary_bytes = summary_bytes;
        Some(ObservedXml {
            document,
            has_normalized_text_escape,
        })
    }
}

pub(super) enum Capture {
    SummaryOnly,
    Styles,
}

pub(super) fn read_observed_xml(
    package: &Package,
    part: &str,
    budget: &Budget<'_>,
    capture: Capture,
) -> Result<(XmlDocument, Option<CacheCharge>), PackageError> {
    let (document, charge) = super::read_xml_part(package, part, budget, |bytes, limits| {
        budget
            .observed_xml_parts
            .parse(bytes, limits, part, capture)
    })?;
    // A raw style record must not displace a drawing in the shared cache.
    let charge = charge.filter(|charge| {
        charge.observations.is_none()
            || !package.all_relationships().any(|(_, relationships)| {
                relationships.iter().any(|rel| {
                    rel.target_mode == TargetMode::Internal
                        && rel.relationship_type.ends_with("/drawing")
                })
            })
    });
    Ok((document, charge))
}

fn has_text_escape(node: &XmlNode) -> bool {
    crate::xml::has_ooxml_escape(&node.text) || node.children.iter().any(has_text_escape)
}

pub(super) fn inventory_xml(
    document: &XmlDocument,
    part: &str,
    features: &mut Features,
    budget: &Budget<'_>,
) {
    inventory_with_text_escape(document, part, features, budget, || {
        has_text_escape(&document.root)
    });
}

fn inventory_with_text_escape(
    document: &XmlDocument,
    part: &str,
    features: &mut Features,
    budget: &Budget<'_>,
    has_normalized_text_escape: impl FnOnce() -> bool,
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
    if document.ooxml_escape_contexts > decoded_contexts || has_normalized_text_escape() {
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

pub(super) struct WorksheetInventory<'a> {
    pub inventoried: &'a BTreeSet<String>,
    pub observed: BTreeMap<String, extensions::ObservedPart>,
    pub unavailable: &'a BTreeSet<String>,
    pub unselected: &'a BTreeSet<&'a str>,
}

pub(super) fn inventory_package(
    package: &Package,
    supported: &BTreeSet<String>,
    sheets: WorksheetInventory<'_>,
    budget: &mut Budget<'_>,
    features: &mut Features,
    workbook: &mut Workbook,
) -> Result<Vec<PackagePart>, PackageError> {
    let WorksheetInventory {
        inventoried: inventoried_worksheets,
        observed: mut observed_worksheets,
        unavailable: unavailable_sheet_parts,
        unselected: unselected_sheet_parts,
    } = sheets;
    let mut observed_xml_parts = std::mem::take(&mut budget.observed_xml_parts);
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
            // These private snapshots expose coverage but do not return raw
            // extension records. Replay still validates and charges each record.
            let retention = if matches!(
                budget.styled_blanks,
                StyledBlankRetention::Inventory(_) | StyledBlankRetention::Range(_)
            ) {
                extensions::Retention::ChargeOnly
            } else {
                extensions::Retention::Materialize
            };
            extensions::replay(
                observed,
                part,
                extension_content,
                budget,
                features,
                retention,
            )?;
            budget.check_time()?;
        } else if unavailable_sheet_parts.contains(part) && !supported.contains(part) {
            mark(features, "cells", part, true);
            unsupported = true;
        } else if budget.unavailable_optional_parts.contains(part) && !supported.contains(part) {
            unsupported = true;
        } else if is_xml
            && !presentation_part
            && !extracted_picture
            && !is_core_properties
            && let Some(observed) = observed_xml_parts.take(part)
        {
            if let Some((_, observations)) = observed_xml_parts
                .style_observations
                .take_if(|(style_part, _)| style_part == part)
            {
                extensions::replay(
                    observations,
                    part,
                    extension_content,
                    budget,
                    features,
                    extensions::Retention::Materialize,
                )?;
            } else {
                super::remaining_xml_limits(budget)?;
            }
            budget.check_time()?;
            inventory_with_text_escape(&observed.document, part, features, budget, || {
                observed.has_normalized_text_escape
            });
            debug_assert!(supported.contains(part) || !spreadsheet(&observed.document.root));
        } else if is_xml
            && !presentation_part
            && !extracted_picture
            && !is_core_properties
            && package.opening_xml_has_empty_inventory(part)
        {
            super::remaining_xml_limits(budget)?;
            budget.check_time()?;
        } else if is_xml && !presentation_part && !extracted_picture {
            let bytes = package.read_part_bytes(part)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn eligible_xml(bytes: &[u8]) -> Vec<u8> {
        let mut xml = bytes.to_vec();
        xml.resize(2 * 1024, b' ');
        xml
    }

    #[test]
    fn plain_shared_string_summary_obeys_the_same_retention_budget() {
        let xml = format!(
            r#"<sst xmlns="{SPREADSHEET_NS}" note="{}"/>"#,
            "x".repeat(MAX_SUMMARY_BYTES as usize),
        );
        let limits = Limits::default();
        let document = || parse_xml(xml.as_bytes(), &limits).unwrap();
        let mut cache = ObservedXmlParts::default();
        let long_part = "x".repeat(MAX_SUMMARY_BYTES as usize);
        cache.remember_plain_shared_strings(&long_part, 256 * 1024, document());
        assert!(cache.take(&long_part).is_none());
        assert_eq!(cache.summary_bytes, 0);

        let part = "xl/sharedStrings.xml";
        cache.summary_bytes = MAX_SUMMARY_BYTES - part.len() as u64;
        cache.remember_plain_shared_strings(part, 256 * 1024, document());
        assert!(cache.take(part).is_none());

        cache.summary_bytes = 0;
        cache.remember_plain_shared_strings(part, 256 * 1024, document());
        assert!(cache.summary_bytes > part.len() as u64);
        assert!(cache.summary_bytes < MAX_SUMMARY_BYTES);
        let summary = cache.take(part).unwrap();
        assert!(summary.document.root.attributes.is_empty());
        assert_eq!(summary.document.namespace_uris.len(), 1);
        assert_eq!(summary.document.raw_elements.len(), 1);
    }

    #[test]
    fn cache_admits_two_eligible_parts_and_skips_cheap_or_oversized_parts() {
        let styles =
            br#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#;
        let drawing = br#"<wsDr xmlns="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"/>"#;
        let limits = Limits::default();
        let mut cache = ObservedXmlParts::default();
        for (part, xml) in [
            ("styles.xml", styles.as_slice()),
            ("drawing.xml", drawing.as_slice()),
        ] {
            let mut padded = eligible_xml(xml);
            let (_, charge) = cache
                .parse(&padded[..2047], &limits, part, Capture::SummaryOnly)
                .unwrap();
            assert!(charge.is_none());
            padded.resize(256 * 1024 + 1, b' ');
            let (_, charge) = cache
                .parse(&padded, &limits, part, Capture::SummaryOnly)
                .unwrap();
            assert!(charge.is_none());
            let (document, charge) = cache
                .parse(&padded[..2048], &limits, part, Capture::SummaryOnly)
                .unwrap();
            cache.remember(part, document, charge);
            assert!(cache.parts.contains_key(part));
        }
        let (_, charge) = cache
            .parse(
                &eligible_xml(drawing),
                &limits,
                "another-drawing.xml",
                Capture::SummaryOnly,
            )
            .unwrap();
        assert!(charge.is_none());
    }

    #[test]
    fn cache_rejects_inventory_above_the_aggregate_summary_limit() {
        let mut xml = format!(r#"<styleSheet xmlns="{SPREADSHEET_NS}">"#);
        for index in 0..700 {
            xml.push_str(&format!("<tag{index}/>"));
        }
        xml.push_str("</styleSheet>");

        let part = "styles.xml";
        let mut cache = ObservedXmlParts::default();
        let (document, charge) = cache
            .parse(xml.as_bytes(), &Limits::default(), part, Capture::Styles)
            .unwrap();
        assert!(charge.is_some());
        cache.remember(part, document, charge);
        assert!(cache.parts.is_empty());
    }

    #[test]
    fn cached_styles_preserve_raw_coverage_of_decorative_compatibility_content() {
        let bytes =
            br#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
            xmlns:s="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
            xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">
            <fonts><font>_x<mc:AlternateContent>
                <mc:Choice Requires="s">0041_</mc:Choice>
                <mc:Fallback><x:data xmlns:x="urn:alternate">raw</x:data></mc:Fallback>
            </mc:AlternateContent></font></fonts>
        </styleSheet>"#;
        let bytes = eligible_xml(bytes);
        let part = "xl/styles.xml";
        let limits = Limits::default();
        let mut baseline_budget = Budget::new(&limits, Instant::now());
        let mut baseline_extensions = Vec::new();
        let mut baseline_features = Features::new();
        let document = extensions::inventory(
            &bytes,
            part,
            &mut baseline_extensions,
            &mut baseline_budget,
            &mut baseline_features,
        )
        .unwrap();
        assert!(baseline_extensions.is_empty());
        inventory_xml(&document, part, &mut baseline_features, &baseline_budget);

        let mut cached = ObservedXmlParts::default();
        let (document, charge) = cached
            .parse(&bytes, &limits, part, Capture::SummaryOnly)
            .unwrap();
        cached.remember(part, document, charge);
        let observed = cached.parts.remove(part).unwrap();
        assert_eq!(observed.document.ooxml_escape_contexts, 0);
        assert!(observed.has_normalized_text_escape);
        let mut features = Features::new();
        inventory_with_text_escape(
            &observed.document,
            part,
            &mut features,
            &baseline_budget,
            || observed.has_normalized_text_escape,
        );
        assert_eq!(features, baseline_features);
    }

    #[test]
    fn styles_skip_capture_when_a_single_observation_exceeds_the_allowance() {
        let styles = format!(
            r#"<styleSheet xmlns="{SPREADSHEET_NS}" xmlns:v="urn:vendor"><v:large value="{}"/></styleSheet>"#,
            "x".repeat(MAX_STYLE_OBSERVATION_BYTES),
        );
        let part = "xl/styles.xml";
        let limits = Limits::default();
        let mut cache = ObservedXmlParts::default();
        let (document, charge) = cache
            .parse(styles.as_bytes(), &limits, part, Capture::Styles)
            .unwrap();
        cache.remember(part, document, charge);
        assert!(cache.parts.is_empty());
        assert!(cache.style_observations.is_none());

        let mut records = Vec::new();
        extensions::inventory(
            styles.as_bytes(),
            part,
            &mut records,
            &mut Budget::new(&limits, Instant::now()),
            &mut Features::new(),
        )
        .unwrap();
        assert_eq!(
            records[0].element.attributes[0].value.len(),
            MAX_STYLE_OBSERVATION_BYTES
        );
    }

    #[test]
    fn observed_styles_leave_the_shared_cache_available_to_drawings() {
        use std::io::{Cursor, Write};
        use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

        let fixtures: &[(&[u8], bool)] = &[
            (
                include_bytes!("../../../../fixtures/synthetic/settlement.cell"),
                true,
            ),
            (
                include_bytes!("../../../../fixtures/hancell/pictures-modern.cell"),
                false,
            ),
        ];
        let part = "xl/styles.xml";
        let styles = eligible_xml(
            format!(
                r#"<styleSheet xmlns="{SPREADSHEET_NS}" xmlns:v="urn:vendor" v:label="saved"/>"#
            )
            .as_bytes(),
        );
        let limits = Limits::default();
        for &(bytes, admit_observations) in fixtures {
            let mut original = ZipArchive::new(Cursor::new(bytes)).unwrap();
            let mut modified = ZipWriter::new(Cursor::new(Vec::new()));
            for i in 0..original.len() {
                let mut file = original.by_index(i).unwrap();
                let name = file.name().unwrap();
                modified
                    .start_file(name.as_ref(), SimpleFileOptions::default())
                    .unwrap();
                if name == part {
                    modified.write_all(&styles).unwrap();
                } else {
                    std::io::copy(&mut file, &mut modified).unwrap();
                }
            }
            let package =
                Package::from_bytes(modified.finish().unwrap().into_inner(), &limits).unwrap();
            let budget = Budget::new(&limits, Instant::now());
            let (_, charge) = read_observed_xml(&package, part, &budget, Capture::Styles).unwrap();
            assert_eq!(charge.is_some(), admit_observations);
        }
    }

    #[test]
    fn small_styles_with_many_raw_records_fall_back_to_package_inventory() {
        let part = "xl/styles.xml";
        let styles = format!(
            r#"<styleSheet xmlns="{SPREADSHEET_NS}" xmlns:v="urn:vendor">{}</styleSheet>"#,
            "<v:x/>".repeat(32),
        );
        let bytes = eligible_xml(styles.as_bytes());
        let limits = Limits::default();
        let cache = ObservedXmlParts::default();
        let (_, charge) = cache.parse(&bytes, &limits, part, Capture::Styles).unwrap();
        assert!(charge.is_none());
        let mut records = Vec::new();
        extensions::inventory(
            &bytes,
            part,
            &mut records,
            &mut Budget::new(&limits, Instant::now()),
            &mut Features::new(),
        )
        .unwrap();
        assert_eq!(records.len(), 32);
    }

    #[test]
    fn charge_only_replay_matches_materialized_budget_and_coverage() {
        let bytes = format!(
            r#"<worksheet xmlns="{SPREADSHEET_NS}" xmlns:v="urn:outer"><sheetData><row v:flag="row"><v:foreign xmlns:v="urn:inner">before<v:child/>after</v:foreign><c cm="1" v:ref="saved"/></row></sheetData></worksheet>"#,
        );
        let part = "xl/worksheets/sheet1.xml";
        let observe = || {
            let mut observed = extensions::ObservedPart::default();
            crate::xml::parse_xml_inventory_with_observer::<XmlError>(
                bytes.as_bytes(),
                &Limits::default(),
                |node, ancestors| {
                    observed.observe(node, ancestors);
                    Ok(())
                },
            )
            .unwrap();
            observed
        };
        for (metadata, text) in [(1024, 4096), (8, 4096), (1024, 100), (8, 100)] {
            let limits = Limits {
                max_metadata_items: metadata,
                max_decoded_text_bytes: text,
                ..Limits::default()
            };
            let mut full_budget = Budget::new(&limits, Instant::now());
            let mut full_features = Features::new();
            let mut full_records = Vec::new();
            let full = extensions::replay(
                observe(),
                part,
                &mut full_records,
                &mut full_budget,
                &mut full_features,
                extensions::Retention::Materialize,
            );
            let mut charge_budget = Budget::new(&limits, Instant::now());
            let mut charge_features = Features::new();
            let mut charge_records = Vec::new();
            let charged = extensions::replay(
                observe(),
                part,
                &mut charge_records,
                &mut charge_budget,
                &mut charge_features,
                extensions::Retention::ChargeOnly,
            );
            assert_eq!(
                full.err().map(|error| error.to_string()),
                charged.err().map(|error| error.to_string()),
            );
            assert_eq!(charge_budget.metadata_items, full_budget.metadata_items);
            assert_eq!(charge_budget.decoded_text, full_budget.decoded_text);
            assert_eq!(charge_features, full_features);
            assert!(charge_records.is_empty());
            if metadata == 1024 && text == 4096 {
                assert_eq!(full_records.len(), 3);
                assert!(full_records.windows(2).all(
                    |records| records[0].source_element_index < records[1].source_element_index
                ));
                assert_eq!(full_records[1].namespace_bindings["v"], "urn:inner");
            }
        }
    }

    #[test]
    fn replay_preserves_styles_observation_error_and_model_charges() {
        let styles = format!(
            r#"<styleSheet xmlns="{SPREADSHEET_NS}" xmlns:v="urn:vendor"><v:element>saved</v:element><c cm="1" v:ref="saved"/></styleSheet>"#,
        );
        let bytes = eligible_xml(styles.as_bytes());
        let part = "xl/styles.xml";
        let limits = Limits {
            max_metadata_items: 8,
            ..Limits::default()
        };
        let mut cache = ObservedXmlParts::default();
        let (document, charge) = cache.parse(&bytes, &limits, part, Capture::Styles).unwrap();
        cache.remember(part, document, charge);
        let (style_part, observations) = cache.style_observations.unwrap();
        assert_eq!(style_part, part);
        let mut replay_records = Vec::new();
        let mut replay_features = Features::new();
        let mut replay_budget = Budget::new(&limits, Instant::now());
        let replay_error = extensions::replay(
            observations,
            part,
            &mut replay_records,
            &mut replay_budget,
            &mut replay_features,
            extensions::Retention::Materialize,
        )
        .unwrap_err();

        let mut original_records = Vec::new();
        let mut original_features = Features::new();
        let mut original_budget = Budget::new(&limits, Instant::now());
        let original_error = extensions::inventory(
            &bytes,
            part,
            &mut original_records,
            &mut original_budget,
            &mut original_features,
        )
        .unwrap_err();
        assert!(matches!(replay_error, PackageError::Limit(ref error)
            if error.resource == "metadata items"));
        assert_eq!(replay_error.to_string(), original_error.to_string());
        assert_eq!(replay_records, original_records);
        assert_eq!(replay_features, original_features);
        assert_eq!(replay_budget.metadata_items, original_budget.metadata_items);
        assert_eq!(replay_budget.decoded_text, original_budget.decoded_text);

        let xml_limited = Limits {
            max_xml_nodes: 2,
            ..limits
        };
        let error = ObservedXmlParts::default()
            .parse(&bytes, &xml_limited, part, Capture::Styles)
            .err()
            .unwrap();
        assert!(matches!(error, XmlError::Limit(error) if error.resource == "XML nodes"));
    }

    #[test]
    fn extension_evidence_defers_to_package_inventory_and_its_limits() {
        for evidence in [
            r#"<extLst><ext xmlns:v="urn:vendor"><v:data>raw</v:data></ext></extLst>"#,
            r#"<c cm="1"/>"#,
        ] {
            let xml = format!(r#"<styleSheet xmlns="{SPREADSHEET_NS}">{evidence}</styleSheet>"#);
            let part = "xl/styles.xml";
            let mut cached = ObservedXmlParts::default();
            let (document, charge) = cached
                .parse(
                    &eligible_xml(xml.as_bytes()),
                    &Limits::default(),
                    part,
                    Capture::SummaryOnly,
                )
                .unwrap();
            cached.remember(part, document, charge);
            assert!(!cached.parts.contains_key(part));
        }
        let limits = Limits {
            max_metadata_items: 0,
            ..Limits::default()
        };
        let part = "xl/drawings/drawing.xml";
        let bytes =
            br#"<wsDr xmlns="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing">
            <v:extension xmlns:v="urn:vendor">raw</v:extension>
        </wsDr>"#;
        let bytes = eligible_xml(bytes);
        let cached = ObservedXmlParts::default();
        let (_, charge) = cached
            .parse(&bytes, &limits, part, Capture::SummaryOnly)
            .unwrap();
        assert!(charge.is_none());
        let error = extensions::inventory(
            &bytes,
            part,
            &mut Vec::new(),
            &mut Budget::new(&limits, Instant::now()),
            &mut Features::new(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("metadata items"));
    }
}
