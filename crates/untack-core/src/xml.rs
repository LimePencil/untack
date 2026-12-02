//! Bounded, namespace-aware XML used by the small OOXML metadata reader.
//!
//! Children are scoped to their parent. Ordinary consumers see one supported
//! Markup Compatibility Choice, or its Fallback. Raw inventory observers see
//! original extension trees before compatibility selection or record discard.

use crate::address::{CellAddress, CellRange};
use crate::limits::{LimitError, Limits};
use quick_xml::{
    XmlVersion,
    events::{BytesStart, Event, attributes::Attribute},
    name::{Namespace, NamespaceError, NamespaceResolver, PrefixDeclaration, QName, ResolveResult},
    reader::Reader,
};
use std::{borrow::Cow, collections::BTreeSet, mem::size_of, time::Instant};

pub const SPREADSHEET_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub const STRICT_SPREADSHEET_NS: &str = "http://purl.oclc.org/ooxml/spreadsheetml/main";
/// SpreadsheetML namespace used by pre-release Excel 2007 workbooks.
pub const BETA_SPREADSHEET_NS: &str = "http://schemas.microsoft.com/office/excel/2006/2";
/// SpreadsheetML namespaces saved by Excel 2007 Beta 2 and its technical refresh.
pub const BETA2_SPREADSHEET_NS: &str =
    "http://schemas.openxmlformats.org/spreadsheetml/2006/5/main";
pub const BETA2_TR_SPREADSHEET_NS: &str =
    "http://schemas.openxmlformats.org/spreadsheetml/2006/7/main";
pub const OFFICE_REL_NS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub const STRICT_OFFICE_REL_NS: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";
pub const PACKAGE_REL_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
pub const CONTENT_TYPES_NS: &str = "http://schemas.openxmlformats.org/package/2006/content-types";
pub const MC_NS: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
pub(crate) const CHART_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
pub(crate) const STRICT_CHART_NS: &str = "http://purl.oclc.org/ooxml/drawingml/chart";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";
const DRAWING_MAIN_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const STRICT_DRAWING_MAIN_NS: &str = "http://purl.oclc.org/ooxml/drawingml/main";
const SPREADSHEET_DRAWING_NS: &str =
    "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const STRICT_SPREADSHEET_DRAWING_NS: &str =
    "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing";

/// Exact standard and verified pre-release SpreadsheetML vocabularies. Newer
/// extension namespaces must not be accepted by a broad prefix match.
pub fn is_spreadsheet_namespace(namespace: Option<&str>) -> bool {
    matches!(
        namespace,
        Some(
            SPREADSHEET_NS
                | STRICT_SPREADSHEET_NS
                | BETA_SPREADSHEET_NS
                | BETA2_SPREADSHEET_NS
                | BETA2_TR_SPREADSHEET_NS
        )
    )
}

#[derive(Debug, thiserror::Error)]
pub enum XmlError {
    #[error("malformed XML: {0}")]
    Malformed(String),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error("unsupported XML: {0}")]
    Unsupported(String),
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct XmlName {
    pub namespace: Option<String>,
    pub local_name: String,
}

#[derive(Debug, Clone)]
pub struct XmlAttribute {
    pub name: XmlName,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct XmlNode {
    pub name: XmlName,
    pub attributes: Vec<XmlAttribute>,
    /// Direct character data, preserving whitespace and present-empty values.
    pub text: String,
    /// Direct children. Documents and record callbacks expose effective MC
    /// children; raw inventory observers expose the original branches.
    pub children: Vec<XmlNode>,
    source_element_index: u64,
    // Text boundaries retain mixed-content order without duplicating text.
    text_boundaries: Vec<(usize, usize)>,
    mc_choice_supported: bool,
    has_alternate_content: bool,
    declares_namespaces: bool,
    retained_bytes: u64,
}

impl XmlNode {
    /// One-based start-tag ordinal in the original part, including ignored MC
    /// branches and streamed records. This is an element identity, not a byte
    /// offset. Normalization preserves the original ordinal of retained nodes.
    pub fn source_element_index(&self) -> u64 {
        self.source_element_index
    }
    pub fn local_name(&self) -> &str {
        &self.name.local_name
    }
    /// This element's name, attributes and source identity, without its text
    /// or children.
    pub(crate) fn shallow_clone(&self) -> XmlNode {
        XmlNode {
            name: self.name.clone(),
            attributes: self.attributes.clone(),
            text: String::new(),
            children: Vec::new(),
            source_element_index: self.source_element_index,
            text_boundaries: Vec::new(),
            mc_choice_supported: self.mc_choice_supported,
            has_alternate_content: false,
            declares_namespaces: false,
            retained_bytes: 0,
        }
    }
    pub(crate) fn cloned_content_bytes(&self, include_children: bool) -> usize {
        let name_bytes =
            |name: &XmlName| name.local_name.len() + name.namespace.as_ref().map_or(0, String::len);
        let shallow = self.attributes.len() * size_of::<XmlAttribute>()
            + self
                .attributes
                .iter()
                .map(|attr| name_bytes(&attr.name) + attr.value.len())
                .sum::<usize>()
            + name_bytes(&self.name);
        if include_children {
            shallow
                + self.text.len()
                + self.text_boundaries.len() * size_of::<(usize, usize)>()
                + self.children.len() * size_of::<XmlNode>()
                + self
                    .children
                    .iter()
                    .map(|child| child.cloned_content_bytes(true))
                    .sum::<usize>()
        } else {
            shallow
        }
    }
    pub(crate) fn discard_content(&mut self) {
        self.attributes = Vec::new();
        self.text = String::new();
        self.children = Vec::new();
        self.text_boundaries = Vec::new();
    }
    pub fn namespace(&self) -> Option<&str> {
        self.name.namespace.as_deref()
    }
    pub fn is(&self, namespace: &str, local_name: &str) -> bool {
        self.namespace() == Some(namespace) && self.local_name() == local_name
    }
    /// An unqualified attribute, as required by standard OOXML attributes.
    pub fn attr(&self, local_name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|a| a.name.local_name == local_name && a.name.namespace.is_none())
            .map(|a| a.value.as_str())
    }
    /// Explicitly namespace-insensitive lookup, preferring unqualified names.
    pub fn attr_local(&self, local_name: &str) -> Option<&str> {
        self.attr(local_name).or_else(|| {
            self.attributes
                .iter()
                .find(|a| a.name.local_name == local_name)
                .map(|a| a.value.as_str())
        })
    }
    pub fn attr_ns(&self, namespace: &str, local_name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|a| {
                a.name.local_name == local_name && a.name.namespace.as_deref() == Some(namespace)
            })
            .map(|a| a.value.as_str())
    }
    pub fn child(&self, local_name: &str) -> Option<&XmlNode> {
        self.children
            .iter()
            .find(|node| node.local_name() == local_name)
    }
    pub fn children_named<'a>(
        &'a self,
        local_name: &'a str,
    ) -> impl Iterator<Item = &'a XmlNode> + 'a {
        self.children
            .iter()
            .filter(move |n| n.local_name() == local_name)
    }
    pub fn children_ns<'a>(
        &'a self,
        namespace: &'a str,
        local_name: &'a str,
    ) -> impl Iterator<Item = &'a XmlNode> + 'a {
        self.children
            .iter()
            .filter(move |n| n.is(namespace, local_name))
    }
    /// Character data in document order. Rich strings may instead select their
    /// direct `t` / `r/t` children to exclude phonetic annotations.
    pub fn descendant_text(&self) -> String {
        let mut result = String::new();
        self.append_descendant_text(&mut result);
        result
    }
    /// Original direct text segments with the child insertion index at which
    /// each occurs. Interleave segments at index `i` before child `i` to retain
    /// mixed-content order without copying text or flattening child elements.
    pub fn text_segments(&self) -> impl Iterator<Item = (usize, &str)> {
        let mut offset = 0;
        let segments = self.text_boundaries.iter().map(move |&(index, end)| {
            let text = &self.text[offset..end];
            offset = end;
            (index, text)
        });
        let end = self.text_boundaries.last().map_or(0, |&(_, end)| end);
        segments.chain((end < self.text.len()).then_some((self.children.len(), &self.text[end..])))
    }
    fn append_descendant_text(&self, output: &mut String) {
        let mut text = MixedContentText::new(&self.text, &self.text_boundaries);
        for (index, child) in self.children.iter().enumerate() {
            output.push_str(text.before_child(index));
            child.append_descendant_text(output);
        }
        output.push_str(text.remaining());
    }
}

struct MixedContentText<'a> {
    text: &'a str,
    boundaries: &'a [(usize, usize)],
    offset: usize,
}

impl<'a> MixedContentText<'a> {
    fn new(text: &'a str, boundaries: &'a [(usize, usize)]) -> Self {
        Self {
            text,
            boundaries,
            offset: 0,
        }
    }

    fn before_child(&mut self, index: usize) -> &'a str {
        let start = self.offset;
        while let Some((&(position, end), rest)) = self.boundaries.split_first() {
            if position != index {
                break;
            }
            self.boundaries = rest;
            self.offset = end;
        }
        &self.text[start..self.offset]
    }

    fn remaining(&self) -> &'a str {
        &self.text[self.offset..]
    }
}

#[derive(Debug, Clone)]
pub struct XmlDocument {
    pub root: XmlNode,
    pub namespace_uris: BTreeSet<String>,
    /// Raw `extLst` / `ext` presence, including ignored alternative branches.
    pub extension_elements: u64,
    pub alternate_choices: u64,
    pub alternate_fallbacks: u64,
    /// Valid optional alternatives with neither an understood Choice nor Fallback.
    pub alternate_unsupported: u64,
    /// Raw element inventory, including nodes discarded by a streaming reader.
    pub raw_elements: BTreeSet<(Option<String>, String)>,
    pub has_ooxml_text_escapes: bool,
    /// Raw attribute/text-node contexts with potential escapes, including
    /// streamed nodes and unselected compatibility branches.
    pub ooxml_escape_contexts: u64,
    pub rich_text_runs: bool,
    /// Raw rich runs and phonetic records, including ignored MC branches.
    /// Container scope distinguishes rich-string `r` from pivot cache rows.
    pub rich_text_nodes: u64,
}

struct Budget<'a> {
    limits: &'a Limits,
    start: Instant,
    nodes: u64,
    retained: u64,
    inventory: u64,
    recycler: Recycler,
}

/// Buffers of streamed records that have already reached their callback,
/// reused for later elements. A long record stream otherwise allocates and
/// frees several small strings and vectors per element. Only capacity is
/// reused; every buffer is cleared before it receives new content, and the
/// retained-byte accounting above never depends on capacity.
#[derive(Default)]
struct Recycler {
    short_strings: Vec<String>,
    strings: Vec<String>,
    attributes: Vec<Vec<XmlAttribute>>,
    children: Vec<Vec<XmlNode>>,
    boundaries: Vec<Vec<(usize, usize)>>,
}

impl Recycler {
    // Short strings (local names, small values) share one size class; fresh
    // ones get this capacity, which costs no more than an exact allocation.
    const SHORT: usize = 16;
    const LONGEST: usize = 256;
    const BUFFERS: usize = 1 << 17;
    const VECTORS: usize = 1 << 14;

    fn string(&mut self, value: &str) -> String {
        let pool = if value.len() <= Self::SHORT {
            &mut self.short_strings
        } else {
            &mut self.strings
        };
        match pool.pop() {
            Some(mut reused) => {
                reused.clear();
                reused.push_str(value);
                reused
            }
            None if value.len() <= Self::SHORT => {
                let mut fresh = String::with_capacity(Self::SHORT);
                fresh.push_str(value);
                fresh
            }
            None => value.to_owned(),
        }
    }

    fn owned(&mut self, value: Cow<'_, str>) -> String {
        match value {
            Cow::Borrowed(value) => self.string(value),
            Cow::Owned(value) => value,
        }
    }

    fn release_string(&mut self, value: String) {
        let pool = if value.capacity() <= Self::SHORT {
            &mut self.short_strings
        } else {
            &mut self.strings
        };
        if value.capacity() != 0 && value.capacity() <= Self::LONGEST && pool.len() < Self::BUFFERS
        {
            pool.push(value);
        }
    }

    fn release_name(&mut self, name: XmlName) {
        if let Some(namespace) = name.namespace {
            self.release_string(namespace);
        }
        self.release_string(name.local_name);
    }

    fn attributes(&mut self) -> Vec<XmlAttribute> {
        self.attributes.pop().unwrap_or_default()
    }

    fn release(&mut self, node: XmlNode) {
        let XmlNode {
            name,
            mut attributes,
            text,
            mut children,
            mut text_boundaries,
            ..
        } = node;
        self.release_name(name);
        for attribute in attributes.drain(..) {
            self.release_name(attribute.name);
            self.release_string(attribute.value);
        }
        if attributes.capacity() != 0 && self.attributes.len() < Self::VECTORS {
            self.attributes.push(attributes);
        }
        self.release_string(text);
        for child in children.drain(..) {
            self.release(child);
        }
        if children.capacity() != 0 && self.children.len() < Self::VECTORS {
            self.children.push(children);
        }
        text_boundaries.clear();
        if text_boundaries.capacity() != 0 && self.boundaries.len() < Self::VECTORS {
            self.boundaries.push(text_boundaries);
        }
    }
}

impl Budget<'_> {
    #[inline]
    fn start_element(&mut self, depth: usize, name_len: usize) -> Result<u64, XmlError> {
        self.nodes = self.nodes.saturating_add(1);
        Limits::check("XML nodes", self.nodes, self.limits.max_xml_nodes)?;
        Limits::check("XML depth", depth as u64, self.limits.max_xml_depth)?;
        let retained_start = self.retained;
        self.add(size_of::<XmlNode>() * 3)?;
        Limits::check(
            "XML name bytes",
            name_len as u64,
            self.limits.max_xml_name_bytes,
        )?;
        Ok(retained_start)
    }

    fn add(&mut self, bytes: usize) -> Result<(), XmlError> {
        self.retained = self.retained.saturating_add(bytes as u64);
        Limits::check(
            "XML retained bytes",
            self.retained.saturating_add(self.inventory),
            self.limits.max_xml_retained_bytes,
        )?;
        Ok(())
    }
    fn add_attribute(
        &mut self,
        local: &str,
        namespace: Option<&str>,
        value: &str,
    ) -> Result<(), XmlError> {
        let bytes = local.len() + namespace.map_or(0, str::len) + value.len();
        self.add(size_of::<XmlAttribute>() * 2 + bytes * 2)
    }
    fn add_inventory(&mut self, bytes: usize) -> Result<(), XmlError> {
        self.inventory = self.inventory.saturating_add(bytes as u64);
        Limits::check(
            "XML retained bytes",
            self.retained.saturating_add(self.inventory),
            self.limits.max_xml_retained_bytes,
        )?;
        Ok(())
    }
    fn elapsed(&self) -> Result<(), XmlError> {
        self.limits.check_processing_time(self.start)?;
        Ok(())
    }
}

fn namespace(result: ResolveResult<'_>) -> Result<Option<String>, XmlError> {
    match result {
        ResolveResult::Bound(ns) => Ok(Some(ns.as_ref().to_owned())),
        ResolveResult::Unbound => Ok(None),
        ResolveResult::Unknown(prefix) => Err(XmlError::Malformed(format!(
            "unbound namespace prefix {prefix:?}"
        ))),
    }
}

fn bounded_namespace(
    result: ResolveResult<'_>,
    limits: &Limits,
    recycler: &mut Recycler,
) -> Result<Option<String>, XmlError> {
    if let ResolveResult::Bound(namespace) = &result {
        Limits::check(
            "XML namespace bytes",
            namespace.as_ref().len() as u64,
            limits.max_xml_name_bytes,
        )?;
        return Ok(Some(recycler.string(namespace.as_ref())));
    }
    namespace(result)
}

fn supported_namespace(ns: &str) -> bool {
    matches!(
        ns,
        SPREADSHEET_NS
            | STRICT_SPREADSHEET_NS
            | BETA_SPREADSHEET_NS
            | BETA2_SPREADSHEET_NS
            | BETA2_TR_SPREADSHEET_NS
            | OFFICE_REL_NS
            | STRICT_OFFICE_REL_NS
            | PACKAGE_REL_NS
            | CONTENT_TYPES_NS
            | MC_NS
            | XML_NS
            | DRAWING_MAIN_NS
            | STRICT_DRAWING_MAIN_NS
            | SPREADSHEET_DRAWING_NS
            | STRICT_SPREADSHEET_DRAWING_NS
    )
}

fn validate_text(text: &str) -> Result<(), XmlError> {
    // In valid UTF-8, XML 1.0 forbids only certain ASCII controls and U+FFFE/U+FFFF.
    // Both scalars start with 0xef. Bitwise operations let the compiler vectorize the scan.
    let mut checked_noncharacters = false;
    let illegal = text.as_bytes().chunks(256).any(|chunk| {
        let (control, prefix) = chunk
            .iter()
            .fold((false, false), |(control, prefix), &byte| {
                let illegal = (byte < b' ') & (byte != b'\t') & (byte != b'\n') & (byte != b'\r');
                (control | illegal, prefix | (byte == 0xef))
            });
        if control {
            return true;
        }
        if prefix && !checked_noncharacters {
            checked_noncharacters = true;
            return text.contains('\u{fffe}') || text.contains('\u{ffff}');
        }
        false
    });
    if illegal {
        return Err(XmlError::Malformed("illegal XML character".into()));
    }
    Ok(())
}

fn ncname_start(ch: char) -> bool {
    matches!(ch, 'A'..='Z' | '_' | 'a'..='z' | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}'
        | '\u{f8}'..='\u{2ff}' | '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}' | '\u{200c}'..='\u{200d}'
        | '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}' | '\u{3001}'..='\u{d7ff}'
        | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}' | '\u{10000}'..='\u{effff}')
}

fn validate_qname(name: &str) -> Result<(), XmlError> {
    if matches!(
        name.as_bytes(),
        [b'a'..=b'z'] | [b'a'..=b'z', b':', b'a'..=b'z']
    ) {
        return Ok(());
    }
    let mut parts = name.split(':');
    let valid = |part: &str| {
        let mut chars = part.chars();
        chars.next().is_some_and(ncname_start) && chars.all(|ch| ncname_start(ch)
            || matches!(ch, '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}'))
    };
    if !parts.next().is_some_and(valid)
        || parts.next().is_some_and(|part| !valid(part))
        || parts.next().is_some()
    {
        return Err(XmlError::Malformed("invalid XML qualified name".into()));
    }
    Ok(())
}

/// `known_legal` marks text borrowed unchanged from the input, which was
/// validated as a whole before parsing, or a predefined entity replacement;
/// other text is validated here.
fn append_text(
    stack: &mut [XmlNode],
    text: &str,
    known_legal: bool,
    budget: &mut Budget<'_>,
) -> Result<(), XmlError> {
    if !known_legal {
        validate_text(text)?;
    }
    if let Some(node) = stack.last_mut() {
        Limits::check(
            "XML text bytes",
            node.text.len().saturating_add(text.len()) as u64,
            budget.limits.max_string_bytes,
        )?;
        // Adjacent Text / entity / CDATA events share one child boundary. In
        // particular, an escaped scalar must not retain one Vec entry per '&'.
        let new_boundary = node
            .text_boundaries
            .last()
            .is_none_or(|&(index, _)| index != node.children.len());
        // Account for geometrically grown String and Vec allocations.
        let retained = text.len().saturating_mul(2)
            + usize::from(new_boundary) * size_of::<(usize, usize)>() * 2;
        budget.add(retained)?;
        node.retained_bytes = node.retained_bytes.saturating_add(retained as u64);
        if node.text.capacity() == 0 {
            node.text = budget.recycler.string(text);
        } else {
            node.text.push_str(text);
        }
        if new_boundary && node.text_boundaries.capacity() == 0 {
            if let Some(reused) = budget.recycler.boundaries.pop() {
                node.text_boundaries = reused;
            }
        }
        if new_boundary {
            node.text_boundaries
                .push((node.children.len(), node.text.len()));
        } else if let Some((_, end)) = node.text_boundaries.last_mut() {
            *end = node.text.len();
        }
    } else if !text.trim().is_empty() {
        return Err(XmlError::Malformed(
            "character data outside the document root".into(),
        ));
    }
    Ok(())
}

/// Parse one bounded XML part. DTDs and user-defined entities are rejected;
/// neither local files nor remote entities are read.
pub fn parse_xml(bytes: &[u8], limits: &Limits) -> Result<XmlDocument, XmlError> {
    parse_xml_impl::<false>(bytes, limits, false, StreamTarget::None, None, None, None)
        .map(|(document, _)| document)
}

pub(crate) fn parse_xml_with_charts(
    bytes: &[u8],
    limits: &Limits,
) -> Result<XmlDocument, XmlError> {
    parse_xml_impl::<false>(bytes, limits, true, StreamTarget::None, None, None, None)
        .map(|(document, _)| document)
}

pub(crate) fn parse_xml_with_observer(
    bytes: &[u8],
    limits: &Limits,
    mut on_node: impl FnMut(&XmlNode, &[XmlNode]),
) -> Result<(XmlDocument, u64), XmlError> {
    parse_xml_impl::<false>(
        bytes,
        limits,
        false,
        StreamTarget::None,
        None,
        Some(&mut |node, ancestors| {
            on_node(node, ancestors);
            Ok(())
        }),
        None,
    )
}

/// Stream direct worksheet/sheetData/row records, retaining at most one row's
/// XML tree. Returns the remaining worksheet metadata with those rows removed.
/// Node/depth counters still cover the complete input, and raw feature inventory
/// includes every branch. Callback errors propagate without losing their type.
pub fn parse_xml_rows<E: From<XmlError>>(
    bytes: &[u8],
    limits: &Limits,
    mut on_row: impl FnMut(&XmlNode) -> Result<(), E>,
) -> Result<XmlDocument, E> {
    parse_xml_stream(bytes, limits, StreamTarget::Rows, &mut on_row)
}

/// Stream direct records from a SpreadsheetML root, preserving each complete
/// record tree for the callback and releasing it immediately afterwards. The
/// returned document keeps root attributes, other metadata and raw inventory.
/// Selected Markup Compatibility records reach the callback in document order.
/// `sst` / `si` also recognizes the beta SpreadsheetML `sstItem` spelling.
pub fn parse_xml_records<E: From<XmlError>>(
    bytes: &[u8],
    limits: &Limits,
    container: &str,
    record: &str,
    mut on_record: impl FnMut(&XmlNode) -> Result<(), E>,
) -> Result<XmlDocument, E> {
    parse_xml_stream(
        bytes,
        limits,
        StreamTarget::Records { container, record },
        &mut on_record,
    )
}

/// Inventory XML without retaining repeated worksheet rows, shared strings or
/// pivot cache records. All XML validation, counters and raw feature evidence
/// cover the original part, including nonselected compatibility branches.
pub fn parse_xml_inventory(bytes: &[u8], limits: &Limits) -> Result<XmlDocument, XmlError> {
    parse_xml_stream(bytes, limits, StreamTarget::Inventory, &mut |_| Ok(()))
}

/// Inventory XML while observing each original element in postorder, before
/// its own MC normalization or streaming discard. `ancestors` contains the
/// open elements from the root through the original parent, without cloning.
/// This permits outermost extension-tree selection and qualified-attribute
/// capture on standard elements, including unselected compatibility branches.
///
/// Extension/vendor subtrees are complete and retain nested MC alternatives.
/// Canonical streaming containers and their ancestors can have earlier rows,
/// shared strings or cache records removed; their own attributes remain
/// available. Retained callback output needs the consumer's separate budget.
/// As with record callbacks, discard observations if the complete parse fails.
pub fn parse_xml_inventory_with_observer<E: From<XmlError>>(
    bytes: &[u8],
    limits: &Limits,
    mut on_node: impl FnMut(&XmlNode, &[XmlNode]) -> Result<(), E>,
) -> Result<XmlDocument, E> {
    let mut callback_error = None;
    let result = {
        let mut visitor = |_: &XmlNode, _: &[ProjectedBlank<'_>]| Ok(());
        let mut observer = |node: &XmlNode, ancestors: &[XmlNode]| match on_node(node, ancestors) {
            Ok(()) => Ok(()),
            Err(error) => {
                callback_error = Some(error);
                Err(XmlError::Malformed("XML observer stopped parsing".into()))
            }
        };
        parse_xml_impl::<false>(
            bytes,
            limits,
            false,
            StreamTarget::Inventory,
            Some(&mut visitor),
            Some(&mut observer),
            None,
        )
    };
    if let Some(error) = callback_error {
        return Err(error);
    }
    result.map(|(document, _)| document).map_err(E::from)
}

/// Stream worksheet rows as [`parse_xml_rows`] does, while also observing each
/// original element as [`parse_xml_inventory_with_observer`] does. For a
/// worksheet both entry points stream the same `sheetData/row` records, so one
/// pass yields the row callbacks and the raw-node observations that would
/// otherwise require parsing the part twice. The observer runs for each node
/// before any row containing it reaches `on_row`.
#[cfg(test)]
fn parse_xml_rows_with_observer<E: From<XmlError>>(
    bytes: &[u8],
    limits: &Limits,
    mut on_row: impl FnMut(&XmlNode) -> Result<(), E>,
    on_node: impl FnMut(&XmlNode, &[XmlNode]) -> Result<(), E>,
) -> Result<XmlDocument, E> {
    parse_observed_rows::<false, E>(bytes, limits, None, |row, _| on_row(row), on_node)
}

/// The worksheet observer must have no observation for an empty standard
/// worksheet cell with only unqualified reference and style attributes.
#[cfg(test)]
fn parse_worksheet_rows<E: From<XmlError>>(
    bytes: &[u8],
    limits: &Limits,
    on_row: impl FnMut(&XmlNode, &[ProjectedBlank<'_>]) -> Result<(), E>,
    on_node: impl FnMut(&XmlNode, &[XmlNode]) -> Result<(), E>,
) -> Result<XmlDocument, E> {
    parse_observed_rows::<true, E>(bytes, limits, None, on_row, on_node)
}

/// The worksheet interpreter reads plain merge references separately from the
/// remaining metadata. Its extension observer ignores these unqualified leaves.
pub(crate) fn parse_worksheet_with_observer<E: From<XmlError>>(
    bytes: &[u8],
    limits: &Limits,
    project_blanks: bool,
    merges: &mut PlainMergeRun,
    on_row: impl FnMut(&XmlNode, &[ProjectedBlank<'_>]) -> Result<(), E>,
    on_node: impl FnMut(&XmlNode, &[XmlNode]) -> Result<(), E>,
) -> Result<XmlDocument, E> {
    if project_blanks {
        parse_observed_rows::<true, E>(bytes, limits, Some(merges), on_row, on_node)
    } else {
        parse_observed_rows::<false, E>(bytes, limits, Some(merges), on_row, on_node)
    }
}

fn parse_observed_rows<const PROJECT: bool, E: From<XmlError>>(
    bytes: &[u8],
    limits: &Limits,
    merges: Option<&mut PlainMergeRun>,
    mut on_row: impl FnMut(&XmlNode, &[ProjectedBlank<'_>]) -> Result<(), E>,
    mut on_node: impl FnMut(&XmlNode, &[XmlNode]) -> Result<(), E>,
) -> Result<XmlDocument, E> {
    let callback_error = std::cell::RefCell::new(None);
    let result = {
        let mut visitor = |row: &XmlNode, blanks: &[ProjectedBlank<'_>]| match on_row(row, blanks) {
            Ok(()) => Ok(()),
            Err(error) => {
                *callback_error.borrow_mut() = Some(error);
                Err(XmlError::Malformed("row consumer stopped parsing".into()))
            }
        };
        let mut observer = |node: &XmlNode, ancestors: &[XmlNode]| match on_node(node, ancestors) {
            Ok(()) => Ok(()),
            Err(error) => {
                *callback_error.borrow_mut() = Some(error);
                Err(XmlError::Malformed("XML observer stopped parsing".into()))
            }
        };
        parse_xml_impl::<PROJECT>(
            bytes,
            limits,
            false,
            StreamTarget::Rows,
            Some(&mut visitor),
            Some(&mut observer),
            merges,
        )
    };
    if let Some(error) = callback_error.into_inner() {
        return Err(error);
    }
    result.map(|(document, _)| document).map_err(E::from)
}

fn parse_xml_stream<E: From<XmlError>>(
    bytes: &[u8],
    limits: &Limits,
    target: StreamTarget<'_>,
    on_record: &mut impl FnMut(&XmlNode) -> Result<(), E>,
) -> Result<XmlDocument, E> {
    let mut callback_error = None;
    let result = {
        let mut visitor = |row: &XmlNode, _: &[ProjectedBlank<'_>]| match on_record(row) {
            Ok(()) => Ok(()),
            Err(error) => {
                callback_error = Some(error);
                Err(XmlError::Malformed("row consumer stopped parsing".into()))
            }
        };
        parse_xml_impl::<false>(bytes, limits, false, target, Some(&mut visitor), None, None)
    };
    if let Some(error) = callback_error {
        return Err(error);
    }
    result.map(|(document, _)| document).map_err(E::from)
}

pub(crate) fn has_ooxml_escape(text: &str) -> bool {
    text.len() >= 7
        && text.match_indices('_').any(|(index, _)| {
            let Some(bytes) = text.as_bytes().get(index..index + 7) else {
                return false;
            };
            matches!(bytes[1], b'x' | b'X')
                && bytes[2..6].iter().all(u8::is_ascii_hexdigit)
                && bytes[6] == b'_'
        })
}

pub(crate) fn has_ooxml_attribute_escape(
    element: &XmlName,
    attribute: &XmlName,
    value: &str,
) -> bool {
    if !has_ooxml_escape(value) {
        return false;
    }
    // VML IDs and shape references are literal strings, not ST_Xstring.
    // In particular, the conventional _x0000_ prefix is not an escaped NUL.
    let local = element.local_name.as_str();
    if element.namespace.as_deref() == Some("urn:schemas-microsoft-com:vml") {
        let shape = matches!(
            local,
            "shape"
                | "shapetype"
                | "group"
                | "arc"
                | "curve"
                | "image"
                | "line"
                | "oval"
                | "polyline"
                | "rect"
                | "roundrect"
        );
        let identifier = match (
            attribute.namespace.as_deref(),
            attribute.local_name.as_str(),
        ) {
            (None, "id") => {
                shape
                    || matches!(
                        local,
                        "path"
                            | "fill"
                            | "stroke"
                            | "shadow"
                            | "textbox"
                            | "textpath"
                            | "imagedata"
                            | "background"
                    )
            }
            (Some("urn:schemas-microsoft-com:office:office"), "spid") => shape,
            (None, "type") => local == "shape",
            _ => false,
        };
        if identifier {
            return false;
        }
    }
    // MS-ODRAWXML CT_CompatExt and CT_CameraTool use the same literal shape ID.
    if element.namespace.as_deref() == Some("http://schemas.microsoft.com/office/drawing/2010/main")
        && matches!(local, "compatExt" | "cameraTool")
        && attribute.namespace.is_none()
        && attribute.local_name == "spid"
    {
        return false;
    }
    true
}

type RowVisitor<'a> =
    Option<&'a mut dyn FnMut(&XmlNode, &[ProjectedBlank<'_>]) -> Result<(), XmlError>>;
type NodeObserver<'a> = Option<&'a mut dyn FnMut(&XmlNode, &[XmlNode]) -> Result<(), XmlError>>;

#[derive(Clone, Copy)]
enum StreamTarget<'a> {
    None,
    Rows,
    Records { container: &'a str, record: &'a str },
    Inventory,
}

struct XmlStream<'a> {
    target: StreamTarget<'a>,
    visitor: RowVisitor<'a>,
    observer: NodeObserver<'a>,
}

#[derive(Default)]
struct AlternateContentCounts {
    choices: u64,
    fallbacks: u64,
    unsupported: u64,
}

fn spreadsheet(node: &XmlNode, local: &str) -> bool {
    node.local_name() == local && is_spreadsheet_namespace(node.namespace())
}

/// The record spelling for an open streaming container, or no active stream.
fn streamed_record<'a>(stack: &[XmlNode], target: StreamTarget<'a>) -> Option<&'a str> {
    if matches!(target, StreamTarget::Rows | StreamTarget::Inventory)
        && stack.len() == 2
        && spreadsheet(&stack[0], "worksheet")
        && spreadsheet(&stack[1], "sheetData")
        && stack[0].namespace() == stack[1].namespace()
    {
        return Some("row");
    }
    let [root] = stack else { return None };
    let (container, record) = match target {
        StreamTarget::Records { container, record } => (container, record),
        StreamTarget::Inventory if spreadsheet(root, "sst") => ("sst", "si"),
        StreamTarget::Inventory if spreadsheet(root, "pivotCacheRecords") => {
            ("pivotCacheRecords", "r")
        }
        StreamTarget::Inventory if spreadsheet(root, "calcChain") => ("calcChain", "c"),
        _ => return None,
    };
    if !spreadsheet(root, container) {
        return None;
    }
    Some(
        if container == "sst" && record == "si" && root.namespace() == Some(BETA_SPREADSHEET_NS) {
            "sstItem"
        } else {
            record
        },
    )
}

fn finish_node(
    mut node: XmlNode,
    stack: &mut [XmlNode],
    root: &mut Option<XmlNode>,
    budget: &mut Budget<'_>,
    stream: &mut XmlStream<'_>,
    alternates: &mut AlternateContentCounts,
    blanks: &[ProjectedBlank<'_>],
) -> Result<(), XmlError> {
    if let Some(observer) = &mut stream.observer {
        observer(&node, stack)?;
    }
    let record = streamed_record(stack, stream.target);
    if record.is_some_and(|record| {
        spreadsheet(&node, record)
            && stack
                .last()
                .is_some_and(|parent| parent.namespace() == node.namespace())
    }) {
        normalize_children(&mut node, alternates)?;
        stream.visitor.as_mut().unwrap()(&node, blanks)?;
        budget.retained = budget.retained.saturating_sub(node.retained_bytes);
        budget.recycler.release(node);
    } else if let Some(record) = record
        && node.is(MC_NS, "AlternateContent")
    {
        // Normalize this wrapper before consuming records. Deferring a wrapped
        // row until EOF would force every subsequent row to remain in memory
        // just to preserve implicit row indices and document order.
        let original_retained = node.retained_bytes;
        let mut wrapper = XmlNode {
            name: XmlName {
                namespace: None,
                local_name: String::new(),
            },
            attributes: Vec::new(),
            text: String::new(),
            children: vec![node],
            source_element_index: 0,
            text_boundaries: Vec::new(),
            mc_choice_supported: false,
            has_alternate_content: true,
            declares_namespaces: false,
            retained_bytes: 0,
        };
        normalize_children(&mut wrapper, alternates)?;
        let parent = stack.last_mut().unwrap();
        let mut kept = Vec::new();
        let mut text = String::new();
        let mut boundaries = Vec::new();
        let mut surrounding_text = MixedContentText::new(&wrapper.text, &wrapper.text_boundaries);
        for (index, child) in wrapper.children.into_iter().enumerate() {
            append_ordered_text(
                &mut text,
                &mut boundaries,
                kept.len(),
                surrounding_text.before_child(index),
            );
            if child.local_name() == record && child.namespace() == parent.namespace() {
                stream.visitor.as_mut().unwrap()(&child, &[])?;
            } else {
                kept.push(child);
            }
        }
        append_ordered_text(
            &mut text,
            &mut boundaries,
            kept.len(),
            surrounding_text.remaining(),
        );
        // Original branches are gone. Charge only the normalized metadata that
        // remains alongside the stream; callbacks own their separate budgets.
        budget.retained = budget.retained.saturating_sub(original_retained);
        let retained = kept
            .iter()
            .map(|child| child.retained_bytes)
            .sum::<u64>()
            .saturating_add(
                (text.len().saturating_mul(2)
                    + boundaries
                        .len()
                        .saturating_mul(size_of::<(usize, usize)>() * 2)) as u64,
            );
        budget.add(retained.min(usize::MAX as u64) as usize)?;
        parent.retained_bytes = parent.retained_bytes.saturating_add(retained);
        wrapper.children = kept;
        wrapper.text = text;
        wrapper.text_boundaries = boundaries;
        emit_branch(
            wrapper,
            &mut parent.children,
            &mut parent.text,
            &mut parent.text_boundaries,
        );
    } else if let Some(parent) = stack.last_mut() {
        parent.has_alternate_content |=
            node.has_alternate_content || node.is(MC_NS, "AlternateContent");
        parent.retained_bytes = parent.retained_bytes.saturating_add(node.retained_bytes);
        if parent.children.capacity() == 0 {
            if let Some(reused) = budget.recycler.children.pop() {
                parent.children = reused;
            }
        }
        parent.children.push(node);
    } else {
        *root = Some(node);
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) enum ProjectedBlank<'a> {
    Single(PlainStyledBlank<'a>),
    Span(PlainStyledBlankSpan<'a>),
}

#[derive(Clone, Copy)]
pub(crate) struct PlainStyledBlankSpan<'a> {
    pub(crate) first: CellAddress,
    pub(crate) last_column: u32,
    pub(crate) style: &'a str,
    first_reference_len: usize,
    first_source_element_index: u64,
    first_retained_bytes: u64,
}

impl PlainStyledBlankSpan<'_> {
    pub(crate) fn to_xml_node(&self, namespace: &str, address: CellAddress) -> XmlNode {
        self.materialize(namespace, address, &mut Recycler::default())
    }

    fn materialize(
        &self,
        namespace: &str,
        address: CellAddress,
        recycler: &mut Recycler,
    ) -> XmlNode {
        debug_assert_eq!(address.row(), self.first.row());
        debug_assert!((self.first.column()..=self.last_column).contains(&address.column()));
        let offset = u64::from(address.column() - self.first.column());
        let reference = address.to_string();
        let additional_name_bytes = (reference.len() - self.first_reference_len) as u64 * 2;
        PlainStyledBlank {
            reference: &reference,
            style: self.style,
            address: Some(address),
            source_element_index: self.first_source_element_index + offset,
            retained_bytes: self.first_retained_bytes + additional_name_bytes,
        }
        .materialize(namespace, recycler)
    }

    fn addresses(&self) -> impl Iterator<Item = CellAddress> + '_ {
        (self.first.column()..=self.last_column)
            .map(|column| CellAddress::new(self.first.row(), column).unwrap())
    }
}

#[derive(Default)]
struct PendingPlainBlanks<'a> {
    items: Vec<ProjectedBlank<'a>>,
    cell_count: usize,
}

impl<'a> PendingPlainBlanks<'a> {
    fn push(&mut self, blank: PlainStyledBlank<'a>) {
        self.cell_count += 1;
        if let Some(address) = blank.address
            && let Some(previous) = self.items.last_mut()
        {
            let span = match *previous {
                ProjectedBlank::Span(span) => Some(span),
                ProjectedBlank::Single(first) => {
                    first.address.map(|first_address| PlainStyledBlankSpan {
                        first: first_address,
                        last_column: first_address.column(),
                        style: first.style,
                        first_reference_len: first.reference.len(),
                        first_source_element_index: first.source_element_index,
                        first_retained_bytes: first.retained_bytes,
                    })
                }
            };
            if let Some(mut span) = span
                && span.style == blank.style
                && span.first.row() == address.row()
                && span.last_column + 1 == address.column()
                && span.first_source_element_index
                    + u64::from(address.column() - span.first.column())
                    == blank.source_element_index
            {
                span.last_column = address.column();
                *previous = ProjectedBlank::Span(span);
                return;
            }
        }
        self.items.push(ProjectedBlank::Single(blank));
    }

    fn clear(&mut self) {
        self.items.clear();
        self.cell_count = 0;
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PlainStyledBlank<'a> {
    pub(crate) reference: &'a str,
    pub(crate) style: &'a str,
    pub(crate) address: Option<CellAddress>,
    source_element_index: u64,
    retained_bytes: u64,
}

impl PlainStyledBlank<'_> {
    pub(crate) fn to_xml_node(&self, namespace: &str) -> XmlNode {
        self.materialize(namespace, &mut Recycler::default())
    }

    fn materialize(&self, namespace: &str, recycler: &mut Recycler) -> XmlNode {
        let mut attributes = recycler.attributes();
        attributes.reserve_exact(2);
        for (local, value) in [("r", self.reference), ("s", self.style)] {
            attributes.push(XmlAttribute {
                name: XmlName {
                    namespace: None,
                    local_name: recycler.string(local),
                },
                value: recycler.string(value),
            });
        }
        XmlNode {
            name: XmlName {
                namespace: Some(recycler.string(namespace)),
                local_name: recycler.string("c"),
            },
            attributes,
            text: String::new(),
            children: Vec::new(),
            source_element_index: self.source_element_index,
            text_boundaries: Vec::new(),
            mc_choice_supported: false,
            has_alternate_content: false,
            declares_namespaces: false,
            retained_bytes: self.retained_bytes,
        }
    }
}

fn restore_plain_blanks(
    stack: &mut [XmlNode],
    blanks: &mut PendingPlainBlanks<'_>,
    budget: &mut Budget<'_>,
) -> Result<(), XmlError> {
    if blanks.cell_count == 0 {
        return Ok(());
    }
    let row = stack.last_mut().unwrap();
    let namespace = row.name.namespace.as_deref().unwrap();
    if row.children.capacity() == 0 {
        if let Some(reused) = budget.recycler.children.pop() {
            row.children = reused;
        }
    }
    row.children.reserve(blanks.cell_count.saturating_add(1));
    let mut restored = 0;
    let mut check = |budget: &Budget<'_>| -> Result<(), XmlError> {
        restored += 1;
        if restored % 64 == 0 {
            budget.elapsed()?;
        }
        Ok(())
    };
    for blank in blanks.items.drain(..) {
        match blank {
            ProjectedBlank::Single(blank) => {
                check(budget)?;
                row.children
                    .push(blank.materialize(namespace, &mut budget.recycler));
            }
            ProjectedBlank::Span(span) => {
                for address in span.addresses() {
                    check(budget)?;
                    row.children
                        .push(span.materialize(namespace, address, &mut budget.recycler));
                }
            }
        }
    }
    blanks.cell_count = 0;
    if blanks.items.capacity() > 1024 {
        blanks.items = Vec::new();
    }
    Ok(())
}

const INLINE_ATTRIBUTES: usize = 8;

/// Enable the worksheet projection only when a bounded sample contains an
/// adjacent run. This hint never decides whether XML is valid.
pub(crate) fn has_adjacent_styled_blanks(bytes: &[u8]) -> bool {
    const WINDOW: usize = 2048;
    const WINDOWS: usize = 5;
    const RUN: usize = 16;
    if bytes.len() < 32 * 1024 || bytes.starts_with(b"\xff\xfe") || bytes.starts_with(b"\xfe\xff") {
        return false;
    }
    let step = (bytes.len() - WINDOW) / (WINDOWS - 1);
    for index in 0..WINDOWS {
        let start = index * step;
        let mut run = 0;
        for tag in bytes[start..start + WINDOW].split_inclusive(|&byte| byte == b'>') {
            if sampled_styled_blank(tag) {
                run += 1;
                if run == RUN {
                    return true;
                }
            } else {
                run = 0;
            }
        }
    }
    false
}

fn sampled_styled_blank(tag: &[u8]) -> bool {
    if tag.len() > 64 {
        return false;
    }
    let Some(content) = tag
        .strip_prefix(b"<")
        .and_then(|tag| tag.strip_suffix(b"/>"))
    else {
        return false;
    };
    let Some(space) = content.iter().position(|&byte| byte == b' ') else {
        return false;
    };
    content[..space].rsplit(|&byte| byte == b':').next() == Some(b"c".as_slice())
        && std::str::from_utf8(&content[space..])
            .ok()
            .and_then(plain_reference_and_style)
            .is_some()
}

fn plain_reference_and_style(attributes: &str) -> Option<[(&'static str, &str); 2]> {
    let (reference, style) = attributes.strip_prefix(" r=\"")?.split_once('"')?;
    let style = style.strip_prefix(" s=\"")?.strip_suffix('"')?;
    if reference.is_empty()
        || style.is_empty()
        || !reference
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        || !style.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some([("r", reference), ("s", style)])
}

fn single_letter_attributes<'a>(
    event: &'a BytesStart<'_>,
    parsed: &mut [Option<Attribute<'a>>; INLINE_ATTRIBUTES],
) -> bool {
    let mut seen = 0u32;
    for (index, item) in event.attributes().with_checks(false).enumerate() {
        let (Some(slot), Ok(attribute)) = (parsed.get_mut(index), item) else {
            return false;
        };
        let [letter @ b'a'..=b'z'] = attribute.key.as_ref().as_bytes() else {
            return false;
        };
        let bit = 1 << (letter - b'a');
        if seen & bit != 0 {
            return false;
        }
        seen |= bit;
        *slot = Some(attribute);
    }
    true
}

#[cold]
fn checked_attributes<'a>(
    event: &'a BytesStart<'_>,
    limits: &Limits,
    resolver: &mut NamespaceResolver,
    parsed_inline: &mut [Option<Attribute<'a>>; INLINE_ATTRIBUTES],
) -> Result<(Vec<Attribute<'a>>, bool), XmlError> {
    let mut parsed_overflow = Vec::new();
    let mut declares_namespaces = false;
    for (index, item) in event.attributes().enumerate() {
        let attr = item.map_err(|e| XmlError::Malformed(e.to_string()))?;
        if let Some(prefix) = attr.key.as_namespace_binding() {
            Limits::check(
                "XML attribute name bytes",
                attr.key.as_ref().len() as u64,
                limits.max_xml_name_bytes,
            )?;
            Limits::check(
                "XML namespace bytes",
                attr.value.len() as u64,
                limits.max_xml_name_bytes,
            )?;
            validate_qname(attr.key.as_ref())?;
            if attr.value.contains('<') {
                return Err(XmlError::Malformed(
                    "literal < in XML namespace declaration".into(),
                ));
            }
            let value = attr
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(|e| XmlError::Malformed(e.to_string()))?;
            validate_text(&value)?;
            if matches!(prefix, PrefixDeclaration::Default)
                && matches!(value.as_ref(), XML_NS | XMLNS_NS)
            {
                return Err(XmlError::Malformed(
                    "reserved namespace cannot be the default namespace".into(),
                ));
            }
            if matches!(prefix, PrefixDeclaration::Named(_)) && value.is_empty() {
                return Err(XmlError::Malformed(
                    "namespace prefix cannot be undeclared in XML 1.0".into(),
                ));
            }
            // Bind the normalized value. The library's automatic
            // namespace reader binds the original XML spelling.
            if !declares_namespaces {
                resolver
                    .push(&BytesStart::new(""))
                    .map_err(|e| XmlError::Malformed(e.to_string()))?;
                declares_namespaces = true;
            }
            resolver
                .add(prefix, Namespace(&value))
                .map_err(|e| XmlError::Malformed(e.to_string()))?;
        }
        match parsed_inline.get_mut(index) {
            Some(slot) => *slot = Some(attr),
            None => parsed_overflow.push(attr),
        }
    }
    Ok((parsed_overflow, declares_namespaces))
}

#[inline]
fn start_event(events: &mut u32, budget: &Budget<'_>) -> Result<(), XmlError> {
    if *events % 64 == 0 {
        budget.elapsed()?;
    }
    *events = (*events).wrapping_add(1);
    Ok(())
}

#[inline]
fn retain_projected_blank<'i>(
    row: &mut XmlNode,
    blanks: &mut PendingPlainBlanks<'i>,
    budget: &mut Budget<'_>,
    retained_start: u64,
    namespace_len: usize,
    reference: &'i str,
    style: &'i str,
) -> Result<(), XmlError> {
    Limits::check(
        "XML namespace bytes",
        namespace_len as u64,
        budget.limits.max_xml_name_bytes,
    )?;
    budget.add(2 + namespace_len * 2)?;
    for (local, value) in [("r", reference), ("s", style)] {
        Limits::check(
            "XML attribute bytes",
            value.len() as u64,
            budget.limits.max_string_bytes,
        )?;
        budget.add_attribute(local, None, value)?;
    }
    let retained_bytes = budget.retained.saturating_sub(retained_start);
    row.retained_bytes = row.retained_bytes.saturating_add(retained_bytes);
    blanks.push(PlainStyledBlank {
        reference,
        style,
        address: reference.parse().ok(),
        source_element_index: budget.nodes,
        retained_bytes,
    });
    Ok(())
}

fn exact_plain_blank<'i>(input: &'i str, name: &str) -> Option<(&'i str, &'i str, &'i str)> {
    let input = input
        .strip_prefix('<')?
        .strip_prefix(name)?
        .strip_prefix(" r=\"")?;
    // Real grid references and u32 styles need at most ten ASCII bytes.
    // Longer values stay with the general reader.
    let reference_len = input
        .bytes()
        .take(11)
        .position(|byte| !byte.is_ascii_uppercase() && !byte.is_ascii_digit())?;
    let (reference, input) = input.split_at(reference_len);
    let input = input.strip_prefix("\" s=\"")?;
    let style_len = input
        .bytes()
        .take(11)
        .position(|byte| !byte.is_ascii_digit())?;
    let (style, input) = input.split_at(style_len);
    if reference.is_empty() || style.is_empty() {
        return None;
    }
    Some((reference, style, input.strip_prefix("\"/>")?))
}

fn consume_plain_blank_run<'i>(
    reader: &mut Reader<&'i [u8]>,
    input: &'i str,
    name: &str,
    row: &mut XmlNode,
    blanks: &mut PendingPlainBlanks<'i>,
    budget: &mut Budget<'_>,
    events: &mut u32,
) -> Result<(), XmlError> {
    let start = input.len() - reader.get_ref().len();
    let mut tail = &input[start..];
    let original_len = tail.len();
    let namespace_len = row.namespace().unwrap().len();
    while let Some((reference, style, rest)) = exact_plain_blank(tail, name) {
        start_event(events, budget)?;
        let retained_start = budget.start_element(4, name.len())?;
        retain_projected_blank(
            row,
            blanks,
            budget,
            retained_start,
            namespace_len,
            reference,
            style,
        )?;
        tail = rest;
    }
    // After an Empty event, quick-xml reads character data from the next byte.
    // These exact Empty events have no text, namespace declarations, or effect
    // on its open-tag stack. The stream API updates the original byte offset.
    std::io::BufRead::consume(&mut reader.stream(), original_len - tail.len());
    Ok(())
}

/// A consecutive run of valid, empty merge elements following a retained
/// sibling. The sibling identity preserves the order of ordinary metadata,
/// including errors before or after the run.
#[derive(Default)]
pub(crate) struct PlainMergeRun {
    after: u64,
    ranges: Vec<CellRange>,
}

impl PlainMergeRun {
    pub(crate) fn after(&self, node: &XmlNode) -> &[CellRange] {
        if node.source_element_index == self.after {
            &self.ranges
        } else {
            &[]
        }
    }
}

fn plain_merge(input: &str) -> Option<(&str, CellRange, &str)> {
    let input = input.strip_prefix("<mergeCell ref=\"")?;
    // Two absolute A1 addresses can occupy at most 25 bytes in the grid.
    let end = input.bytes().take(26).position(|byte| byte == b'"')?;
    let (reference, suffix) = input.split_at(end);
    let rest = suffix.strip_prefix("\"/>")?;
    Some((reference, reference.parse().ok()?, rest))
}

fn consume_plain_merge_run(
    reader: &mut Reader<&[u8]>,
    input: &str,
    stack: &mut [XmlNode],
    run: &mut PlainMergeRun,
    budget: &mut Budget<'_>,
    events: &mut u32,
) -> Result<(), XmlError> {
    let [worksheet, container] = stack else {
        return Ok(());
    };
    let Some(anchor) = container.children.last() else {
        return Ok(());
    };
    let Some(namespace) = anchor.namespace() else {
        return Ok(());
    };
    if !is_spreadsheet_namespace(Some(namespace))
        || !worksheet.is(namespace, "worksheet")
        || !container.is(namespace, "mergeCells")
    {
        return Ok(());
    }
    let namespace_len = namespace.len();
    let anchor_index = anchor.source_element_index;
    let mut tail = &input[input.len() - reader.get_ref().len()..];
    let original_len = tail.len();
    while let Some((reference, range, rest)) = plain_merge(tail) {
        start_event(events, budget)?;
        let retained_start = budget.start_element(3, "mergeCell".len())?;
        Limits::check(
            "XML namespace bytes",
            namespace_len as u64,
            budget.limits.max_xml_name_bytes,
        )?;
        budget.add(("mergeCell".len() + namespace_len) * 2)?;
        Limits::check(
            "XML attribute name bytes",
            3,
            budget.limits.max_xml_name_bytes,
        )?;
        Limits::check(
            "XML attribute bytes",
            reference.len() as u64,
            budget.limits.max_string_bytes,
        )?;
        budget.add_attribute("ref", None, reference)?;
        container.retained_bytes = container
            .retained_bytes
            .saturating_add(budget.retained - retained_start);
        run.ranges.push(range);
        tail = rest;
    }
    if original_len != tail.len() {
        run.after = anchor_index;
        std::io::BufRead::consume(&mut reader.stream(), original_len - tail.len());
    }
    Ok(())
}

fn parse_xml_impl<'a, const PROJECT: bool>(
    bytes: &[u8],
    limits: &Limits,
    include_chart_choices: bool,
    target: StreamTarget<'a>,
    visitor: RowVisitor<'a>,
    observer: NodeObserver<'a>,
    mut merges: Option<&mut PlainMergeRun>,
) -> Result<(XmlDocument, u64), XmlError> {
    let started = Instant::now();
    if limits.max_processing_millis == 0 {
        return Err(LimitError::new("processing milliseconds", 0, 1).into());
    }
    Limits::check(
        "XML part bytes",
        bytes.len() as u64,
        limits.max_xml_part_bytes,
    )?;
    // XML 1.0 requires processors to accept UTF-8 and BOM-marked UTF-16.
    // Decode strictly: malformed surrogate pairs must never become replacement
    // characters in retained evidence. The original byte limit above applies
    // before allocating this temporary UTF-8 projection.
    let utf16_little_endian = if bytes.starts_with(b"\xff\xfe") {
        Some(true)
    } else if bytes.starts_with(b"\xfe\xff") {
        Some(false)
    } else {
        None
    };
    let decoded = if let Some(little_endian) = utf16_little_endian {
        if bytes.len() % 2 != 0 {
            return Err(XmlError::Malformed("truncated UTF-16 XML code unit".into()));
        }
        let units = bytes[2..].chunks_exact(2).map(|pair| {
            if little_endian {
                u16::from_le_bytes([pair[0], pair[1]])
            } else {
                u16::from_be_bytes([pair[0], pair[1]])
            }
        });
        Cow::Owned(
            char::decode_utf16(units)
                .collect::<Result<String, _>>()
                .map_err(|_| XmlError::Malformed("invalid UTF-16 XML surrogate pair".into()))?,
        )
    } else {
        Cow::Borrowed(
            std::str::from_utf8(bytes)
                .map_err(|_| XmlError::Malformed("invalid UTF-8 XML".into()))?,
        )
    };
    let input = decoded.as_ref();
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    validate_text(input)?;
    let mut reader = Reader::from_str(input);
    let mut resolver = NamespaceResolver::default();
    reader.config_mut().check_end_names = true;
    reader.config_mut().check_comments = true;
    reader.config_mut().allow_unmatched_ends = false;
    let mut budget = Budget {
        limits,
        start: started,
        nodes: 0,
        retained: 0,
        inventory: 0,
        recycler: Recycler::default(),
    };
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root = None;
    let mut namespace_uris = BTreeSet::new();
    let mut extension_elements = 0;
    let mut declaration_seen = false;
    let mut raw_elements = BTreeSet::<XmlName>::new();
    // Names here are already in raw_elements and their namespaces in
    // namespace_uris; the sets themselves remain the complete inventory.
    const RECENT_NAMES: usize = 8;
    let mut recent_names = Vec::<XmlName>::with_capacity(RECENT_NAMES);
    let mut ooxml_escape_contexts = 0u64;
    let mut rich_text_runs = false;
    let mut rich_text_nodes = 0u64;
    let mut stream = XmlStream {
        target,
        visitor,
        observer,
    };
    let mut alternates = AlternateContentCounts::default();
    // Reading the clock per event is a measurable share of parsing. Check the
    // first event and every 64th, bounding any overrun to microseconds.
    let mut plain_blanks = PendingPlainBlanks::default();
    let mut projected_row = false;
    let mut projected_cell_name = [0u8; 16];
    let mut projected_cell_name_len = 0;
    let mut plain_cell_in_inventory = false;
    let mut events = 0u32;
    loop {
        start_event(&mut events, &budget)?;
        let event_start = reader.buffer_position();
        let event = reader
            .read_event()
            .map_err(|e| XmlError::Malformed(e.to_string()))?;
        let is_empty = matches!(&event, Event::Empty(_));
        match event {
            Event::Start(event) | Event::Empty(event) => {
                if stack.is_empty() && root.is_some() {
                    return Err(XmlError::Malformed("multiple document roots".into()));
                }
                let retained_start =
                    budget.start_element(stack.len() + 1, event.name().as_ref().len())?;
                validate_qname(event.name().as_ref())?;
                // The resolver only needs scopes that declare bindings. Keep
                // its depth ceiling even when skipping an empty scope.
                if stack.len() >= usize::from(u16::MAX) {
                    return Err(XmlError::Malformed(
                        NamespaceError::TooDeeplyNested(usize::from(u16::MAX)).to_string(),
                    ));
                }
                let plain_attributes = plain_reference_and_style(event.attributes_raw());
                let suffix_candidate = PROJECT && projected_row && stack.len() == 3 && is_empty;
                let projected_namespace = if suffix_candidate && plain_attributes.is_some() {
                    let row_namespace = stack[2].namespace();
                    let lexical = event.name();
                    if lexical.0.as_bytes() == &projected_cell_name[..projected_cell_name_len] {
                        // The cell declares no bindings. Its QName uses the row's
                        // own prefix or default namespace in the same scope.
                        row_namespace
                    } else {
                        match resolver.resolve_element(lexical) {
                            (ResolveResult::Bound(namespace), local)
                                if local.as_ref() == "c"
                                    && row_namespace == Some(namespace.as_ref()) =>
                            {
                                row_namespace
                            }
                            _ => None,
                        }
                    }
                } else {
                    None
                };
                if let (Some(plain), Some(namespace)) = (plain_attributes, projected_namespace) {
                    if plain_cell_in_inventory {
                        // Empty events borrow the span immediately before the closing
                        // />. Recover slices in the input lifetime from that span.
                        // The reader's offset excludes any BOM it removed itself.
                        let end = input.len() - reader.get_ref().len() - 2;
                        let start = end - event.attributes_raw().len();
                        let attr = &input[start..end];
                        debug_assert_eq!(attr, event.attributes_raw());
                        let reference = &attr[4..4 + plain[0].1.len()];
                        let style = &attr[attr.len() - 1 - plain[1].1.len()..attr.len() - 1];
                        let namespace_len = namespace.len();
                        retain_projected_blank(
                            &mut stack[2],
                            &mut plain_blanks,
                            &mut budget,
                            retained_start,
                            namespace_len,
                            reference,
                            style,
                        )?;
                        if projected_cell_name_len != 0 {
                            let name = std::str::from_utf8(
                                &projected_cell_name[..projected_cell_name_len],
                            )
                            .expect("projected name inherits a validated row prefix");
                            consume_plain_blank_run(
                                &mut reader,
                                input,
                                name,
                                &mut stack[2],
                                &mut plain_blanks,
                                &mut budget,
                                &mut events,
                            )?;
                        }
                        continue;
                    }
                    // The first canonical name still enters the normal inventory.
                    plain_cell_in_inventory = true;
                }
                if PROJECT {
                    restore_plain_blanks(&mut stack, &mut plain_blanks, &mut budget)?;
                }
                let mut parsed_inline = [const { None }; INLINE_ATTRIBUTES];
                let (parsed_overflow, declares_namespaces) = if plain_attributes.is_some()
                    || single_letter_attributes(&event, &mut parsed_inline)
                {
                    (Vec::new(), false)
                } else {
                    checked_attributes(&event, limits, &mut resolver, &mut parsed_inline)?
                };
                let (resolved, local) = resolver.resolve_element(event.name());
                let name = XmlName {
                    namespace: bounded_namespace(resolved, limits, &mut budget.recycler)?,
                    local_name: budget.recycler.string(local.as_ref()),
                };
                if name.namespace.as_deref() == Some(XMLNS_NS) {
                    return Err(XmlError::Malformed(
                        "xmlns cannot qualify an XML element".into(),
                    ));
                }
                budget.add(
                    name.local_name.len() * 2 + name.namespace.as_ref().map_or(0, |n| n.len() * 2),
                )?;
                // Element names repeat heavily; a few recent names already in
                // the inventory avoid an ordered-set search per element.
                let recent = recent_names.iter().any(|known| {
                    known.local_name == name.local_name && known.namespace == name.namespace
                });
                if let Some(ns) = name.namespace.as_ref().filter(|_| !recent) {
                    if !namespace_uris.contains(ns) {
                        namespace_uris.insert(ns.clone());
                        budget.add_inventory(size_of::<String>() * 3 + ns.len() * 2)?;
                    }
                }
                if !recent {
                    if recent_names.len() == RECENT_NAMES {
                        recent_names.remove(0);
                    }
                    recent_names.push(name.clone());
                }
                if !recent && !raw_elements.contains(&name) {
                    raw_elements.insert(name.clone());
                    budget.add_inventory(
                        size_of::<XmlName>() * 3
                            + (name.local_name.len()
                                + name.namespace.as_ref().map_or(0, String::len))
                                * 2,
                    )?;
                }
                if name.local_name == "t"
                    && is_spreadsheet_namespace(name.namespace.as_deref())
                    && stack.last().is_some_and(|parent| {
                        parent.local_name() == "r"
                            && parent.namespace() == name.namespace.as_deref()
                    })
                {
                    rich_text_runs = true;
                }
                if matches!(name.local_name.as_str(), "r" | "rPh" | "phoneticPr")
                    && is_spreadsheet_namespace(name.namespace.as_deref())
                    && stack.iter().any(|ancestor| {
                        ancestor.namespace() == name.namespace.as_deref()
                            && matches!(ancestor.local_name(), "si" | "sstItem" | "is" | "text")
                    })
                {
                    rich_text_nodes = rich_text_nodes.saturating_add(1);
                }
                if matches!(name.local_name.as_str(), "extLst" | "ext") {
                    extension_elements += 1;
                }
                let mut attributes = budget.recycler.attributes();
                if let Some(plain) = plain_attributes {
                    attributes.reserve_exact(plain.len());
                    for (local, value) in plain {
                        Limits::check(
                            "XML attribute bytes",
                            value.len() as u64,
                            limits.max_string_bytes,
                        )?;
                        budget.add_attribute(local, None, value)?;
                        attributes.push(XmlAttribute {
                            name: XmlName {
                                namespace: None,
                                local_name: budget.recycler.string(local),
                            },
                            value: budget.recycler.string(value),
                        });
                    }
                }
                let mut expanded_names = BTreeSet::new();
                for attr in parsed_inline
                    .iter()
                    .map_while(Option::as_ref)
                    .chain(&parsed_overflow)
                {
                    Limits::check(
                        "XML attribute name bytes",
                        attr.key.as_ref().len() as u64,
                        limits.max_xml_name_bytes,
                    )?;
                    validate_qname(attr.key.as_ref())?;
                    if attr.value.contains('<') {
                        return Err(XmlError::Malformed("literal < in XML attribute".into()));
                    }
                    if attr.key.as_namespace_binding().is_some() {
                        Limits::check(
                            "XML namespace bytes",
                            attr.value.len() as u64,
                            limits.max_xml_name_bytes,
                        )?;
                    }
                    let (resolved, local) = resolver.resolve_attribute(attr.key);
                    let attr_name = XmlName {
                        namespace: bounded_namespace(resolved, limits, &mut budget.recycler)?,
                        local_name: budget.recycler.string(local.as_ref()),
                    };
                    let value = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|e| XmlError::Malformed(e.to_string()))?;
                    // Unchanged values are slices of the validated input.
                    let from_input = matches!(value, Cow::Borrowed(_));
                    let value = budget.recycler.owned(value);
                    if !from_input {
                        validate_text(&value)?;
                    }
                    ooxml_escape_contexts +=
                        u64::from(has_ooxml_attribute_escape(&name, &attr_name, &value));
                    Limits::check(
                        "XML attribute bytes",
                        value.len() as u64,
                        limits.max_string_bytes,
                    )?;
                    // quick-xml checks duplicate lexical attribute names. Only
                    // qualified names can additionally alias through prefixes;
                    // ordinary cell attributes need no expanded-name index.
                    if attr_name.namespace.is_some()
                        && !expanded_names
                            .insert((attr_name.namespace.clone(), attr_name.local_name.clone()))
                    {
                        return Err(XmlError::Malformed(
                            "duplicate expanded attribute name".into(),
                        ));
                    }
                    budget.add_attribute(
                        &attr_name.local_name,
                        attr_name.namespace.as_deref(),
                        &value,
                    )?;
                    if attr_name.namespace.as_deref() == Some(XMLNS_NS)
                        || attr.key.as_ref() == "xmlns"
                    {
                        Limits::check(
                            "XML namespace bytes",
                            value.len() as u64,
                            limits.max_xml_name_bytes,
                        )?;
                        if (value == XML_NS && attr.key.as_ref() != "xmlns:xml")
                            || value == XMLNS_NS
                        {
                            return Err(XmlError::Malformed(
                                "reserved namespace has invalid declaration prefix".into(),
                            ));
                        }
                        if !namespace_uris.contains(&value) {
                            namespace_uris.insert(value.clone());
                            budget.add_inventory(size_of::<String>() * 3 + value.len() * 2)?;
                        }
                    }
                    attributes.push(XmlAttribute {
                        name: attr_name,
                        value,
                    });
                }
                let mut node = XmlNode {
                    name,
                    attributes,
                    text: String::new(),
                    children: Vec::new(),
                    source_element_index: budget.nodes,
                    text_boundaries: Vec::new(),
                    mc_choice_supported: false,
                    has_alternate_content: false,
                    declares_namespaces,
                    retained_bytes: budget.retained.saturating_sub(retained_start),
                };
                if let Some(required) = node.attr_ns(MC_NS, "MustUnderstand") {
                    for prefix in required.split_whitespace() {
                        let qualified = format!("{prefix}:_");
                        validate_qname(&qualified)?;
                        let namespace =
                            namespace(resolver.resolve_prefix(QName(&qualified).prefix(), false))?
                                .ok_or_else(|| {
                                    XmlError::Malformed("unbound mc:MustUnderstand prefix".into())
                                })?;
                        if !supported_namespace(&namespace) {
                            return Err(XmlError::Unsupported(format!(
                                "required mc:MustUnderstand namespace {namespace}"
                            )));
                        }
                    }
                }
                if node.is(MC_NS, "Choice") {
                    let requires = node
                        .attr("Requires")
                        .ok_or_else(|| XmlError::Malformed("mc:Choice lacks Requires".into()))?;
                    if requires.trim().is_empty() {
                        return Err(XmlError::Malformed("mc:Choice has empty Requires".into()));
                    }
                    let mut supported = true;
                    for prefix in requires.split_whitespace() {
                        let qualified = format!("{prefix}:_");
                        validate_qname(&qualified)?;
                        let ns =
                            namespace(resolver.resolve_prefix(QName(&qualified).prefix(), false))?
                                .ok_or_else(|| {
                                    XmlError::Malformed("unbound mc:Choice Requires prefix".into())
                                })?;
                        supported &= supported_namespace(&ns)
                            || (include_chart_choices
                                && matches!(ns.as_str(), CHART_NS | STRICT_CHART_NS));
                    }
                    node.mc_choice_supported = supported;
                }
                if is_empty {
                    finish_node(
                        node,
                        &mut stack,
                        &mut root,
                        &mut budget,
                        &mut stream,
                        &mut alternates,
                        &[],
                    )?;
                    // The ordinary sibling entered the raw inventory and resolved
                    // its default namespace. Plain siblings inherit that scope.
                    if event.name().as_ref() == "mergeCell"
                        && !declares_namespaces
                        && let Some(run) = merges.as_deref_mut()
                        && run.ranges.is_empty()
                        && reader.get_ref().starts_with(b"<mergeCell ref=\"")
                    {
                        consume_plain_merge_run(
                            &mut reader,
                            input,
                            &mut stack,
                            run,
                            &mut budget,
                            &mut events,
                        )?;
                    }
                    if declares_namespaces {
                        resolver.pop();
                    }
                } else {
                    if PROJECT && stack.len() == 2 {
                        let namespace = node.namespace();
                        projected_row = node.local_name() == "row"
                            && matches!(namespace, Some(SPREADSHEET_NS | STRICT_SPREADSHEET_NS))
                            && streamed_record(&stack, target) == Some("row")
                            && stack[1].namespace() == namespace;
                        if projected_row {
                            let lexical = event.name().0.as_bytes();
                            let prefix_len = lexical.len() - "row".len();
                            projected_cell_name_len = 0;
                            if prefix_len < projected_cell_name.len() {
                                projected_cell_name[..prefix_len]
                                    .copy_from_slice(&lexical[..prefix_len]);
                                projected_cell_name[prefix_len] = b'c';
                                projected_cell_name_len = prefix_len + 1;
                            }
                        }
                    }
                    stack.push(node);
                }
            }
            Event::End(_) => {
                if PROJECT && stack.len() == 3 {
                    projected_row = false;
                }
                let node = stack
                    .pop()
                    .ok_or_else(|| XmlError::Malformed("unexpected closing tag".into()))?;
                ooxml_escape_contexts += u64::from(has_ooxml_escape(&node.text));
                let declares_namespaces = node.declares_namespaces;
                finish_node(
                    node,
                    &mut stack,
                    &mut root,
                    &mut budget,
                    &mut stream,
                    &mut alternates,
                    if PROJECT { &plain_blanks.items } else { &[] },
                )?;
                if PROJECT {
                    plain_blanks.clear();
                }
                if declares_namespaces {
                    resolver.pop();
                }
            }
            Event::Text(text) => {
                if PROJECT {
                    restore_plain_blanks(&mut stack, &mut plain_blanks, &mut budget)?;
                }
                if text.as_ref().contains("]]>") {
                    return Err(XmlError::Malformed(
                        "literal ]]> in XML character data".into(),
                    ));
                }
                let text = text.xml10_content();
                // Whitespace between streamed rows carries no worksheet value.
                let row_container = streamed_record(&stack, target).is_some();
                if !row_container || !text.trim().is_empty() {
                    append_text(
                        &mut stack,
                        &text,
                        matches!(text, Cow::Borrowed(_)),
                        &mut budget,
                    )?;
                }
            }
            Event::CData(text) => {
                if PROJECT {
                    restore_plain_blanks(&mut stack, &mut plain_blanks, &mut budget)?;
                }
                let text = text.xml10_content();
                append_text(
                    &mut stack,
                    &text,
                    matches!(text, Cow::Borrowed(_)),
                    &mut budget,
                )?
            }
            Event::GeneralRef(reference) => {
                if PROJECT {
                    restore_plain_blanks(&mut stack, &mut plain_blanks, &mut budget)?;
                }
                if let Some(ch) = reference
                    .resolve_char_ref()
                    .map_err(|e| XmlError::Malformed(e.to_string()))?
                {
                    append_text(&mut stack, ch.encode_utf8(&mut [0; 4]), false, &mut budget)?;
                } else {
                    let value = match reference.as_ref() {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "apos" => "'",
                        "quot" => "\"",
                        _ => return Err(XmlError::Malformed("unknown entity reference".into())),
                    };
                    append_text(&mut stack, value, true, &mut budget)?;
                }
            }
            Event::DocType(_) => {
                return Err(XmlError::Unsupported(
                    "DTDs and entity declarations are prohibited".into(),
                ));
            }
            Event::Decl(decl) => {
                if declaration_seen || event_start != 0 || !stack.is_empty() || root.is_some() {
                    return Err(XmlError::Malformed("misplaced XML declaration".into()));
                }
                declaration_seen = true;
                let version = decl
                    .version()
                    .map_err(|e| XmlError::Malformed(e.to_string()))?;
                if version != "1.0" {
                    return Err(if version == "1.1" {
                        XmlError::Unsupported("XML 1.1 is outside the supported scope".into())
                    } else {
                        XmlError::Malformed("invalid XML declaration version".into())
                    });
                }
                if let Some(encoding) = decl.encoding() {
                    let encoding = encoding.map_err(|e| XmlError::Malformed(e.to_string()))?;
                    let matches = match utf16_little_endian {
                        Some(little_endian) => {
                            encoding.eq_ignore_ascii_case("UTF-16")
                                || encoding.eq_ignore_ascii_case(if little_endian {
                                    "UTF-16LE"
                                } else {
                                    "UTF-16BE"
                                })
                        }
                        None => {
                            encoding.eq_ignore_ascii_case("UTF-8")
                                || (encoding.eq_ignore_ascii_case("US-ASCII") && input.is_ascii())
                        }
                    };
                    if !matches {
                        if ["UTF-8", "UTF-16", "UTF-16LE", "UTF-16BE", "US-ASCII"]
                            .iter()
                            .any(|supported| encoding.eq_ignore_ascii_case(supported))
                        {
                            return Err(XmlError::Malformed(
                                "XML encoding declaration disagrees with its bytes".into(),
                            ));
                        }
                        return Err(XmlError::Unsupported(format!("XML encoding {encoding:?}")));
                    }
                }
            }
            Event::PI(_) | Event::Comment(_) => {}
            Event::Eof => break,
        }
    }
    if !stack.is_empty() {
        return Err(XmlError::Malformed("unclosed XML element".into()));
    }
    let mut root = root.ok_or_else(|| XmlError::Malformed("missing document root".into()))?;
    let raw_elements = raw_elements
        .into_iter()
        .map(|name| (name.namespace, name.local_name))
        .collect();
    normalize_children(&mut root, &mut alternates)?;
    budget.elapsed()?;
    let document = XmlDocument {
        root,
        namespace_uris,
        extension_elements,
        alternate_choices: alternates.choices,
        alternate_fallbacks: alternates.fallbacks,
        alternate_unsupported: alternates.unsupported,
        raw_elements,
        has_ooxml_text_escapes: ooxml_escape_contexts != 0,
        ooxml_escape_contexts,
        rich_text_runs,
        rich_text_nodes,
    };
    Ok((document, budget.inventory))
}

fn append_ordered_text(
    text: &mut String,
    boundaries: &mut Vec<(usize, usize)>,
    child_index: usize,
    value: &str,
) {
    if value.is_empty() {
        return;
    }
    text.push_str(value);
    if let Some((_, end)) = boundaries
        .last_mut()
        .filter(|(index, _)| *index == child_index)
    {
        *end = text.len();
    } else {
        boundaries.push((child_index, text.len()));
    }
}

fn emit_branch(
    branch: XmlNode,
    children: &mut Vec<XmlNode>,
    text: &mut String,
    boundaries: &mut Vec<(usize, usize)>,
) {
    let mut surrounding_text = MixedContentText::new(&branch.text, &branch.text_boundaries);
    for (index, child) in branch.children.into_iter().enumerate() {
        append_ordered_text(
            text,
            boundaries,
            children.len(),
            surrounding_text.before_child(index),
        );
        children.push(child);
    }
    append_ordered_text(
        text,
        boundaries,
        children.len(),
        surrounding_text.remaining(),
    );
}

fn normalize_children(
    node: &mut XmlNode,
    alternates: &mut AlternateContentCounts,
) -> Result<(), XmlError> {
    if !std::mem::take(&mut node.has_alternate_content) {
        return Ok(());
    }
    // Ordinary SpreadsheetML records contain no alternatives. Preserve their
    // allocations instead of rebuilding every child vector and text buffer.
    if !node
        .children
        .iter()
        .any(|child| child.is(MC_NS, "AlternateContent"))
    {
        for child in &mut node.children {
            normalize_children(child, alternates)?;
        }
        return Ok(());
    }
    let children = std::mem::take(&mut node.children);
    let original_text = std::mem::take(&mut node.text);
    let original_boundaries = std::mem::take(&mut node.text_boundaries);
    let mut replacements = Vec::with_capacity(children.len());
    let mut surrounding_text = MixedContentText::new(&original_text, &original_boundaries);
    for (index, mut child) in children.into_iter().enumerate() {
        append_ordered_text(
            &mut node.text,
            &mut node.text_boundaries,
            replacements.len(),
            surrounding_text.before_child(index),
        );
        if child.is(MC_NS, "AlternateContent") {
            if !child.text.trim().is_empty() {
                return Err(XmlError::Malformed(
                    "text outside mc:AlternateContent branches".into(),
                ));
            }
            let mut selected = None;
            let mut fallback = None;
            let mut seen_fallback = false;
            let mut choice_count = 0;
            for branch in child.children {
                if branch.is(MC_NS, "Choice") {
                    if seen_fallback {
                        return Err(XmlError::Malformed("mc:Choice follows mc:Fallback".into()));
                    }
                    choice_count += 1;
                    if selected.is_none() && branch.mc_choice_supported {
                        selected = Some(branch);
                    }
                } else if branch.is(MC_NS, "Fallback") {
                    if seen_fallback {
                        return Err(XmlError::Malformed("duplicate mc:Fallback".into()));
                    }
                    seen_fallback = true;
                    fallback = Some(branch);
                } else {
                    return Err(XmlError::Malformed(
                        "unexpected mc:AlternateContent child".into(),
                    ));
                }
            }
            if choice_count == 0 {
                return Err(XmlError::Malformed(
                    "mc:AlternateContent has no Choice".into(),
                ));
            }
            let mut branch = if let Some(branch) = selected {
                alternates.choices += 1;
                branch
            } else if let Some(branch) = fallback {
                alternates.fallbacks += 1;
                branch
            } else {
                alternates.unsupported += 1;
                continue;
            };
            normalize_children(&mut branch, alternates)?;
            emit_branch(
                branch,
                &mut replacements,
                &mut node.text,
                &mut node.text_boundaries,
            );
        } else {
            normalize_children(&mut child, alternates)?;
            replacements.push(child);
        }
    }
    append_ordered_text(
        &mut node.text,
        &mut node.text_boundaries,
        replacements.len(),
        surrounding_text.remaining(),
    );
    node.children = replacements;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn styles_and_drawings_use_the_same_retained_xml_in_both_parse_modes() {
        for (namespace, name) in [
            (SPREADSHEET_NS, "styleSheet"),
            (SPREADSHEET_DRAWING_NS, "wsDr"),
        ] {
            let xml = format!(
                r#"<{name} xmlns="{namespace}" xmlns:s="{SPREADSHEET_NS}" xmlns:mc="{MC_NS}" xmlns:v="urn:vendor"><mc:AlternateContent><mc:Choice Requires="v"><v:untaken/></mc:Choice><mc:Fallback><selected>data</selected></mc:Fallback></mc:AlternateContent></{name}>"#
            );
            let parse =
                |limits: &Limits| parse_xml_with_observer(xml.as_bytes(), limits, |_, _| {});
            let inventory = |limits: &Limits| {
                parse_xml_inventory_with_observer(xml.as_bytes(), limits, |_, _| {
                    Ok::<_, XmlError>(())
                })
            };
            let (normal, inventory_bytes) = parse(&Limits::default()).unwrap();
            assert!(inventory_bytes > 0);
            let inventoried = inventory(&Limits::default()).unwrap();
            assert!(normal.root.child("selected").is_some());
            assert_eq!(normal.alternate_fallbacks, 1);
            assert_eq!(normal.root.retained_bytes, inventoried.root.retained_bytes);
            assert_eq!(normal.namespace_uris, inventoried.namespace_uris);
            assert_eq!(normal.raw_elements, inventoried.raw_elements);
            assert_eq!(normal.alternate_choices, inventoried.alternate_choices);
            assert_eq!(normal.alternate_fallbacks, inventoried.alternate_fallbacks);
            assert_eq!(
                normal.alternate_unsupported,
                inventoried.alternate_unsupported
            );

            let tight = Limits {
                max_xml_retained_bytes: normal.root.retained_bytes,
                ..Limits::default()
            };
            let ordinary_error = parse(&tight).unwrap_err();
            let inventory_error = inventory(&tight).unwrap_err();
            assert!(ordinary_error.to_string().contains("XML retained bytes"));
            assert_eq!(ordinary_error.to_string(), inventory_error.to_string());
        }
    }

    #[test]
    fn reference_and_style_preserve_attributes_children_ordinals_and_limits() {
        let plain = br#"<row><c r="XFD1048576" s="12"/><c r="C2" s="2"><v>42</v></c></row>"#;
        let other_quotes = br#"<row><c r='XFD1048576' s='12'/><c r='C2' s='2'><v>42</v></c></row>"#;
        let limits = Limits::default();
        let document = parse_xml(plain, &limits).unwrap();
        let fallback = parse_xml(other_quotes, &limits).unwrap();
        assert_eq!(format!("{document:?}"), format!("{fallback:?}"));
        assert_eq!(document.root.children[0].attr("r"), Some("XFD1048576"));
        assert_eq!(document.root.children[0].attr("s"), Some("12"));
        assert_eq!(document.root.children[1].source_element_index(), 3);

        for limits in [
            Limits {
                max_string_bytes: 9,
                ..Limits::default()
            },
            Limits {
                max_xml_retained_bytes: document.root.retained_bytes,
                ..Limits::default()
            },
        ] {
            let error = parse_xml(plain, &limits).unwrap_err();
            assert!(matches!(error, XmlError::Limit(_)));
            assert_eq!(
                error.to_string(),
                parse_xml(other_quotes, &limits).unwrap_err().to_string()
            );
        }

        let limits = Limits {
            max_xml_name_bytes: 0,
            ..Limits::default()
        };
        let error = parse_xml(br#"<c r="A1" s="1"/>"#, &limits).unwrap_err();
        assert!(matches!(error, XmlError::Limit(error) if error.resource == "XML name bytes"));
    }

    #[test]
    fn prefixed_styled_empty_cells_resolve_their_namespace() {
        let document = parse_xml(
            br#"<row xmlns:x="urn:cell" xmlns="urn:row"><x:c r="XFD1048576" s="12"/></row>"#,
            &Limits::default(),
        )
        .unwrap();
        let cell = &document.root.children[0];
        assert!(cell.is("urn:cell", "c"));
        assert_eq!(cell.attr("r"), Some("XFD1048576"));
        assert_eq!(cell.attr("s"), Some("12"));

        let limits = Limits::default();
        let error = parse_xml(br#"<x:c r="A1" s="1"/>"#, &limits).unwrap_err();
        assert!(
            matches!(error, XmlError::Malformed(message) if message.contains("unbound namespace prefix"))
        );
        let error = parse_xml(br#"<:c r="A1" s="1"/>"#, &limits).unwrap_err();
        assert!(
            matches!(error, XmlError::Malformed(message) if message == "invalid XML qualified name")
        );
    }

    #[test]
    fn scoped_children_and_single_mc_fallback_preserve_style_indexes() {
        let xml = format!(
            r#"<styleSheet xmlns="{SPREADSHEET_NS}" xmlns:mc="{MC_NS}" xmlns:hc="urn:hancom"><numFmts><numFmt numFmtId="165"/></numFmts><dxfs><dxf><numFmt numFmtId="0"/></dxf></dxfs><cellXfs><mc:AlternateContent><mc:Choice Requires="hc"><xf numFmtId="99"/></mc:Choice><mc:Fallback><xf numFmtId="14"/></mc:Fallback></mc:AlternateContent></cellXfs></styleSheet>"#
        );
        let doc = parse_xml(xml.as_bytes(), &Limits::default()).unwrap();
        assert_eq!(
            doc.root
                .child("numFmts")
                .unwrap()
                .children_named("numFmt")
                .count(),
            1
        );
        let styles = doc.root.child("cellXfs").unwrap();
        assert_eq!(styles.children.len(), 1);
        assert_eq!(styles.children[0].attr("numFmtId"), Some("14"));
        assert_eq!(doc.alternate_fallbacks, 1);
        assert!(doc.namespace_uris.contains("urn:hancom"));
    }

    #[test]
    fn supported_choice_is_first_and_selected_exactly_once() {
        let xml = format!(
            r#"<r xmlns:s="{SPREADSHEET_NS}" xmlns:mc="{MC_NS}"><mc:AlternateContent><mc:Choice Requires="s"><v>first</v></mc:Choice><mc:Choice Requires="s"><v>second</v></mc:Choice><mc:Fallback><v>fallback</v></mc:Fallback></mc:AlternateContent></r>"#
        );
        let doc = parse_xml(xml.as_bytes(), &Limits::default()).unwrap();
        assert_eq!(doc.root.children.len(), 1);
        assert_eq!(doc.root.children[0].text, "first");
        assert_eq!(doc.alternate_choices, 1);
    }

    #[test]
    fn text_and_namespaces_preserve_evidence() {
        let doc = parse_xml(
            br#"<r xmlns:a="urn:a" a:id="x"><t>A&amp;B&#x20;<![CDATA[C]]><b>D</b>E</t><v/></r>"#,
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(doc.root.attr_ns("urn:a", "id"), Some("x"));
        assert_eq!(doc.root.child("t").unwrap().descendant_text(), "A&B CDE");
        assert!(doc.root.child("v").unwrap().text.is_empty());
        assert!(doc.root.child("missing").is_none());
    }

    #[test]
    fn namespace_declarations_do_not_leak_across_siblings() {
        let document = parse_xml(
            br#"<r xmlns="urn:default" xmlns:p="urn:outer"><a>
                 <p:c xmlns:p="urn:inner"><b><p:v/></b></p:c>
                 <p:c xmlns:p="urn:empty"/><p:c r="3"/>
                 <c xmlns=""/><c/>
               </a><p:c/></r>"#,
            &Limits::default(),
        )
        .unwrap();
        let root = &document.root;
        let children = &root.child("a").unwrap().children;
        assert_eq!(children[0].namespace(), Some("urn:inner"));
        assert_eq!(
            children[0]
                .child("b")
                .unwrap()
                .child("v")
                .unwrap()
                .namespace(),
            Some("urn:inner")
        );
        assert_eq!(children[1].namespace(), Some("urn:empty"));
        assert_eq!(children[2].namespace(), Some("urn:outer"));
        assert_eq!(children[2].attr("r"), Some("3"));
        assert_eq!(children[3].namespace(), None);
        assert_eq!(children[4].namespace(), Some("urn:default"));
        assert_eq!(root.child("c").unwrap().namespace(), Some("urn:outer"));
    }

    fn reconstruct_projected_row(row: &XmlNode, blanks: &[ProjectedBlank<'_>]) -> XmlNode {
        let namespace = row.namespace().unwrap();
        let mut row = row.clone();
        for blank in blanks {
            match blank {
                ProjectedBlank::Single(blank) => row.children.push(blank.to_xml_node(namespace)),
                ProjectedBlank::Span(span) => row.children.extend(
                    span.addresses()
                        .map(|address| span.to_xml_node(namespace, address)),
                ),
            }
        }
        row
    }

    #[test]
    fn projected_styled_blanks_reconstruct_rows_and_preserve_xml_limits() {
        let xml = format!(
            r#"<s:worksheet xmlns:s="{SPREADSHEET_NS}" xmlns:u="urn:vendor"><s:sheetData><s:row r="1"><s:c r="A1" s="0"/><s:c r="B1" s="1"/><s:c r="C1" s="1"/><u:item/><s:c r="D1" s="2"/><s:c r="E1" s="2"/></s:row><s:row r="2"><s:c r="A2" s="1"/>text<s:c r="B2" s="1"/><s:c r="C2" s="2"/></s:row></s:sheetData></s:worksheet>"#
        );
        let mut complete_rows = Vec::new();
        let mut projected_rows = Vec::new();
        let mut vendor_indices = Vec::new();
        let mut projected_vendor_indices = Vec::new();
        let limits = Limits::default();
        let ordinary = parse_xml_rows_with_observer::<XmlError>(
            xml.as_bytes(),
            &limits,
            |node| {
                complete_rows.push(format!("{node:?}"));
                Ok(())
            },
            |node, _| {
                if node.namespace() == Some("urn:vendor") {
                    vendor_indices.push(node.source_element_index());
                }
                Ok(())
            },
        )
        .unwrap();
        let projected = parse_worksheet_rows::<XmlError>(
            xml.as_bytes(),
            &limits,
            |node, blanks| {
                let reconstructed = reconstruct_projected_row(node, blanks);
                assert_eq!(reconstructed.children.len() - node.children.len(), 2);
                projected_rows.push(format!("{reconstructed:?}"));
                Ok(())
            },
            |node, _| {
                if node.namespace() == Some("urn:vendor") {
                    projected_vendor_indices.push(node.source_element_index());
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(projected_rows, complete_rows);
        assert_eq!(projected_vendor_indices, vendor_indices);
        assert_eq!(projected.raw_elements, ordinary.raw_elements);
        assert_eq!(projected.namespace_uris, ordinary.namespace_uris);
        for limit in [1, 512, 1000, 2048, 3072, 4096, 5120, 6144, 8192, 16384] {
            let limits = Limits {
                max_xml_retained_bytes: limit,
                ..Limits::default()
            };
            let ordinary = parse_xml_rows::<XmlError>(xml.as_bytes(), &limits, |_| Ok(()));
            let projected = parse_worksheet_rows::<XmlError>(
                xml.as_bytes(),
                &limits,
                |_, _| Ok(()),
                |_, _| Ok(()),
            );
            assert_eq!(
                ordinary.err().map(|e| e.to_string()),
                projected.err().map(|e| e.to_string())
            );
        }
    }

    #[test]
    fn projected_cells_keep_namespace_aliases_and_pretty_printed_order() {
        let cases = [
            (
                format!(
                    r#"<s:worksheet xmlns:s="{SPREADSHEET_NS}" xmlns:a="{SPREADSHEET_NS}"><s:sheetData><s:row><s:c r="A1" s="0"/><c r="B1" s="0"/><s:c r="C1" s="1"/><a:c r="D1" s="2"/></s:row></s:sheetData></s:worksheet>"#
                ),
                2,
            ),
            (
                format!(
                    r#"<worksheet xmlns="{SPREADSHEET_NS}"><sheetData><row><c r="A1" s="0"/><c r="B1" s="1"/><c r="C1" s="2"/></row></sheetData></worksheet>"#
                ),
                2,
            ),
            (
                format!(
                    r#"<long_prefix_worksheet:worksheet xmlns:long_prefix_worksheet="{SPREADSHEET_NS}"><long_prefix_worksheet:sheetData><long_prefix_worksheet:row><long_prefix_worksheet:c r="A1" s="0"/><long_prefix_worksheet:c r="B1" s="1"/></long_prefix_worksheet:row></long_prefix_worksheet:sheetData></long_prefix_worksheet:worksheet>"#
                ),
                1,
            ),
            (
                format!(
                    "<s:worksheet xmlns:s=\"{SPREADSHEET_NS}\"><s:sheetData><s:row>\n  <s:c r=\"A1\" s=\"0\"/>\n  <s:c r=\"B1\" s=\"1\"/>\r\n</s:row></s:sheetData></s:worksheet>"
                ),
                0,
            ),
        ];
        for (xml, expected_blanks) in cases {
            let mut reference = Vec::new();
            let limits = Limits::default();
            let ordinary = parse_xml_rows::<XmlError>(xml.as_bytes(), &limits, |row| {
                reference.push(format!("{row:?}"));
                Ok(())
            })
            .unwrap();
            let mut rows = 0;
            let projected = parse_worksheet_rows::<XmlError>(
                xml.as_bytes(),
                &limits,
                |row, blanks| {
                    let reconstructed = reconstruct_projected_row(row, blanks);
                    assert_eq!(
                        reconstructed.children.len() - row.children.len(),
                        expected_blanks,
                        "{xml}"
                    );
                    assert_eq!(format!("{reconstructed:?}"), reference[rows]);
                    rows += 1;
                    Ok(())
                },
                |_, _| Ok(()),
            )
            .unwrap();
            assert_eq!(rows, 1);
            assert_eq!(projected.raw_elements, ordinary.raw_elements);
            assert_eq!(projected.namespace_uris, ordinary.namespace_uris);
        }
    }

    #[test]
    fn projected_spans_require_consecutive_canonical_references_and_identical_styles() {
        let xml = format!(
            r#"<worksheet xmlns="{SPREADSHEET_NS}"><sheetData><row r="77"><c r="A77" s="1"/><c r="Y77" s="001"/><c r="Z77" s="001"/><!-- no element ordinal --><c r="AA77" s="001"/><c r="AB77" s="1"/><c r="AC077" s="1"/><c r="AD77" s="1"/></row></sheetData></worksheet>"#
        );
        let limits = Limits::default();
        let mut ordinary = None;
        parse_xml_rows::<XmlError>(xml.as_bytes(), &limits, |row| {
            ordinary = Some(format!("{row:?}"));
            Ok(())
        })
        .unwrap();
        parse_worksheet_rows::<XmlError>(
            xml.as_bytes(),
            &limits,
            |row, blanks| {
                let [
                    ProjectedBlank::Span(span),
                    ProjectedBlank::Single(spelling),
                    ProjectedBlank::Single(invalid),
                    ProjectedBlank::Single(gap),
                ] = blanks
                else {
                    panic!("expected one span followed by three separate records");
                };
                assert_eq!(span.first.to_string(), "Y77");
                assert_eq!(span.last_column, 27);
                assert_eq!(span.style, "001");
                assert_eq!(spelling.reference, "AB77");
                assert_eq!(invalid.reference, "AC077");
                assert_eq!(gap.reference, "AD77");
                let reconstructed = reconstruct_projected_row(row, blanks);
                assert_eq!(
                    ordinary.as_deref(),
                    Some(format!("{reconstructed:?}").as_str())
                );
                Ok(())
            },
            |_, _| Ok(()),
        )
        .unwrap();
    }

    #[test]
    fn exact_blank_scan_leaves_alternate_xml_to_the_reader() {
        assert_eq!(
            exact_plain_blank(r#"<s:c r="XY1048576" s="00001"/><!-- next -->"#, "s:c"),
            Some(("XY1048576", "00001", "<!-- next -->"))
        );
        for lexical in [
            r#"<a:c r="A1" s="1"/>"#,
            r#"<s:c r='A1' s="1"/>"#,
            r#"<s:c r="A1"  s="1"/>"#,
            r#"<s:c r="A1" s="1" />"#,
            r#"<s:c r="A1" s="1"/ >"#,
            r#"<s:c r="A1" s="1"><v>3</v></s:c>"#,
            r#"<s:c r="A1" s="1" t="n"/>"#,
            r#"<s:c r="A1" s="12345678901"/>"#,
            r#"<s:c r="Aé" s="1"/>"#,
            r#"<s:c r="" s="1"/>"#,
            r#"<s:c r="A1" s=""/>"#,
        ] {
            assert_eq!(exact_plain_blank(lexical, "s:c"), None, "{lexical}");
        }
    }

    #[test]
    fn exact_blank_run_preserves_later_errors_and_resource_observations() {
        let prefix = format!(
            r#"<s:worksheet xmlns:s="{SPREADSHEET_NS}" xmlns:a="{SPREADSHEET_NS}"><s:sheetData><s:row><s:c r="A1" s="0"/><s:c r="B1" s="0"/><s:c r="C1" s="0"/><s:c r="D1" s="0"/>"#
        );
        let close = "</s:row></s:sheetData></s:worksheet>";
        for suffix in [
            format!(r#"<a:c r="E1" s="1"/>{close}"#),
            format!(r#"<s:c r="E1" s="1"><s:v>9</s:v></s:c>{close}"#),
            format!(r#"<u:c r="E1" s="1"/>{close}"#),
            format!(r#"<s:c r="E1" s="1" s="2"/>{close}"#),
            format!(r#"<s:c r="E1" s="1"/ >{close}"#),
            "</s:unknown></s:sheetData></s:worksheet>".into(),
            String::new(),
        ] {
            let xml = format!("{prefix}{suffix}");
            for nodes in [6, 7, 8, 64] {
                let limits = Limits {
                    max_xml_nodes: nodes,
                    ..Limits::default()
                };
                let mut ordinary_rows = Vec::new();
                let ordinary = parse_xml_rows::<XmlError>(xml.as_bytes(), &limits, |row| {
                    ordinary_rows.push(format!("{row:?}"));
                    Ok(())
                });
                let mut projected_rows = Vec::new();
                let projected = parse_worksheet_rows::<XmlError>(
                    xml.as_bytes(),
                    &limits,
                    |row, blanks| {
                        let reconstructed = reconstruct_projected_row(row, blanks);
                        projected_rows.push(format!("{reconstructed:?}"));
                        Ok(())
                    },
                    |_, _| Ok(()),
                );
                assert_eq!(
                    ordinary
                        .map(|document| document.raw_elements)
                        .map_err(|error| error.to_string()),
                    projected
                        .map(|document| document.raw_elements)
                        .map_err(|error| error.to_string()),
                    "{xml}"
                );
                assert_eq!(ordinary_rows, projected_rows, "{xml}");
            }
        }
    }

    #[test]
    fn projected_blanks_keep_source_slices_after_repeated_utf8_and_utf16_boms() {
        let xml = format!(
            r#"<s:worksheet xmlns:s="{SPREADSHEET_NS}" xmlns:a="{SPREADSHEET_NS}"><s:sheetData><s:row><s:c r="A1" s="1"/><s:c r="B1" s="2"/><s:c r="C1" s="2"/><s:c r="D1" s="2"/><a:c r="E1" s="3"/></s:row></s:sheetData></s:worksheet>"#
        );
        let decoded = format!("\u{feff}\u{feff}{xml}");
        let mut little = vec![0xff, 0xfe];
        let mut big = vec![0xfe, 0xff];
        for code in decoded.encode_utf16() {
            little.extend_from_slice(&code.to_le_bytes());
            big.extend_from_slice(&code.to_be_bytes());
        }
        let limits = Limits::default();
        for bytes in [decoded.into_bytes(), little, big] {
            let mut ordinary = Vec::new();
            parse_xml_rows::<XmlError>(&bytes, &limits, |row| {
                ordinary.push(format!("{row:?}"));
                Ok(())
            })
            .unwrap();
            let mut projected = Vec::new();
            parse_worksheet_rows::<XmlError>(
                &bytes,
                &limits,
                |row, blanks| {
                    assert!(!blanks.is_empty());
                    let restored = reconstruct_projected_row(row, blanks);
                    projected.push(format!("{restored:?}"));
                    Ok(())
                },
                |_, _| Ok(()),
            )
            .unwrap();
            assert_eq!(projected, ordinary);
        }
    }

    #[test]
    fn plain_merge_run_preserves_xml_accounting_and_later_element_ordinals() {
        let xml = format!(
            r#"<worksheet xmlns="{SPREADSHEET_NS}" xmlns:v="urn:vendor"><mergeCells><mergeCell ref="A1:B1"/><mergeCell ref="A2:B2"/><mergeCell ref="$a$3:$b$3"/><mergeCell ref="&#65;4:B4"/><v:marker/></mergeCells></worksheet>"#
        );
        let mut limit = 0;
        loop {
            let limits = Limits {
                max_xml_retained_bytes: limit,
                ..Limits::default()
            };
            let ordinary = parse_xml_rows::<XmlError>(xml.as_bytes(), &limits, |_| Ok(()));
            let mut merges = PlainMergeRun::default();
            let compact = parse_worksheet_with_observer::<XmlError>(
                xml.as_bytes(),
                &limits,
                false,
                &mut merges,
                |_, _| Ok(()),
                |_, _| Ok(()),
            );
            match (ordinary, compact) {
                (Err(XmlError::Limit(expected)), Err(XmlError::Limit(actual))) => {
                    assert_eq!(actual, expected);
                    assert!(expected.actual > limit);
                    limit = expected.actual;
                }
                (Ok(ordinary), Ok(compact)) => {
                    assert_eq!(compact.namespace_uris, ordinary.namespace_uris);
                    assert_eq!(compact.raw_elements, ordinary.raw_elements);
                    assert_eq!(compact.root.retained_bytes, ordinary.root.retained_bytes);
                    let children = &compact.root.child("mergeCells").unwrap().children;
                    assert_eq!(children.len(), 3);
                    assert_eq!(
                        merges.after(&children[0]),
                        &["A2:B2".parse().unwrap(), "A3:B3".parse().unwrap()]
                    );
                    assert_eq!(children[1].attr("ref"), Some("A4:B4"));
                    let marker = ordinary
                        .root
                        .child("mergeCells")
                        .unwrap()
                        .child("marker")
                        .unwrap();
                    assert_eq!(
                        children[2].source_element_index(),
                        marker.source_element_index()
                    );
                    break;
                }
                (ordinary, compact) => {
                    panic!("unexpected XML results at {limit}: {ordinary:?}, {compact:?}")
                }
            }
        }
    }

    #[test]
    fn plain_merges_require_the_sentinels_inherited_namespace_and_direct_parent() {
        for body in [
            format!(r#"<s:mergeCells xmlns:s="{SPREADSHEET_NS}" xmlns="urn:foreign"><mergeCell xmlns="{SPREADSHEET_NS}" ref="A1:B1"/><mergeCell ref="A2:B2"/><mergeCell ref="A3:B3"/></s:mergeCells>"#),
            r#"<extLst><mergeCells><mergeCell ref="A1:B1"/><mergeCell ref="A2:B2"/></mergeCells></extLst>"#.to_owned(),
        ] {
            let xml = format!(r#"<worksheet xmlns="{SPREADSHEET_NS}">{body}</worksheet>"#);
            let mut merges = PlainMergeRun::default();
            let compact = parse_worksheet_with_observer::<XmlError>(
                xml.as_bytes(), &Limits::default(), false, &mut merges,
                |_, _| Ok(()), |_, _| Ok(()),
            ).unwrap();
            let ordinary = parse_xml(xml.as_bytes(), &Limits::default()).unwrap();
            assert!(merges.ranges.is_empty());
            assert_eq!(format!("{compact:?}"), format!("{ordinary:?}"));
        }
    }

    #[test]
    fn worksheet_projection_hint_uses_bounded_windows_and_contiguous_blanks() {
        let blank = br#"<x:c r="A1" s="0"/>"#;
        let dense = br#"<x:c r="A1" s="0"><x:v>7</x:v></x:c>"#.repeat(2048);
        assert!(!has_adjacent_styled_blanks(&dense));
        assert!(!has_adjacent_styled_blanks(&blank.repeat(8)));
        for introductory_blanks in 8..16 {
            let mut mixed = blank.repeat(introductory_blanks);
            mixed.extend_from_slice(&dense);
            assert!(
                !has_adjacent_styled_blanks(&mixed),
                "run of {introductory_blanks}"
            );
        }
        let mut sustained_intro = blank.repeat(16);
        sustained_intro.extend_from_slice(&dense);
        assert!(has_adjacent_styled_blanks(&sustained_intro));

        let mut pretty = blank.to_vec();
        pretty.push(b'\n');
        assert!(!has_adjacent_styled_blanks(&pretty.repeat(4096)));

        let mut mixed = dense.clone();
        let run = blank.repeat(16);
        let middle = mixed.len() / 2;
        mixed.splice(middle..middle, run);
        assert!(has_adjacent_styled_blanks(&mixed));

        let mut utf16 = Vec::from(b"\xff\xfe");
        utf16.extend(blank.repeat(4096));
        assert!(!has_adjacent_styled_blanks(&utf16));
        utf16[..2].copy_from_slice(b"\xfe\xff");
        assert!(!has_adjacent_styled_blanks(&utf16));
    }

    #[test]
    fn repeated_single_letter_attributes_are_malformed() {
        let result = parse_xml(b"<r><c r='A1' t='n' r='A2'/></r>", &Limits::default());
        assert!(matches!(
            result,
            Err(XmlError::Malformed(message)) if message.contains("duplicated attribute")
        ));
    }

    #[test]
    fn recycled_row_buffers_never_carry_content_into_later_records() {
        // Later rows reuse the buffers of earlier rows: they must see exactly
        // their own attributes, namespaces, text and children.
        let long = "x".repeat(300);
        let xml = format!(
            r#"<worksheet xmlns="{SPREADSHEET_NS}" xmlns:u="urn:u"><sheetData><row r="1" spans="1:3" u:a="ext"><c r="A1" t="inlineStr" s="12"><is><t>{long}</t></is></c><c r="B1"><v>first value</v></c><c r="C1" s="1"/></row><row r="2"><c r="A2"/></row><row r="3"><c r="A3"><v>2</v></c></row></sheetData><mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells></worksheet>"#
        );
        let mut rows = Vec::new();
        let document = parse_xml_rows::<XmlError>(xml.as_bytes(), &Limits::default(), |row| {
            let describe = |node: &XmlNode| {
                let attributes = node
                    .attributes
                    .iter()
                    .map(|a| format!("{:?}:{}={}", a.name.namespace, a.name.local_name, a.value))
                    .collect::<Vec<_>>()
                    .join(",");
                format!(
                    "{:?}:{}[{attributes}]{:?}",
                    node.namespace(),
                    node.local_name(),
                    node.text
                )
            };
            let mut seen = vec![describe(row)];
            for cell in &row.children {
                seen.push(describe(cell));
                seen.push(format!("{:?}", cell.descendant_text()));
            }
            rows.push(seen);
            Ok(())
        })
        .unwrap();
        let ns = format!("{:?}", Some(SPREADSHEET_NS));
        assert_eq!(
            rows[1],
            [
                format!(r#"{ns}:row[None:r=2]"""#),
                format!(r#"{ns}:c[None:r=A2]"""#),
                r#""""#.to_owned(),
            ]
        );
        assert_eq!(
            rows[2],
            [
                format!(r#"{ns}:row[None:r=3]"""#),
                format!(r#"{ns}:c[None:r=A3]"""#),
                r#""2""#.to_owned(),
            ]
        );
        assert_eq!(
            rows[0][0],
            format!(r#"{ns}:row[None:r=1,None:spans=1:3,Some("urn:u"):a=ext]"""#)
        );
        assert_eq!(rows[0][2], format!("{long:?}"));
        assert_eq!(rows[0][4], r#""first value""#);
        let merges = document.root.child("mergeCells").unwrap();
        assert_eq!(merges.attr("count"), Some("1"));
        assert_eq!(merges.children[0].attr("ref"), Some("A1:B1"));
        assert!(merges.text.is_empty() && merges.children[0].children.is_empty());
    }

    #[test]
    fn text_validation_accepts_exactly_the_xml_character_ranges() {
        for ch in (0..=0x10ffff).filter_map(char::from_u32) {
            let mut bytes = [0; 4];
            let expected = matches!(
                ch,
                '\t' | '\n' | '\r' | '\u{20}'..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..='\u{10ffff}'
            );
            assert_eq!(
                validate_text(ch.encode_utf8(&mut bytes)).is_ok(),
                expected,
                "U+{:04X}",
                ch as u32
            );
        }
    }

    #[test]
    fn text_validation_checks_characters_across_chunk_boundaries() {
        let mut input = String::new();
        for boundary in [256, 512] {
            for offset in boundary - 3..=boundary + 1 {
                for (ch, expected) in [
                    ('\u{fffe}', false),
                    ('\u{ffff}', false),
                    ('\u{0}', false),
                    ('\u{1f}', false),
                    ('\u{fffd}', true),
                    ('\u{1fffe}', true),
                    ('\u{10ffff}', true),
                    ('\u{f000}', true),
                    ('\t', true),
                    ('\r', true),
                    ('\n', true),
                ] {
                    input.clear();
                    input.extend(std::iter::repeat_n('a', offset));
                    input.push(ch);
                    for suffix in ["", "한글 mixed text\r\n"] {
                        let end = input.len();
                        input.push_str(suffix);
                        assert_eq!(validate_text(&input).is_ok(), expected, "{offset} {ch:?}");
                        input.truncate(end);
                    }
                }
            }
        }
    }

    #[test]
    fn character_references_are_still_checked_after_input_validation() {
        for xml in [r#"<r a="&#1;"/>"#, "<r>&#x1;</r>", "<r>ok&#1;</r>"] {
            assert!(
                matches!(
                    parse_xml(xml.as_bytes(), &Limits::default()),
                    Err(XmlError::Malformed(message)) if message.contains("illegal XML character")
                ),
                "{xml}"
            );
        }
        let doc = parse_xml(
            br#"<r a="x&#x20;&amp;y"> &#x41;&lt;</r>"#,
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(doc.root.attr("a"), Some("x &y"));
        assert_eq!(doc.root.text, " A<");
    }

    #[test]
    fn malformed_or_unbounded_xml_fails_explicitly() {
        for xml in [
            "<r><a></r>",
            "<r/><r/>",
            "<r>&unknown;</r>",
            "<x:r/>",
            "<r a='1' a='2'/>",
            "<r>&#1;</r>",
            "<!DOCTYPE r [<!ENTITY x 'abc'>]><r>&x;</r>",
        ] {
            assert!(
                parse_xml(xml.as_bytes(), &Limits::default()).is_err(),
                "{xml}"
            );
        }
        let limits = Limits {
            max_xml_depth: 2,
            ..Limits::default()
        };
        assert!(matches!(
            parse_xml(b"<r><a><b/></a></r>", &limits),
            Err(XmlError::Limit(_))
        ));
        let limits = Limits {
            max_xml_nodes: 2,
            ..Limits::default()
        };
        assert!(matches!(
            parse_xml(b"<r><a/><b/></r>", &limits),
            Err(XmlError::Limit(_))
        ));
        let limits = Limits {
            max_xml_retained_bytes: 1,
            ..Limits::default()
        };
        assert!(matches!(
            parse_xml(b"<r/>", &limits),
            Err(XmlError::Limit(_))
        ));
    }

    #[test]
    fn row_streaming_budgets_peak_memory_but_counts_the_complete_input() {
        let mut xml = format!(
            r#"<worksheet xmlns="{SPREADSHEET_NS}"><dimension ref="A1:A1000"/><sheetData>"#
        );
        for row in 1..=1000 {
            xml.push_str(&format!(
                r#"<row r="{row}"><c r="A{row}"><v>{row}</v></c></row>"#
            ));
        }
        xml.push_str("</sheetData><mergeCells><mergeCell ref=\"B1:C1\"/></mergeCells></worksheet>");
        let limits = Limits {
            max_xml_retained_bytes: 16 * 1024,
            ..Limits::default()
        };
        assert!(matches!(
            parse_xml(xml.as_bytes(), &limits),
            Err(XmlError::Limit(_))
        ));
        let mut count = 0;
        let document = parse_xml_rows::<XmlError>(xml.as_bytes(), &limits, |row| {
            count += 1;
            assert_eq!(
                row.child("c").unwrap().child("v").unwrap().text,
                count.to_string()
            );
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 1000);
        assert!(
            document
                .root
                .child("sheetData")
                .unwrap()
                .children
                .is_empty()
        );
        assert!(document.root.child("mergeCells").is_some());
        assert!(
            document
                .raw_elements
                .contains(&(Some(SPREADSHEET_NS.to_owned()), "c".to_owned()))
        );
        let limits = Limits {
            max_xml_nodes: 10,
            ..limits
        };
        assert!(matches!(
            parse_xml_rows::<XmlError>(xml.as_bytes(), &limits, |_| Ok(())),
            Err(XmlError::Limit(_))
        ));
    }

    #[test]
    fn shared_string_streaming_preserves_rich_records_and_complete_inventory() {
        let mut xml = format!(
            r#"<sst xmlns="{STRICT_SPREADSHEET_NS}" count="1000"><!-- formatting and phonetics stay in each record -->"#
        );
        for index in 0..1000 {
            xml.push_str(&format!(
                r#"<si><r><rPr><b/><color rgb="FF00FF00"/></rPr><t xml:space="preserve"> A{index} </t></r><rPh sb="0" eb="1"><t>hint</t></rPh></si>"#
            ));
        }
        xml.push_str("<extLst><ext uri=\"opaque\"/></extLst></sst>");
        let limits = Limits {
            max_xml_retained_bytes: 16 * 1024,
            ..Limits::default()
        };
        assert!(matches!(
            parse_xml(xml.as_bytes(), &limits),
            Err(XmlError::Limit(_))
        ));
        let mut count = 0;
        let document =
            parse_xml_records::<XmlError>(xml.as_bytes(), &limits, "sst", "si", |item| {
                assert_eq!(item.namespace(), Some(STRICT_SPREADSHEET_NS));
                let run = item.child("r").unwrap();
                assert_eq!(run.child("t").unwrap().text, format!(" A{count} "));
                assert_eq!(
                    run.child("t").unwrap().attr_ns(XML_NS, "space"),
                    Some("preserve")
                );
                assert_eq!(
                    run.child("rPr")
                        .unwrap()
                        .child("color")
                        .unwrap()
                        .attr("rgb"),
                    Some("FF00FF00")
                );
                assert_eq!(item.child("rPh").unwrap().attr("eb"), Some("1"));
                count += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(count, 1000);
        assert_eq!(document.root.attr("count"), Some("1000"));
        assert!(document.root.children_named("si").next().is_none());
        assert!(document.root.child("extLst").is_some());
        assert!(document.rich_text_runs);
        assert_eq!(document.rich_text_nodes, 2000);
        assert_eq!(document.extension_elements, 2);
        assert!(
            document
                .raw_elements
                .contains(&(Some(STRICT_SPREADSHEET_NS.into()), "rPh".into()))
        );
        let limits = Limits {
            max_xml_nodes: 100,
            ..limits
        };
        assert!(matches!(
            parse_xml_records::<XmlError>(xml.as_bytes(), &limits, "sst", "si", |_| Ok(())),
            Err(XmlError::Limit(_))
        ));
    }

    #[test]
    fn compatibility_wrapped_records_stream_in_order_without_cumulative_memory() {
        let mut xml =
            format!(r#"<sst xmlns="{SPREADSHEET_NS}" xmlns:mc="{MC_NS}" xmlns:u="urn:unknown">"#);
        for index in 0..500 {
            xml.push_str(&format!(r#"<mc:AlternateContent><mc:Choice Requires="u"><si><t>ignored</t><extLst/></si></mc:Choice><mc:Fallback><si><t>{index}</t></si></mc:Fallback></mc:AlternateContent>"#));
        }
        xml.push_str("<si><t>last</t></si></sst>");
        let limits = Limits {
            max_xml_retained_bytes: 16 * 1024,
            ..Limits::default()
        };
        let mut texts = Vec::new();
        let document =
            parse_xml_records::<XmlError>(xml.as_bytes(), &limits, "sst", "si", |item| {
                texts.push(item.child("t").unwrap().text.clone());
                Ok(())
            })
            .unwrap();
        assert_eq!(
            texts,
            (0..500)
                .map(|index| index.to_string())
                .chain(["last".into()])
                .collect::<Vec<_>>()
        );
        assert_eq!(document.alternate_fallbacks, 500);
        assert_eq!(document.extension_elements, 500);
        assert!(document.root.children.is_empty());
        let inventory = parse_xml_inventory(xml.as_bytes(), &limits).unwrap();
        assert_eq!(inventory.alternate_fallbacks, document.alternate_fallbacks);
        assert_eq!(inventory.raw_elements, document.raw_elements);
        assert_eq!(inventory.namespace_uris, document.namespace_uris);
    }

    #[test]
    fn wrapped_worksheet_rows_do_not_retain_following_implicit_rows() {
        let mut xml = format!(
            r#"<worksheet xmlns="{SPREADSHEET_NS}" xmlns:mc="{MC_NS}" xmlns:u="urn:unknown"><sheetData><mc:AlternateContent><mc:Choice Requires="u"><row><c><v>ignored</v></c></row></mc:Choice><mc:Fallback><row><c><v>first</v></c></row></mc:Fallback></mc:AlternateContent>"#
        );
        for index in 1..1000 {
            xml.push_str(&format!("<row><c><v>{index}</v></c></row>"));
        }
        xml.push_str("</sheetData><mergeCells><mergeCell ref=\"B1:C1\"/></mergeCells></worksheet>");
        let limits = Limits {
            max_xml_retained_bytes: 16 * 1024,
            ..Limits::default()
        };
        let mut count = 0;
        let document = parse_xml_rows::<XmlError>(xml.as_bytes(), &limits, |row| {
            let value = &row.child("c").unwrap().child("v").unwrap().text;
            if count == 0 {
                assert_eq!(value, "first");
            } else {
                assert_eq!(value, &count.to_string());
            }
            assert!(row.attr("r").is_none());
            count += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(count, 1000);
        assert!(
            document
                .root
                .child("sheetData")
                .unwrap()
                .children
                .is_empty()
        );
        assert!(document.root.child("mergeCells").is_some());
        assert_eq!(document.alternate_fallbacks, 1);
    }

    #[test]
    fn record_streams_are_namespace_scoped_and_preserve_callback_errors() {
        let beta =
            format!(r#"<sst xmlns="{BETA_SPREADSHEET_NS}"><sstItem><t>beta</t></sstItem></sst>"#);
        let mut texts = Vec::new();
        parse_xml_records::<XmlError>(beta.as_bytes(), &Limits::default(), "sst", "si", |item| {
            texts.push(item.child("t").unwrap().text.clone());
            Ok(())
        })
        .unwrap();
        assert_eq!(texts, ["beta"]);
        let mut count = 0;
        let foreign = br#"<sst xmlns="urn:foreign"><si><t>opaque</t></si></sst>"#;
        let document =
            parse_xml_records::<XmlError>(foreign, &Limits::default(), "sst", "si", |_| {
                count += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(count, 0);
        assert!(document.root.child("si").is_some());
        #[derive(Debug)]
        enum ConsumerError {
            Xml,
            Stopped(u32),
        }
        impl From<XmlError> for ConsumerError {
            fn from(_: XmlError) -> Self {
                Self::Xml
            }
        }
        let error = parse_xml_records::<ConsumerError>(
            beta.as_bytes(),
            &Limits::default(),
            "sst",
            "si",
            |_| Err(ConsumerError::Stopped(42)),
        )
        .unwrap_err();
        assert!(matches!(error, ConsumerError::Stopped(42)));
    }

    #[test]
    fn pivot_cache_inventory_streams_records_with_global_limits_and_raw_evidence() {
        let mut xml = format!(r#"<pivotCacheRecords xmlns="{SPREADSHEET_NS}" count="1000">"#);
        for _ in 0..1000 {
            xml.push_str(r#"<r><x v="1"/><s v="_x0041_"/></r>"#);
        }
        xml.push_str("<extLst><ext uri=\"opaque\"/></extLst></pivotCacheRecords>");
        let limits = Limits {
            max_xml_retained_bytes: 16 * 1024,
            ..Limits::default()
        };
        assert!(matches!(
            parse_xml(xml.as_bytes(), &limits),
            Err(XmlError::Limit(_))
        ));
        let inventory = parse_xml_inventory(xml.as_bytes(), &limits).unwrap();
        assert_eq!(inventory.root.attr("count"), Some("1000"));
        assert!(inventory.root.children_named("r").next().is_none());
        assert!(inventory.root.child("extLst").is_some());
        assert!(inventory.has_ooxml_text_escapes);
        assert_eq!(inventory.rich_text_nodes, 0);
        assert!(
            inventory
                .raw_elements
                .contains(&(Some(SPREADSHEET_NS.into()), "x".into()))
        );
        let limits = Limits {
            max_xml_nodes: 100,
            ..limits
        };
        assert!(matches!(
            parse_xml_inventory(xml.as_bytes(), &limits),
            Err(XmlError::Limit(_))
        ));
    }

    #[test]
    fn identifier_escape_inventory_agrees_after_streaming_and_branch_discard() {
        for (body, expected) in [
            (r#"<v:shape id="_x0000_s1"/>"#, false),
            (r#"<v:textbox>_x0000_</v:textbox>"#, true),
        ] {
            let xml = format!(
                r#"<worksheet xmlns="{SPREADSHEET_NS}" xmlns:mc="{MC_NS}"
                    xmlns:v="urn:schemas-microsoft-com:vml" xmlns:u="urn:unknown">
                    <sheetData><row r="1"><mc:AlternateContent>
                    <mc:Choice Requires="u">{body}</mc:Choice>
                    <mc:Fallback><c r="A1"><v>1</v></c></mc:Fallback>
                    </mc:AlternateContent></row></sheetData></worksheet>"#
            );
            let limits = Limits::default();
            let complete = parse_xml(xml.as_bytes(), &limits).unwrap();
            let inventory = parse_xml_inventory(xml.as_bytes(), &limits).unwrap();
            let streamed = parse_xml_rows::<XmlError>(xml.as_bytes(), &limits, |_| Ok(())).unwrap();
            for document in [complete, inventory, streamed] {
                assert_eq!(document.has_ooxml_text_escapes, expected, "{body}");
                assert_eq!(document.alternate_fallbacks, 1);
            }
        }
    }

    #[test]
    fn rich_node_inventory_counts_empty_runs_and_nonselected_branches_in_scope() {
        let xml = format!(
            r#"<sst xmlns="{SPREADSHEET_NS}" xmlns:mc="{MC_NS}" xmlns:u="urn:unknown"><si><r/><rPh/><phoneticPr/><mc:AlternateContent><mc:Choice Requires="u"><r><t>hidden</t></r></mc:Choice><mc:Fallback><r><t>shown</t></r></mc:Fallback></mc:AlternateContent></si><r/><u:si><r/></u:si></sst>"#
        );
        let document = parse_xml_inventory(xml.as_bytes(), &Limits::default()).unwrap();
        assert_eq!(document.rich_text_nodes, 5);
        let xml = format!(
            r#"<comments xmlns="{SPREADSHEET_NS}"><comment><text><r/><rPh/><phoneticPr/></text></comment></comments>"#
        );
        let document = parse_xml(xml.as_bytes(), &Limits::default()).unwrap();
        assert_eq!(document.rich_text_nodes, 3);
    }

    #[test]
    fn adjacent_entity_and_cdata_events_share_text_boundaries() {
        let xml = format!(
            "<r>{}<b/>tail<![CDATA[ text]]>&amp;</r>",
            "&amp;".repeat(5000)
        );
        let limits = Limits {
            max_xml_retained_bytes: 16 * 1024,
            ..Limits::default()
        };
        let document = parse_xml(xml.as_bytes(), &limits).unwrap();
        assert_eq!(document.root.text_boundaries.len(), 2);
        assert_eq!(
            document.root.descendant_text(),
            format!("{}tail text&", "&".repeat(5000))
        );
        assert_eq!(document.root.text, document.root.descendant_text());
    }

    #[test]
    fn standard_drawing_namespaces_select_choices_without_enabling_extensions() {
        for namespace in [
            DRAWING_MAIN_NS,
            STRICT_DRAWING_MAIN_NS,
            SPREADSHEET_DRAWING_NS,
            STRICT_SPREADSHEET_DRAWING_NS,
        ] {
            let xml = format!(
                r#"<r xmlns:mc="{MC_NS}" xmlns:core="{namespace}" xmlns:ext="urn:drawing-extension">before<mc:AlternateContent><mc:Choice Requires="ext"><ext:future>extension</ext:future></mc:Choice><mc:Choice Requires="core"><core:item marker="selected">chosen</core:item></mc:Choice><mc:Fallback><fallback>fallback</fallback></mc:Fallback></mc:AlternateContent>after</r>"#
            );
            let document = parse_xml(xml.as_bytes(), &Limits::default()).unwrap();
            assert_eq!(document.alternate_choices, 1, "{namespace}");
            assert_eq!(document.alternate_fallbacks, 0);
            assert_eq!(document.root.descendant_text(), "beforechosenafter");
            let selected = document.root.children_ns(namespace, "item").next().unwrap();
            assert_eq!(selected.attr("marker"), Some("selected"));
            assert!(
                document
                    .raw_elements
                    .contains(&(Some("urn:drawing-extension".into()), "future".into()))
            );
            assert!(document.raw_elements.contains(&(None, "fallback".into())));
        }
        let xml = format!(
            r#"<r xmlns:mc="{MC_NS}" xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main"><mc:AlternateContent><mc:Choice Requires="a14"><a14:future>extension</a14:future></mc:Choice><mc:Fallback><fallback>selected fallback</fallback></mc:Fallback></mc:AlternateContent></r>"#
        );
        let document = parse_xml(xml.as_bytes(), &Limits::default()).unwrap();
        assert_eq!(document.alternate_choices, 0);
        assert_eq!(document.alternate_fallbacks, 1);
        assert_eq!(document.root.descendant_text(), "selected fallback");
        assert!(document.raw_elements.contains(&(
            Some("http://schemas.microsoft.com/office/drawing/2010/main".into()),
            "future".into()
        )));
    }

    #[test]
    fn drawing_shape_choice_preserves_selected_identity_and_raw_fallback_inventory() {
        for namespace in [SPREADSHEET_DRAWING_NS, STRICT_SPREADSHEET_DRAWING_NS] {
            let xml = format!(
                r#"<xdr:wsDr xmlns:xdr="{namespace}" xmlns:mc="{MC_NS}"><mc:AlternateContent><mc:Choice Requires="xdr"><xdr:twoCellAnchor><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="10" name="chosen shape"/></xdr:nvSpPr></xdr:sp></xdr:twoCellAnchor></mc:Choice><mc:Fallback><xdr:twoCellAnchor><xdr:sp><xdr:nvSpPr><xdr:cNvPr id="99" name="fallback shape"/></xdr:nvSpPr><xdr:extLst><xdr:ext/></xdr:extLst></xdr:sp></xdr:twoCellAnchor></mc:Fallback></mc:AlternateContent></xdr:wsDr>"#
            );
            let document = parse_xml(xml.as_bytes(), &Limits::default()).unwrap();
            let identity = document
                .root
                .child("twoCellAnchor")
                .unwrap()
                .child("sp")
                .unwrap()
                .child("nvSpPr")
                .unwrap()
                .child("cNvPr")
                .unwrap();
            assert_eq!(identity.attr("id"), Some("10"));
            assert_eq!(identity.attr("name"), Some("chosen shape"));
            assert_eq!(document.alternate_choices, 1);
            assert_eq!(document.extension_elements, 2);
            assert!(
                document
                    .raw_elements
                    .contains(&(Some(namespace.into()), "extLst".into()))
            );
        }
    }

    #[test]
    fn chart_choices_select_standard_charts_only_in_chart_mode() {
        for chart_ns in [
            CHART_NS,
            STRICT_CHART_NS,
            "http://schemas.microsoft.com/office/drawing/2014/chartex",
        ] {
            let standard_chart = matches!(chart_ns, CHART_NS | STRICT_CHART_NS);
            let xml = format!(
                r#"<x:wsDr xmlns:x="{SPREADSHEET_DRAWING_NS}" xmlns:c="{chart_ns}" xmlns:a="{DRAWING_MAIN_NS}" xmlns:mc="{MC_NS}"><mc:AlternateContent><mc:Choice Requires="c a"><x:twoCellAnchor><c:chart/></x:twoCellAnchor></mc:Choice><mc:Fallback><x:oneCellAnchor><x:pic/><x:sp/></x:oneCellAnchor></mc:Fallback></mc:AlternateContent></x:wsDr>"#
            );
            let document = parse_xml(xml.as_bytes(), &Limits::default()).unwrap();
            assert!(document.root.child("twoCellAnchor").is_none());
            let fallback = document.root.child("oneCellAnchor").unwrap();
            assert!(fallback.child("pic").is_some());
            assert!(fallback.child("sp").is_some());
            assert_eq!(document.alternate_choices, 0);
            assert_eq!(document.alternate_fallbacks, 1);
            assert!(
                document
                    .raw_elements
                    .contains(&(Some(chart_ns.into()), "chart".into()))
            );
            let required = format!(
                r#"<x:wsDr xmlns:x="{SPREADSHEET_DRAWING_NS}" xmlns:c="{chart_ns}" xmlns:mc="{MC_NS}" mc:MustUnderstand="c"/>"#
            );
            assert!(parse_xml(required.as_bytes(), &Limits::default()).is_err());

            let charts = parse_xml_with_charts(xml.as_bytes(), &Limits::default()).unwrap();
            assert_eq!(charts.root.child("twoCellAnchor").is_some(), standard_chart);
            assert_eq!(charts.root.child("oneCellAnchor").is_none(), standard_chart);
            assert_eq!(charts.alternate_choices, u64::from(standard_chart));
            assert_eq!(charts.alternate_fallbacks, u64::from(!standard_chart));
            assert!(parse_xml_with_charts(required.as_bytes(), &Limits::default()).is_err());
        }
    }

    #[test]
    fn observer_retains_complete_outermost_extension_trees_before_nested_mc_selection() {
        let xml = format!(
            r#"<worksheet xmlns="{SPREADSHEET_NS}" xmlns:mc="{MC_NS}" xmlns:u="urn:vendor"><sheetData><row r="1" u:flag="original"><c r="A1"><v>1</v></c><extLst><ext uri="vendor"><u:root>before<mc:AlternateContent><mc:Choice Requires="u"><u:discarded>ignored</u:discarded></mc:Choice><mc:Fallback><u:selected>effective</u:selected></mc:Fallback></mc:AlternateContent>after</u:root></ext></extLst></row></sheetData></worksheet>"#
        );
        let mut roots = Vec::new();
        let mut qualified = Vec::new();
        let mut ordinals = Vec::new();
        let document = parse_xml_inventory_with_observer::<XmlError>(
            xml.as_bytes(),
            &Limits::default(),
            |node, ancestors| {
                ordinals.push(node.source_element_index());
                if node.local_name() == "row" {
                    assert_eq!(
                        ancestors
                            .iter()
                            .map(XmlNode::local_name)
                            .collect::<Vec<_>>(),
                        ["worksheet", "sheetData"]
                    );
                    qualified.push((
                        node.attr("r").unwrap().to_owned(),
                        node.attr_ns("urn:vendor", "flag").unwrap().to_owned(),
                    ));
                }
                if node.local_name() == "extLst"
                    && !ancestors
                        .iter()
                        .any(|ancestor| matches!(ancestor.local_name(), "extLst" | "ext"))
                {
                    assert_eq!(ancestors.last().unwrap().local_name(), "row");
                    let raw = node.child("ext").unwrap().child("root").unwrap();
                    let alternate = raw.child("AlternateContent").unwrap();
                    assert!(
                        alternate
                            .child("Choice")
                            .unwrap()
                            .child("discarded")
                            .is_some()
                    );
                    assert!(
                        alternate
                            .child("Fallback")
                            .unwrap()
                            .child("selected")
                            .is_some()
                    );
                    assert_eq!(raw.descendant_text(), "beforeignoredeffectiveafter");
                    assert_eq!(
                        raw.text_segments().collect::<Vec<_>>(),
                        [(0, "before"), (1, "after")]
                    );
                    roots.push(node.source_element_index());
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(qualified, [("1".into(), "original".into())]);
        assert_eq!(roots.len(), 1);
        ordinals.sort_unstable();
        assert_eq!(ordinals, (1..=13).collect::<Vec<_>>());
        assert_eq!(document.root.source_element_index(), 1);
        assert_eq!(document.alternate_fallbacks, 1);
        assert!(
            document
                .root
                .child("sheetData")
                .unwrap()
                .children
                .is_empty()
        );
    }

    #[test]
    fn observer_sees_each_original_mc_wrapped_record_once_including_unselected_rows() {
        let xml = format!(
            r#"<worksheet xmlns="{SPREADSHEET_NS}" xmlns:mc="{MC_NS}" xmlns:u="urn:vendor"><sheetData><mc:AlternateContent><mc:Choice Requires="u"><row r="10" u:flag="discarded"/></mc:Choice><mc:Fallback><row r="1" u:flag="selected"/></mc:Fallback></mc:AlternateContent><row r="2" u:flag="following"/></sheetData></worksheet>"#
        );
        let mut rows = Vec::new();
        let mut raw_wrappers = 0;
        let document = parse_xml_inventory_with_observer::<XmlError>(
            xml.as_bytes(),
            &Limits::default(),
            |node, ancestors| {
                if node.local_name() == "row" {
                    rows.push((
                        node.attr("r").unwrap().to_owned(),
                        node.attr_ns("urn:vendor", "flag").unwrap().to_owned(),
                        ancestors.last().unwrap().local_name().to_owned(),
                        node.source_element_index(),
                    ));
                }
                if node.is(MC_NS, "AlternateContent") {
                    assert!(node.child("Choice").unwrap().child("row").is_some());
                    assert!(node.child("Fallback").unwrap().child("row").is_some());
                    raw_wrappers += 1;
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            rows,
            [
                ("10".into(), "discarded".into(), "Choice".into(), 5),
                ("1".into(), "selected".into(), "Fallback".into(), 7),
                ("2".into(), "following".into(), "sheetData".into(), 8)
            ]
        );
        assert_eq!(raw_wrappers, 1);
        assert_eq!(document.alternate_fallbacks, 1);
        assert!(
            document
                .root
                .child("sheetData")
                .unwrap()
                .children
                .is_empty()
        );
    }

    #[test]
    fn observer_inventory_streams_many_rows_with_global_validation_and_typed_errors() {
        let mut xml =
            format!(r#"<worksheet xmlns="{SPREADSHEET_NS}" xmlns:u="urn:vendor"><sheetData>"#);
        for index in 1..=1000 {
            xml.push_str(&format!(
                r#"<row r="{index}" u:flag="saved"><c><v>{index}</v></c></row>"#
            ));
        }
        xml.push_str("</sheetData></worksheet>");
        let limits = Limits {
            max_xml_retained_bytes: 16 * 1024,
            ..Limits::default()
        };
        let mut count = 0;
        let mut rows = 0;
        let document = parse_xml_inventory_with_observer::<XmlError>(
            xml.as_bytes(),
            &limits,
            |node, ancestors| {
                count += 1;
                if node.local_name() == "row" {
                    rows += 1;
                    assert_eq!(node.attr_ns("urn:vendor", "flag"), Some("saved"));
                    assert_eq!(ancestors.len(), 2);
                    assert_eq!(
                        node.child("c").unwrap().child("v").unwrap().text,
                        rows.to_string()
                    );
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(rows, 1000);
        assert_eq!(count, 3002);
        assert!(
            document
                .root
                .child("sheetData")
                .unwrap()
                .children
                .is_empty()
        );
        let limits = Limits {
            max_xml_nodes: 20,
            ..limits
        };
        assert!(matches!(
            parse_xml_inventory_with_observer::<XmlError>(xml.as_bytes(), &limits, |_, _| Ok(())),
            Err(XmlError::Limit(_))
        ));
        #[derive(Debug)]
        enum ObservedError {
            Xml,
            Stopped(u32),
        }
        impl From<XmlError> for ObservedError {
            fn from(_: XmlError) -> Self {
                Self::Xml
            }
        }
        let error = parse_xml_inventory_with_observer::<ObservedError>(
            xml.as_bytes(),
            &Limits::default(),
            |_, _| Err(ObservedError::Stopped(42)),
        )
        .unwrap_err();
        assert!(matches!(error, ObservedError::Stopped(42)));
        assert!(
            parse_xml_inventory_with_observer::<XmlError>(
                b"<r><a/></mismatch>",
                &Limits::default(),
                |_, _| Ok(())
            )
            .is_err()
        );
        assert!(
            parse_xml_inventory_with_observer::<XmlError>(
                b"<!DOCTYPE r><r/>",
                &Limits::default(),
                |_, _| Ok(())
            )
            .is_err()
        );
    }

    #[test]
    fn observer_keeps_foreign_root_subtrees_intact_and_ordinals_survive_selection() {
        let xml = format!(
            r#"<u:root xmlns="{SPREADSHEET_NS}" xmlns:u="urn:vendor" xmlns:mc="{MC_NS}"><worksheet><sheetData><row r="1"/></sheetData></worksheet><mc:AlternateContent><mc:Choice Requires="u"><u:hidden/></mc:Choice><mc:Fallback><u:shown/></mc:Fallback></mc:AlternateContent></u:root>"#
        );
        let mut root_seen = false;
        let document = parse_xml_inventory_with_observer::<XmlError>(
            xml.as_bytes(),
            &Limits::default(),
            |node, ancestors| {
                if ancestors.is_empty() {
                    assert_eq!(
                        node.child("worksheet")
                            .unwrap()
                            .child("sheetData")
                            .unwrap()
                            .children
                            .len(),
                        1
                    );
                    assert!(
                        node.child("AlternateContent")
                            .unwrap()
                            .child("Choice")
                            .unwrap()
                            .child("hidden")
                            .is_some()
                    );
                    root_seen = true;
                }
                Ok(())
            },
        )
        .unwrap();
        assert!(root_seen);
        assert_eq!(
            document.root.child("shown").unwrap().source_element_index(),
            9
        );
        assert_eq!(
            document
                .root
                .child("worksheet")
                .unwrap()
                .child("sheetData")
                .unwrap()
                .child("row")
                .unwrap()
                .source_element_index(),
            4
        );
    }

    #[test]
    fn observer_streams_shared_strings_and_pivot_records_without_losing_attributes() {
        for (namespace, container, record) in [
            (SPREADSHEET_NS, "sst", "si"),
            (BETA_SPREADSHEET_NS, "sst", "sstItem"),
            (BETA2_SPREADSHEET_NS, "sst", "si"),
            (BETA2_TR_SPREADSHEET_NS, "sst", "si"),
            (STRICT_SPREADSHEET_NS, "pivotCacheRecords", "r"),
            (SPREADSHEET_NS, "calcChain", "c"),
        ] {
            let mut xml = format!(r#"<{container} xmlns="{namespace}" xmlns:u="urn:vendor">"#);
            for index in 0..1000 {
                xml.push_str(&format!(
                    r#"<{record} u:index="{index}"><u:metadata>saved</u:metadata></{record}>"#
                ));
            }
            xml.push_str(&format!("</{container}>"));
            let limits = Limits {
                max_xml_retained_bytes: 16 * 1024,
                ..Limits::default()
            };
            let mut count = 0;
            let document = parse_xml_inventory_with_observer::<XmlError>(
                xml.as_bytes(),
                &limits,
                |node, ancestors| {
                    if node.local_name() == record {
                        assert_eq!(
                            node.attr_ns("urn:vendor", "index"),
                            Some(count.to_string().as_str())
                        );
                        assert_eq!(node.child("metadata").unwrap().text, "saved");
                        assert_eq!(ancestors.len(), 1);
                        assert_eq!(ancestors[0].local_name(), container);
                        count += 1;
                    }
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(count, 1000, "{namespace}/{container}/{record}");
            assert!(document.root.children.is_empty());
        }
        let xml = format!(
            "<u:root xmlns:u=\"urn:vendor\">{}</u:root>",
            "<u:child/>".repeat(100)
        );
        let limits = Limits {
            max_xml_retained_bytes: 16 * 1024,
            ..Limits::default()
        };
        assert!(matches!(
            parse_xml_inventory_with_observer::<XmlError>(xml.as_bytes(), &limits, |_, _| Ok(())),
            Err(XmlError::Limit(_))
        ));
    }

    #[test]
    fn optional_mc_skip_required_namespaces_and_selected_text_are_observable() {
        let optional = format!(
            r#"<r xmlns:mc="{MC_NS}" xmlns:x="urn:unknown">A<mc:AlternateContent><mc:Choice Requires="x"><v>hidden</v></mc:Choice></mc:AlternateContent>B</r>"#
        );
        let document = parse_xml(optional.as_bytes(), &Limits::default()).unwrap();
        assert_eq!(document.alternate_unsupported, 1);
        assert_eq!(document.root.descendant_text(), "AB");
        let required =
            format!(r#"<r xmlns:mc="{MC_NS}" xmlns:x="urn:unknown" mc:MustUnderstand="x"/>"#);
        assert!(matches!(
            parse_xml(required.as_bytes(), &Limits::default()),
            Err(XmlError::Unsupported(_))
        ));
        let text = format!(
            r#"<r xmlns:mc="{MC_NS}" xmlns:s="{SPREADSHEET_NS}">A<mc:AlternateContent><mc:Choice Requires="s">B<v>C</v>D</mc:Choice><mc:Fallback>wrong</mc:Fallback></mc:AlternateContent>E</r>"#
        );
        let document = parse_xml(text.as_bytes(), &Limits::default()).unwrap();
        assert_eq!(document.root.descendant_text(), "ABCDE");
        let invalid = format!(
            r#"<r xmlns:mc="{MC_NS}" xmlns:s="{SPREADSHEET_NS}"><mc:AlternateContent><mc:Choice Requires="s"/><mc:Fallback/><mc:Fallback/></mc:AlternateContent></r>"#
        );
        assert!(parse_xml(invalid.as_bytes(), &Limits::default()).is_err());
    }

    #[test]
    fn names_are_bounded_and_namespace_identity_uses_normalized_values() {
        let oversized = format!("<{}/>", "n".repeat(4097));
        assert!(matches!(
            parse_xml(oversized.as_bytes(), &Limits::default()),
            Err(XmlError::Limit(_))
        ));
        let oversized = format!("<r xmlns:p='{}'/>", "u".repeat(4097));
        assert!(matches!(
            parse_xml(oversized.as_bytes(), &Limits::default()),
            Err(XmlError::Limit(_))
        ));
        let document = parse_xml(
            br#"<r xmlns:a="urn:a&amp;b" a:id="value"/>"#,
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(document.root.attr_ns("urn:a&b", "id"), Some("value"));
        assert!(
            parse_xml(
                br#"<r xmlns:a="urn:test&#x2F;part" xmlns:b="urn:test/part" a:id="1" b:id="2"/>"#,
                &Limits::default()
            )
            .is_err()
        );
        assert!(
            parse_xml(
                br#"<r xmlns="http://www.w3.org/XML/1998/namespace"/>"#,
                &Limits::default()
            )
            .is_err()
        );
        let document = parse_xml(
            br#"<r xmlns:xml="http://www.w3.org/XML/1998/namespac&#x65;" xml:lang="ko"/>"#,
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(document.root.attr_ns(XML_NS, "lang"), Some("ko"));
    }
}
