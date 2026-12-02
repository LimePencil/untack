//! Source extension subtrees, excluding decorative formatting.
use super::*;
use crate::xml::{XmlName, parse_xml_inventory_with_observer};
use std::rc::Rc;

const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const XMLNS: &str = "http://www.w3.org/2000/xmlns/";
const XML2003: &str = "urn:schemas-microsoft-com:office:spreadsheet";
const HTML40: &str = "http://www.w3.org/TR/REC-html40";
const XHTML: &str = "http://www.w3.org/1999/xhtml";
const VML: &str = "urn:schemas-microsoft-com:vml";

fn drawing_text_namespace(namespace: Option<&str>) -> bool {
    matches!(
        namespace,
        Some(
            "http://schemas.openxmlformats.org/drawingml/2006/main"
                | "http://purl.oclc.org/ooxml/drawingml/main"
                | "http://schemas.openxmlformats.org/drawingml/2006/3/main"
        )
    )
}

pub(super) fn decoration(node: &XmlNode) -> bool {
    let namespace = node.namespace();
    if namespace == Some(VML) {
        return matches!(node.local_name(), "fill" | "stroke" | "shadow");
    }
    if namespace == Some(XML2003) {
        return matches!(
            node.local_name(),
            "Font" | "Interior" | "Borders" | "Alignment"
        );
    }
    if crate::xml::is_spreadsheet_namespace(namespace)
        || namespace == Some("http://schemas.microsoft.com/office/spreadsheetml/2009/9/main")
    {
        return matches!(
            node.local_name(),
            "fonts"
                | "font"
                | "fills"
                | "fill"
                | "borders"
                | "border"
                | "alignment"
                | "tabColor"
                | "colors"
                | "dxfs"
                | "rPr"
                | "tableStyles"
                | "tableStyleInfo"
                | "pivotTableStyleInfo"
                | "formats"
                | "chartFormats"
                | "conditionalFormats"
                | "conditionalFormatting"
                | "conditionalFormattings"
                | "sparklineGroup"
                | "sparklineGroups"
        );
    }
    if drawing_text_namespace(namespace)
        && matches!(
            node.local_name(),
            "bodyPr"
                | "buFont"
                | "buFontTx"
                | "buClr"
                | "buClrTx"
                | "buSzPct"
                | "buSzPts"
                | "buSzTx"
                | "lnSpc"
                | "spcBef"
                | "spcAft"
                | "tabLst"
        )
    {
        return true;
    }
    if matches!(
        namespace,
        Some(
            "http://schemas.openxmlformats.org/drawingml/2006/main"
                | "http://purl.oclc.org/ooxml/drawingml/main"
                | "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"
                | "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing"
                | "http://schemas.openxmlformats.org/drawingml/2006/3/main"
                | "http://schemas.openxmlformats.org/drawingml/2006/3/spreadsheetDrawing"
        )
    ) {
        return matches!(
            node.local_name(),
            "spPr" | "grpSpPr" | "style" | "rPr" | "defRPr" | "endParaRPr"
        );
    }
    false
}

/// Display sizing never establishes stored coordinates or visibility. Match
/// both the element and attribute namespace so foreign metadata stays intact.
fn sizing_attribute(node: &XmlNode, attribute: &XmlName) -> bool {
    if crate::xml::is_spreadsheet_namespace(node.namespace()) && attribute.namespace.is_none() {
        return match node.local_name() {
            "row" => matches!(
                attribute.local_name.as_str(),
                "ht" | "customHeight" | "thickTop" | "thickBot"
            ),
            "col" => matches!(
                attribute.local_name.as_str(),
                "width" | "customWidth" | "bestFit"
            ),
            "sheetFormatPr" => matches!(
                attribute.local_name.as_str(),
                "baseColWidth"
                    | "defaultColWidth"
                    | "defaultRowHeight"
                    | "customHeight"
                    | "thickTop"
                    | "thickBottom"
            ),
            _ => false,
        };
    }
    if node.namespace() == Some(XML2003)
        && matches!(attribute.namespace.as_deref(), None | Some(XML2003))
    {
        return match node.local_name() {
            "Row" => matches!(attribute.local_name.as_str(), "Height" | "AutoFitHeight"),
            "Column" => matches!(attribute.local_name.as_str(), "Width" | "AutoFitWidth"),
            "Table" => matches!(
                attribute.local_name.as_str(),
                "DefaultRowHeight" | "DefaultColumnWidth"
            ),
            _ => false,
        };
    }
    false
}

/// Pivot content and explicit numeric formats remain; visual presets, font
/// flags and colors do not. Foreign names never match this projection.
fn pivot_style_attribute(node: &XmlNode, attribute: &XmlName) -> bool {
    if !crate::xml::is_spreadsheet_namespace(node.namespace()) || attribute.namespace.is_some() {
        return false;
    }
    match node.local_name() {
        "pivotTableDefinition" => matches!(
            attribute.local_name.as_str(),
            "autoFormatId"
                | "useAutoFormatting"
                | "applyBorderFormats"
                | "applyFontFormats"
                | "applyPatternFormats"
                | "applyAlignmentFormats"
                | "applyWidthHeightFormats"
                | "pageStyle"
                | "pivotTableStyle"
                | "vacatedStyle"
                | "preserveFormatting"
                | "chartFormat"
        ),
        // OLAP item u is unused, while un is underline. Keep c (caption), f
        // (calculated), cp (property count) and in (server number-format index).
        "n" | "s" | "e" => matches!(
            attribute.local_name.as_str(),
            "b" | "bc" | "fc" | "i" | "st" | "un"
        ),
        _ => false,
    }
}

fn decorative_attribute(node: &XmlNode, attribute: &XmlName, in_vml: bool) -> bool {
    if formatting_attribute(node, attribute) {
        return true;
    }
    if node.namespace() == Some(VML)
        && (attribute.namespace.is_none() || attribute.namespace.as_deref() == Some(VML))
        && matches!(
            attribute.local_name.as_str(),
            "style"
                | "fillcolor"
                | "filled"
                | "strokecolor"
                | "stroked"
                | "strokeweight"
                | "opacity"
        )
    {
        return true;
    }
    if crate::xml::is_spreadsheet_namespace(node.namespace())
        && node.local_name() == "phoneticPr"
        && attribute.namespace.is_none()
        && matches!(attribute.local_name.as_str(), "fontId" | "alignment")
    {
        return true;
    }
    // HTML font wrappers can contain cell/comment text. Keep their structure
    // and text, but omit presentation attributes without matching foreign names.
    let html = matches!(node.namespace(), Some(HTML40 | XHTML))
        || (in_vml
            && node.namespace().is_none()
            && matches!(
                node.local_name().to_ascii_lowercase().as_str(),
                "body" | "div" | "span" | "font" | "b" | "i" | "u" | "p" | "table" | "tr" | "td"
            ));
    html && (attribute.namespace.is_none() || attribute.namespace.as_deref() == node.namespace())
        && matches!(
            attribute.local_name.to_ascii_lowercase().as_str(),
            "style" | "color" | "bgcolor" | "face" | "size" | "align" | "valign"
        )
}

/// Generic evidence must obey the same content-only projection as typed
/// styles. Number formats, protection, list levels and reading order remain.
pub(super) fn formatting_attribute(node: &XmlNode, attribute: &XmlName) -> bool {
    if sizing_attribute(node, attribute) || pivot_style_attribute(node, attribute) {
        return true;
    }
    if attribute.namespace.is_some() {
        return false;
    }
    if crate::xml::is_spreadsheet_namespace(node.namespace()) && node.local_name() == "xf" {
        return matches!(
            attribute.local_name.as_str(),
            "fontId"
                | "fillId"
                | "borderId"
                | "applyFont"
                | "applyFill"
                | "applyBorder"
                | "applyAlignment"
        );
    }
    drawing_text_namespace(node.namespace())
        && matches!(
            node.local_name(),
            "pPr"
                | "defPPr"
                | "lvl1pPr"
                | "lvl2pPr"
                | "lvl3pPr"
                | "lvl4pPr"
                | "lvl5pPr"
                | "lvl6pPr"
                | "lvl7pPr"
                | "lvl8pPr"
                | "lvl9pPr"
        )
        && matches!(
            attribute.local_name.as_str(),
            "marL"
                | "marR"
                | "indent"
                | "algn"
                | "defTabSz"
                | "fontAlgn"
                | "eaLnBrk"
                | "latinLnBrk"
                | "hangingPunct"
        )
}

fn core_namespace(namespace: Option<&str>) -> bool {
    if crate::xml::is_spreadsheet_namespace(namespace) {
        return true;
    }
    matches!(
        namespace,
        Some(
            REL_NS
                | STRICT_REL_NS
                | "http://schemas.openxmlformats.org/drawingml/2006/main"
                | "http://purl.oclc.org/ooxml/drawingml/main"
                | "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"
                | "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing"
                | "http://schemas.openxmlformats.org/drawingml/2006/chart"
                | "http://purl.oclc.org/ooxml/drawingml/chart"
                | "http://schemas.openxmlformats.org/package/2006/relationships"
                | "http://schemas.openxmlformats.org/package/2006/content-types"
                | "http://schemas.openxmlformats.org/package/2006/metadata/core-properties"
                | "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"
                | "http://purl.oclc.org/ooxml/officeDocument/extendedProperties"
                | "http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"
                | "http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"
                | "http://purl.org/dc/elements/1.1/"
                | "http://purl.org/dc/terms/"
                | "http://purl.org/dc/dcmitype/"
                | "http://www.w3.org/2001/XMLSchema-instance"
                | "http://www.w3.org/2001/XMLSchema"
                | "http://www.w3.org/XML/1998/namespace"
                | XMLNS
        )
    )
}

fn extension_root(node: &XmlNode) -> bool {
    node.local_name() == "extLst"
        || node.is(MC, "AlternateContent")
        || (!core_namespace(node.namespace()) && node.namespace() != Some(MC))
}

fn extension_attribute(name: &XmlName) -> bool {
    name.namespace.is_some() && !core_namespace(name.namespace.as_deref())
}

fn inside_decoration(node: &XmlNode, ancestors: &[XmlNode]) -> bool {
    decoration(node) || ancestors.iter().any(decoration)
}

#[derive(Clone, Copy)]
pub(super) enum Retention {
    Materialize,
    ChargeOnly,
}

fn model_text(
    value: &str,
    budget: &mut Budget<'_>,
    retention: Retention,
) -> Result<String, PackageError> {
    if matches!(retention, Retention::Materialize) {
        copied(value, budget)
    } else {
        budget.text(value)?;
        Ok(String::new())
    }
}

fn name(
    value: &XmlName,
    budget: &mut Budget<'_>,
    retention: Retention,
) -> Result<ExtensionName, PackageError> {
    budget.metadata_item()?;
    Ok(ExtensionName {
        namespace: value
            .namespace
            .as_deref()
            .map(|namespace| model_text(namespace, budget, retention))
            .transpose()?,
        local_name: model_text(&value.local_name, budget, retention)?,
    })
}

fn element(
    node: &XmlNode,
    attributes_only: bool,
    in_vml: bool,
    budget: &mut Budget<'_>,
    retention: Retention,
) -> Result<ExtensionElement, PackageError> {
    let in_vml = in_vml || node.namespace() == Some(VML);
    budget.metadata_item()?;
    let mut attributes = Vec::new();
    for attribute in &node.attributes {
        if decorative_attribute(node, &attribute.name, in_vml) {
            continue;
        }
        if attributes_only && !extension_attribute(&attribute.name) {
            continue;
        }
        budget.metadata_item()?;
        let attribute = ExtensionAttribute {
            name: name(&attribute.name, budget, retention)?,
            value: model_text(&attribute.value, budget, retention)?,
        };
        if matches!(retention, Retention::Materialize) {
            attributes.push(attribute);
        }
    }
    let mut text_segments = Vec::new();
    let mut child_elements = Vec::new();
    if !attributes_only {
        // Mixed text offsets index retained children, not omitted style nodes.
        let mut retained_prefix = vec![0usize];
        for child in &node.children {
            retained_prefix.push(retained_prefix.last().unwrap() + usize::from(!decoration(child)));
        }
        for (before_child, text) in node.text_segments() {
            budget.metadata_item()?;
            let segment = ExtensionTextSegment {
                before_child: u32::try_from(retained_prefix[before_child])
                    .map_err(|_| malformed("extension child index overflow"))?,
                text: model_text(text, budget, retention)?,
            };
            if matches!(retention, Retention::Materialize) {
                text_segments.push(segment);
            }
        }
        for child in &node.children {
            if !decoration(child) {
                let child = element(child, false, in_vml, budget, retention)?;
                if matches!(retention, Retention::Materialize) {
                    child_elements.push(child);
                }
            }
        }
    }
    Ok(ExtensionElement {
        name: name(&node.name, budget, retention)?,
        attributes,
        text_segments,
        children: child_elements,
    })
}

/// Copy one raw extension observation into the model. `ancestors` are the
/// open elements from the root through the original parent.
#[inline(never)]
fn record<A: std::borrow::Borrow<XmlNode>>(
    node: &XmlNode,
    ancestors: &[A],
    kind: ExtensionContentKind,
    part: &str,
    output: &mut Vec<ExtensionContent>,
    budget: &mut Budget<'_>,
    retention: Retention,
) -> Result<(), PackageError> {
    budget.metadata_item()?;
    let mut namespace_bindings = BTreeMap::<String, &str>::new();
    for ancestor in ancestors
        .iter()
        .map(|ancestor| ancestor.borrow())
        .chain(std::iter::once(node))
    {
        for attr in &ancestor.attributes {
            let prefix = if attr.name.namespace.as_deref() == Some(XMLNS) {
                Some(attr.name.local_name.as_str())
            } else if attr.name.namespace.is_none() && attr.name.local_name == "xmlns" {
                Some("")
            } else {
                None
            };
            if let Some(prefix) = prefix {
                namespace_bindings.insert(prefix.to_owned(), &attr.value);
            }
        }
    }
    let mut bindings = BTreeMap::new();
    for (prefix, value) in namespace_bindings {
        budget.metadata_item()?;
        let prefix = model_text(&prefix, budget, retention)?;
        let value = model_text(value, budget, retention)?;
        if matches!(retention, Retention::Materialize) {
            bindings.insert(prefix, value);
        }
    }
    let source_part = model_text(part, budget, retention)?;
    let mut ancestor_names = Vec::new();
    for ancestor in ancestors {
        let name = name(&ancestor.borrow().name, budget, retention)?;
        if matches!(retention, Retention::Materialize) {
            ancestor_names.push(name);
        }
    }
    let element = element(
        node,
        kind == ExtensionContentKind::Attributes,
        ancestors
            .iter()
            .any(|node| node.borrow().namespace() == Some(VML)),
        budget,
        retention,
    )?;
    if matches!(retention, Retention::Materialize) {
        output.push(ExtensionContent {
            source_part,
            source_element_index: node.source_element_index(),
            ancestors: ancestor_names,
            namespace_bindings: bindings,
            kind,
            element,
        });
    }
    Ok(())
}

fn content_kind(node: &XmlNode, ancestors: &[XmlNode]) -> Option<ExtensionContentKind> {
    let kind = if extension_root(node) {
        ExtensionContentKind::Element
    } else if node
        .attributes
        .iter()
        .any(|attr| extension_attribute(&attr.name))
    {
        ExtensionContentKind::Attributes
    } else {
        return None;
    };
    (!ancestors.iter().any(extension_root)).then_some(kind)
}

fn observation(
    node: &XmlNode,
    ancestors: &[XmlNode],
) -> (Option<bool>, Option<ExtensionContentKind>) {
    let alternatives = cell_metadata::reference_alternatives(node, ancestors);
    let kind = content_kind(node, ancestors);
    if (alternatives.is_some() || kind.is_some()) && inside_decoration(node, ancestors) {
        return (None, None);
    }
    (alternatives, kind)
}

pub(super) fn has_observation(node: &XmlNode, ancestors: &[XmlNode]) -> bool {
    let (alternatives, kind) = observation(node, ancestors);
    alternatives.is_some() || kind.is_some()
}

/// Called once per original XML part. The observer sees raw MC branches before
/// selection and sees extension nodes inside rows before streaming releases them.
pub(super) fn inventory(
    bytes: &[u8],
    part: &str,
    output: &mut Vec<ExtensionContent>,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<XmlDocument, PackageError> {
    let limits = remaining_xml_limits(budget)?;
    let before = output.len();
    let result = parse_xml_inventory_with_observer(bytes, &limits, |node, ancestors| {
        let (alternatives, kind) = observation(node, ancestors);
        if let Some(alternatives) = alternatives {
            cell_metadata::mark_reference(part, alternatives, features);
        }
        match kind {
            Some(kind) => record(
                node,
                ancestors,
                kind,
                part,
                output,
                budget,
                Retention::Materialize,
            ),
            None => Ok(()),
        }
    })
    .map_err(|error| global_time_error(error, budget))?;
    finish(part, before, output, budget, features)?;
    Ok(result)
}

fn finish(
    part: &str,
    before: usize,
    output: &mut [ExtensionContent],
    budget: &Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    output[before..].sort_unstable_by_key(|entry| entry.source_element_index);
    budget.check_time()?;
    if output.len() != before {
        mark(features, "extension_content", part, false);
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct ObservedPart {
    /// Present when a cell references metadata; true if any such cell lies
    /// inside a compatibility alternative.
    metadata_alternatives: Option<bool>,
    extensions: Vec<ObservedExtension>,
    row_runs: Vec<RowRun>,
    // Shallow copies of the currently open ancestors, shared between nodes.
    ancestors: Vec<Rc<XmlNode>>,
}

struct ObservedExtension {
    node: XmlNode,
    ancestors: Vec<Rc<XmlNode>>,
    kind: ExtensionContentKind,
}

struct RowRun {
    first_ordinal: u64,
    later_ordinals: Vec<u64>,
}

impl ObservedPart {
    pub(super) fn is_empty(&self) -> bool {
        self.metadata_alternatives.is_none() && self.extensions.is_empty()
    }

    #[cfg(test)]
    pub(super) fn observe(&mut self, node: &XmlNode, ancestors: &[XmlNode]) {
        let (alternatives, kind) = observation(node, ancestors);
        self.save(node, ancestors, alternatives, kind);
    }

    pub(super) fn observe_repeated_rows(&mut self, node: &XmlNode, ancestors: &[XmlNode]) {
        let (alternatives, kind) = observation(node, ancestors);
        // An observed descendant precedes its row in raw postorder, but
        // sorts after it by source ordinal. Such a row cannot start a run.
        if alternatives.is_none()
            && kind == Some(ExtensionContentKind::Attributes)
            && node.local_name() == "row"
            && spreadsheet(node)
            && let [root, sheet_data] = ancestors
            && root.local_name() == "worksheet"
            && sheet_data.local_name() == "sheetData"
            && root.namespace() == node.namespace()
            && sheet_data.namespace() == node.namespace()
            && let Some((previous, earlier)) = self.extensions.split_last()
            && earlier.last().is_none_or(|earlier| {
                earlier.node.source_element_index() < previous.node.source_element_index()
            })
            && previous.kind == ExtensionContentKind::Attributes
            && previous.node.name == node.name
            && previous.ancestors.len() == ancestors.len()
            && previous
                .ancestors
                .iter()
                .zip(ancestors)
                .all(|(saved, current)| {
                    saved.source_element_index() == current.source_element_index()
                })
            // Bound the template scan by the incoming row's attribute count.
            && previous.node.attributes.len() <= node.attributes.len()
            && row_attribute_signature(&previous.node).eq(row_attribute_signature(node))
        {
            let first_ordinal = previous.node.source_element_index();
            let ordinal = node.source_element_index();
            if let Some(run) = self
                .row_runs
                .last_mut()
                .filter(|run| run.first_ordinal == first_ordinal)
            {
                run.later_ordinals.push(ordinal);
            } else {
                self.row_runs.push(RowRun {
                    first_ordinal,
                    later_ordinals: vec![ordinal],
                });
            }
            return;
        }
        self.save(node, ancestors, alternatives, kind);
    }

    pub(super) fn observe_bounded(
        &mut self,
        node: &XmlNode,
        ancestors: &[XmlNode],
        remaining: &mut usize,
    ) -> bool {
        let (alternatives, kind) = observation(node, ancestors);
        if let Some(kind) = kind {
            let shared_ancestors = ancestors
                .iter()
                .zip(&self.ancestors)
                .take_while(|(ancestor, cached)| {
                    ancestor.source_element_index() == cached.source_element_index()
                })
                .count();
            let record_slots = if self.extensions.is_empty() { 4 } else { 2 };
            let record_bytes = record_slots * size_of::<ObservedExtension>()
                + node.cloned_content_bytes(kind == ExtensionContentKind::Element);
            let pointers = ancestors.len() * size_of::<Rc<XmlNode>>();
            let new_ancestors = ancestors[shared_ancestors..]
                .iter()
                .map(|ancestor| {
                    let rc_header = 2 * size_of::<usize>();
                    let reserved_pointers = 4 * size_of::<Rc<XmlNode>>();
                    size_of::<XmlNode>()
                        + rc_header
                        + reserved_pointers
                        + ancestor.cloned_content_bytes(false)
                })
                .sum::<usize>();
            let bytes = record_bytes + pointers + new_ancestors;
            let Some(left) = remaining.checked_sub(bytes) else {
                return false;
            };
            *remaining = left;
        }
        self.save(node, ancestors, alternatives, kind);
        true
    }

    fn save(
        &mut self,
        node: &XmlNode,
        ancestors: &[XmlNode],
        alternatives: Option<bool>,
        kind: Option<ExtensionContentKind>,
    ) {
        if let Some(alternatives) = alternatives {
            self.metadata_alternatives =
                Some(self.metadata_alternatives.unwrap_or(false) || alternatives);
        }
        let Some(kind) = kind else {
            return;
        };
        // Open ancestors keep their start-tag attributes; only their children
        // change, and shallow copies never include children.
        for (depth, ancestor) in ancestors.iter().enumerate() {
            let cached = self.ancestors.get(depth).is_some_and(|cached| {
                cached.source_element_index() == ancestor.source_element_index()
            });
            if !cached {
                self.ancestors.truncate(depth);
                self.ancestors.push(Rc::new(ancestor.shallow_clone()));
            }
        }
        self.ancestors.truncate(ancestors.len());
        self.extensions.push(ObservedExtension {
            node: match kind {
                ExtensionContentKind::Element => node.clone(),
                ExtensionContentKind::Attributes => node.shallow_clone(),
            },
            ancestors: self.ancestors.clone(),
            kind,
        });
    }
}

fn row_attribute_signature(node: &XmlNode) -> impl Iterator<Item = (&XmlName, &str)> {
    node.attributes.iter().filter_map(|attribute| {
        // A declaration can change in-scope bindings without being exported
        // as a value. Extension records omit other unqualified row attributes.
        (attribute.name.namespace.is_some() || attribute.name.local_name == "xmlns")
            .then_some((&attribute.name, attribute.value.as_str()))
    })
}

fn charge_complete_rows(
    budget: &mut Budget<'_>,
    count: u64,
    items_per_row: u64,
    bytes_per_row: u64,
    mut accept: impl FnMut(usize),
) -> Result<u64, PackageError> {
    // A successful template charged at least the row item and its nonempty name.
    // Its strings already passed the individual limit. Both totals grow monotonically.
    let admitted = count
        .min((budget.limits.max_metadata_items - budget.metadata_items) / items_per_row)
        .min((budget.limits.max_decoded_text_bytes - budget.decoded_text) / bytes_per_row);
    for index in 0..admitted {
        budget.metadata_item()?;
        budget.metadata_items += items_per_row - 1;
        budget.decoded_text += bytes_per_row;
        accept(index as usize);
    }
    Ok(admitted)
}

/// Apply observations in the order [`inventory`] would have produced them.
#[inline(never)]
pub(super) fn replay(
    observed: ObservedPart,
    part: &str,
    output: &mut Vec<ExtensionContent>,
    budget: &mut Budget<'_>,
    features: &mut Features,
    retention: Retention,
) -> Result<(), PackageError> {
    remaining_xml_limits(budget)?;
    let before = output.len();
    // Repeated marks for one part cannot downgrade a status, and only the
    // first can find the part unconsumed: one combined mark is equivalent.
    if let Some(alternatives) = observed.metadata_alternatives {
        cell_metadata::mark_reference(part, alternatives, features);
    }
    let mut runs = observed.row_runs.iter().peekable();
    let repeat_retention = if matches!(
        budget.styled_blanks,
        StyledBlankRetention::RangeWithCounts { .. }
    ) {
        Retention::ChargeOnly
    } else {
        retention
    };
    let has_extensions = !observed.extensions.is_empty();
    for extension in observed.extensions {
        let items_before = budget.metadata_items;
        let bytes_before = budget.decoded_text;
        record(
            &extension.node,
            &extension.ancestors,
            extension.kind,
            part,
            output,
            budget,
            retention,
        )
        .map_err(|error| global_time_error(error, budget))?;
        if let Some(run) =
            runs.next_if(|run| run.first_ordinal == extension.node.source_element_index())
        {
            let count = run.later_ordinals.len() as u64;
            let items_per_row = budget.metadata_items - items_before;
            let bytes_per_row = budget.decoded_text - bytes_before;
            let full_template =
                matches!(repeat_retention, Retention::Materialize).then(|| output.len() - 1);
            // Cloning one bounded record between deadline checks is cheap. Large
            // attribute lists or strings retain the ordinary per-field checkpoints.
            let admitted = if full_template.is_none()
                || (items_per_row <= TIME_CHECK_INTERVAL && bytes_per_row <= 16 * 1024)
            {
                charge_complete_rows(budget, count, items_per_row, bytes_per_row, |index| {
                    if let Some(template) = full_template {
                        let mut row = output[template].clone();
                        row.source_element_index = run.later_ordinals[index];
                        output.push(row);
                    }
                })
                .map_err(|error| global_time_error(error, budget))?
            } else {
                0
            };
            for &ordinal in &run.later_ordinals[admitted as usize..] {
                record(
                    &extension.node,
                    &extension.ancestors,
                    extension.kind,
                    part,
                    output,
                    budget,
                    repeat_retention,
                )
                .map_err(|error| global_time_error(error, budget))?;
                if full_template.is_some() {
                    output
                        .last_mut()
                        .expect("materialized repeated row")
                        .source_element_index = ordinal;
                }
            }
        }
    }
    debug_assert!(runs.next().is_none());
    if matches!(retention, Retention::Materialize) {
        finish(part, before, output, budget, features)?;
        if !observed.row_runs.is_empty()
            && let StyledBlankRetention::RangeWithCounts { repeated_rows, .. } =
                &mut budget.styled_blanks
        {
            // Direct worksheet rows start in the same order as their observations.
            // Other records can move when finish sorts the part by source ordinal.
            let mut records = output[before..].iter().enumerate();
            for run in observed.row_runs {
                let (offset, _) = records
                    .find(|(_, record)| record.source_element_index == run.first_ordinal)
                    .expect("materialized row template");
                repeated_rows.insert(before + offset, run.later_ordinals);
            }
        }
        Ok(())
    } else {
        budget.check_time()?;
        if has_extensions {
            mark(features, "extension_content", part, false);
        }
        Ok(())
    }
}

#[cfg(test)]
mod repeated_row_tests {
    use super::*;

    fn observe(xml: &str, compact: bool) -> ObservedPart {
        let mut observed = ObservedPart::default();
        parse_xml_inventory_with_observer::<XmlError>(
            xml.as_bytes(),
            &Limits::default(),
            |node, ancestors| {
                if compact {
                    observed.observe_repeated_rows(node, ancestors);
                } else {
                    observed.observe(node, ancestors);
                }
                Ok(())
            },
        )
        .unwrap();
        observed
    }

    #[test]
    fn narrower_row_starts_a_new_extension_template() {
        let xml = format!(
            r#"<worksheet xmlns="{SPREADSHEET_NS}" xmlns:v="urn:vendor"><sheetData>
                <row r="1" hidden="1" ht="20" v:saved="same"/>
                <row r="2" v:saved="same"/>
                <row r="3" v:saved="same"/>
            </sheetData></worksheet>"#
        );
        let expanded = observe(&xml, false);
        let compact = observe(&xml, true);
        assert_eq!(expanded.extensions.len(), 3);
        assert_eq!(compact.extensions.len(), 2);
        let [run] = compact.row_runs.as_slice() else {
            panic!("expected one repeated row run");
        };
        assert_eq!(
            run.first_ordinal,
            expanded.extensions[1].node.source_element_index()
        );
        assert_eq!(
            run.later_ordinals,
            [expanded.extensions[2].node.source_element_index()]
        );
    }

    #[test]
    fn sparse_row_runs_restore_sorted_snapshot_indices_for_unique_paired_and_identical_rows() {
        let normal = Limits::default();
        let part = "xl/worksheets/sheet1.xml";
        let mut prefix = Vec::new();
        inventory(
            br#"<v:before xmlns:v="urn:before"/>"#,
            "aaa.xml",
            &mut prefix,
            &mut Budget::new(&normal, Instant::now()),
            &mut Features::new(),
        )
        .unwrap();
        assert_eq!(prefix.len(), 1);

        for (group_size, run_count, extra_rows) in [(1, 0, 0), (2, 12, 12), (24, 1, 23)] {
            let rows: String = (0..24)
                .map(|i| format!(r#"<row r="{}" v:flag="{}"/>"#, i + 1, i / group_size))
                .collect();
            let xml = format!(
                r#"<worksheet xmlns="{SPREADSHEET_NS}" xmlns:v="urn:rows" v:root="sort">
                <sheetData v:parent="before rows">{rows}</sheetData><v:after/>
            </worksheet>"#
            );
            let compact = observe(&xml, true);
            assert_eq!(compact.row_runs.len(), run_count);
            assert_eq!(
                compact
                    .row_runs
                    .iter()
                    .map(|r| r.later_ordinals.len())
                    .sum::<usize>(),
                extra_rows
            );
            if run_count == 0 {
                assert_eq!(compact.row_runs.capacity(), 0);
            }
            let full = |compact| {
                let mut records = prefix.clone();
                let mut budget = Budget::new(&normal, Instant::now());
                let mut features = Features::new();
                replay(
                    observe(&xml, compact),
                    part,
                    &mut records,
                    &mut budget,
                    &mut features,
                    Retention::Materialize,
                )
                .unwrap();
                (
                    records,
                    budget.metadata_items,
                    budget.decoded_text,
                    features,
                )
            };
            let scalar = full(false);
            assert_eq!(full(true), scalar);
            let (expected, expected_items, expected_text, expected_features) = scalar;

            let mut physical = prefix.clone();
            let mut budget = Budget::new(&normal, Instant::now());
            budget.styled_blanks = StyledBlankRetention::RangeWithCounts {
                range: "A1".parse().unwrap(),
                omitted: BTreeMap::new(),
                repeated_rows: BTreeMap::new(),
            };
            let mut features = Features::new();
            replay(
                compact,
                part,
                &mut physical,
                &mut budget,
                &mut features,
                Retention::Materialize,
            )
            .unwrap();
            assert_eq!(budget.metadata_items, expected_items);
            assert_eq!(budget.decoded_text, expected_text);
            assert_eq!(features, expected_features);
            let StyledBlankRetention::RangeWithCounts { repeated_rows, .. } = budget.styled_blanks
            else {
                unreachable!()
            };
            assert_eq!(repeated_rows.len(), run_count);
            let mut expanded = Vec::new();
            for (index, record) in physical.into_iter().enumerate() {
                expanded.push(record.clone());
                if let Some(ordinals) = repeated_rows.get(&index) {
                    assert!(index > prefix.len());
                    for &ordinal in ordinals {
                        let mut row = record.clone();
                        row.source_element_index = ordinal;
                        expanded.push(row);
                    }
                }
            }
            assert_eq!(expanded, expected);
        }
    }

    #[test]
    fn private_row_replay_preserves_competing_limits_and_deadlines() {
        let worksheet = |body: &str| {
            format!(
                r#"<worksheet xmlns="{SPREADSHEET_NS}" xmlns:v="urn:vendor"><sheetData>{body}</sheetData></worksheet>"#
            )
        };
        let one = worksheet(r#"<row r="1" v:saved="α"/>"#);
        let part = "xl/worksheets/sheet1.xml";
        let limits = Limits::default();
        let mut anchor = Budget::new(&limits, Instant::now());
        replay(
            observe(&one, false),
            part,
            &mut Vec::new(),
            &mut anchor,
            &mut Features::new(),
            Retention::ChargeOnly,
        )
        .unwrap();
        let items = anchor.metadata_items;
        let bytes = anchor.decoded_text;
        let mut rows = String::new();
        for index in 1..=6 {
            rows.push_str(&format!(
                r#"<row r="{index}" unqualified="{index}" v:saved="α"/>"#
            ));
        }
        rows.push_str(r#"<row xmlns:v="urn:shadow" v:saved="β"/><row v:saved="α"><v:extra/></row><row v:saved="α"/>"#);
        let xml = worksheet(&rows);
        assert!(observe(&xml, true).extensions.len() < observe(&xml, false).extensions.len());
        for (max_items, max_text, expected) in [
            (1024, 65536, None),
            (3 * items, 3 * bytes, Some("metadata items")),
            (3 * items + 1, 3 * bytes, Some("metadata items")),
            (3 * items + 2, 3 * bytes, Some("decoded model text bytes")),
            (6 * items, 6 * bytes - 1, Some("decoded model text bytes")),
        ] {
            let limits = Limits {
                max_metadata_items: max_items,
                max_decoded_text_bytes: max_text,
                ..Limits::default()
            };
            let replayed = |compact, retention| {
                let mut budget = Budget::new(&limits, Instant::now());
                let mut records = Vec::new();
                let mut features = Features::new();
                let error = replay(
                    observe(&xml, compact),
                    part,
                    &mut records,
                    &mut budget,
                    &mut features,
                    retention,
                )
                .err();
                if matches!(retention, Retention::ChargeOnly) {
                    assert!(records.is_empty());
                }
                assert_eq!(
                    error.as_ref().map(|error| match error {
                        PackageError::Limit(limit) => limit.resource.as_str(),
                        other => panic!("unexpected error {other}"),
                    }),
                    expected
                );
                (
                    error.map(|error| error.to_string()),
                    budget.metadata_items,
                    budget.decoded_text,
                    features,
                    records,
                )
            };
            for retention in [Retention::ChargeOnly, Retention::Materialize] {
                assert_eq!(replayed(true, retention), replayed(false, retention));
            }
        }

        let expired = Limits {
            max_processing_millis: 0,
            ..Limits::default()
        };
        let mut budget = Budget::new(&expired, Instant::now());
        let err = charge_complete_rows(&mut budget, 5, items, bytes, |_| {
            panic!("accepted a repeated row after its deadline")
        })
        .unwrap_err();
        assert!(
            matches!(err, PackageError::Limit(limit) if limit.resource == "processing milliseconds")
        );
        assert_eq!(budget.metadata_items, 1);
        assert_eq!(budget.decoded_text, 0);
    }

    #[test]
    fn full_replay_preserves_owned_rows_ordinals_bindings_and_scalar_limits() {
        let large = "λ".repeat(10_000);
        let wide: String = (0..70).map(|n| format!(r#" v:a{n}="{n}""#)).collect();
        let xml = format!(
            r#"<worksheet xmlns="{SPREADSHEET_NS}" xmlns:v="urn:root" v:header="yes">
            <sheetData v:meta="sort">
            <row r="1" v:saved="same"><c r="A1" v:child="first"/></row>
            <row r="2" v:saved="same"/><row r="3" v:saved="same"/><row r="4" v:saved="same"/>
            <row r="5" xmlns:v="urn:inner" v:saved="new"/><row r="6" xmlns:v="urn:inner" v:saved="new"/>
            <row r="7" v:saved="{large}"/><row r="8" v:saved="{large}"/>
            <row r="9"{wide}/><row r="10"{wide}/>
            <row r="11" v:saved="same"><v:child>before<v:n/>after</v:child></row>
            </sheetData><v:tail>done</v:tail></worksheet>"#
        );
        let part = "xl/worksheets/sheet1.xml";
        let normal = Limits::default();
        let mut budget = Budget::new(&normal, Instant::now());
        let mut reference = Vec::new();
        inventory(
            xml.as_bytes(),
            part,
            &mut reference,
            &mut budget,
            &mut Features::new(),
        )
        .unwrap();
        let items = budget.metadata_items;
        let bytes = budget.decoded_text;
        assert!(
            reference
                .windows(2)
                .all(|pair| pair[0].source_element_index < pair[1].source_element_index)
        );
        assert_eq!(
            reference
                .iter()
                .filter(|r| r.element.name.local_name == "row")
                .count(),
            11
        );
        assert!(observe(&xml, true).extensions.len() < observe(&xml, false).extensions.len());
        for (max_items, max_text) in [
            (items, bytes),
            (items - 1, bytes),
            (items, bytes - 1),
            (items / 4, bytes / 4),
            (items / 2, bytes / 2),
        ] {
            let limits = Limits {
                max_metadata_items: max_items,
                max_decoded_text_bytes: max_text,
                ..Limits::default()
            };
            let mut actual_budget = Budget::new(&limits, Instant::now());
            let mut expected_budget = Budget::new(&limits, Instant::now());
            let mut actual_features = Features::new();
            let mut expected_features = Features::new();
            let mut actual = Vec::new();
            let mut expected = Vec::new();
            let stock_error = inventory(
                xml.as_bytes(),
                part,
                &mut expected,
                &mut expected_budget,
                &mut expected_features,
            )
            .err();
            let actual_error = replay(
                observe(&xml, true),
                part,
                &mut actual,
                &mut actual_budget,
                &mut actual_features,
                Retention::Materialize,
            )
            .err();
            assert_eq!(
                actual_error.map(|e| e.to_string()),
                stock_error.map(|e| e.to_string())
            );
            assert_eq!(actual, expected);
            assert_eq!(actual_features, expected_features);
            assert_eq!(actual_budget.decoded_text, expected_budget.decoded_text);
            assert_eq!(actual_budget.metadata_items, expected_budget.metadata_items);
            if (max_items, max_text) == (items, bytes) {
                assert_eq!(actual, reference);
                let positions: Vec<_> = actual
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.element.name.local_name == "row")
                    .map(|(i, _)| i)
                    .collect();
                assert_eq!(actual[positions[1]].namespace_bindings["v"], "urn:root");
                assert_eq!(actual[positions[4]].namespace_bindings["v"], "urn:inner");
                actual[positions[1]]
                    .namespace_bindings
                    .get_mut("v")
                    .unwrap()
                    .push('!');
                actual[positions[1]].element.attributes[0].value.clear();
                assert_eq!(actual[positions[2]].namespace_bindings["v"], "urn:root");
                assert_eq!(actual[positions[2]].element.attributes[0].value, "same");
            }
        }
    }
}
