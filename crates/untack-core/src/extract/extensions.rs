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
    // Shallow copies of the currently open ancestors, shared between nodes.
    ancestors: Vec<Rc<XmlNode>>,
}

struct ObservedExtension {
    node: XmlNode,
    ancestors: Vec<Rc<XmlNode>>,
    kind: ExtensionContentKind,
}

impl ObservedPart {
    pub(super) fn is_empty(&self) -> bool {
        self.metadata_alternatives.is_none() && self.extensions.is_empty()
    }

    pub(super) fn observe(&mut self, node: &XmlNode, ancestors: &[XmlNode]) {
        let (alternatives, kind) = observation(node, ancestors);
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
    for extension in &observed.extensions {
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
    }
    if matches!(retention, Retention::Materialize) {
        finish(part, before, output, budget, features)
    } else {
        budget.check_time()?;
        if !observed.extensions.is_empty() {
            mark(features, "extension_content", part, false);
        }
        Ok(())
    }
}
