//! Content-based OOXML identification and bounded ZIP access.
//!
//! The original compressed bytes are retained. Every member is checked once by
//! streaming decompression before the package is opened.

use crate::{
    limits::{LimitError, Limits},
    xml::{self, XmlError, XmlNode, parse_xml},
};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Cursor, Read},
    path::Path,
    time::Instant,
};
use zip::ZipArchive;

mod zip_directory;

const OLE_MAGIC: &[u8] = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1";
const LEGACY_HANCELL_MAGIC: &[u8] = b"HCell Document File V2010 ";
const OFFICE_DOCUMENT_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
const STRICT_OFFICE_DOCUMENT_REL: &str =
    "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument";
const WORKBOOK_PART: &str = "xl/workbook.xml";
const WORKBOOK_RELS: &str = "xl/_rels/workbook.xml.rels";
const CONTENT_TYPES_PART: &str = "[Content_Types].xml";
const ROOT_RELS: &str = "_rels/.rels";
const MAX_CACHE_INPUT_BYTES: u64 = 32 * 1024;
const MAX_OPENING_CACHE_BYTES: u64 = 32 * 1024;
const MAX_OPENING_CACHE_PARTS: usize = 32;
const MAX_VERIFIED_XML_BYTES: u64 = 64 * 1024;
const MAX_VERIFIED_XML_PARTS: usize = 32;
const WORKSHEET_CONTENT_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";
const CHARTSHEET_CONTENT_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageFormat {
    OoxmlSpreadsheet,
    HanCell2010Binary,
    OleCompound,
    Encrypted,
    ZipWithoutWorkbook,
    Unknown,
}

#[derive(Debug, thiserror::Error)]
pub enum PackageError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("malformed package: {0}")]
    MalformedPackage(String),
    #[error("unsupported format {format:?}: {reason}")]
    UnsupportedFormat {
        format: PackageFormat,
        reason: String,
    },
    #[error("missing package part: {0}")]
    MissingPart(String),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Xml(#[from] XmlError),
}

pub(crate) fn read_input_bytes(path: &Path, max_input_bytes: u64) -> Result<Vec<u8>, PackageError> {
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    read_input_with_size(file, metadata.len(), metadata.is_file(), max_input_bytes)
}

fn read_input_with_size(
    reader: impl Read,
    declared_bytes: u64,
    regular_file: bool,
    max_input_bytes: u64,
) -> Result<Vec<u8>, PackageError> {
    const MAX_INITIAL_CAPACITY: u64 = 64 * 1024;
    Limits::check("input bytes", declared_bytes, max_input_bytes)?;
    // Leave one byte to detect EOF without growing an exactly filled buffer.
    let mut bytes = if regular_file && (1..MAX_INITIAL_CAPACITY).contains(&declared_bytes) {
        Vec::with_capacity(declared_bytes as usize + 1)
    } else {
        Vec::new()
    };
    reader
        .take(max_input_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    Limits::check("input bytes", bytes.len() as u64, max_input_bytes)?;
    Ok(bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetMode {
    Internal,
    External,
}

#[derive(Debug, Clone)]
pub struct Relationship {
    pub id: String,
    pub relationship_type: String,
    /// Original target evidence; never fetched for external relationships.
    pub target: String,
    pub target_mode: TargetMode,
    /// A canonical package member path for internal targets, when it exists.
    /// Missing targets retain their safely resolved lexical path for diagnosis.
    pub resolved_target: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ContentTypes {
    pub defaults: BTreeMap<String, String>,
    pub overrides: BTreeMap<String, String>,
}

/// A nonconforming package detail accepted without changing part contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageCompatibilityWarning {
    pub code: &'static str,
    pub part: Option<String>,
    pub message: String,
}

impl ContentTypes {
    pub fn get(&self, part: &str) -> Option<&str> {
        self.overrides
            .get(&part.to_ascii_lowercase())
            .or_else(|| {
                part.rsplit_once('.')
                    .and_then(|(_, ext)| self.defaults.get(&ext.to_ascii_lowercase()))
            })
            .map(String::as_str)
    }
}

#[derive(Debug, Clone)]
struct Part {
    index: usize,
    expanded_bytes: u64,
    compressed_bytes: u64,
}

pub struct Package {
    archive: RefCell<ZipArchive<Cursor<Vec<u8>>>>,
    verified_xml: BTreeMap<usize, Vec<u8>>,
    inventoried_opening_xml: BTreeSet<usize>,
    parts: BTreeMap<String, Part>,
    canonical_names: BTreeMap<String, String>,
    limits: Limits,
    started: Instant,
    sha256: String,
    input_bytes: u64,
    expanded_bytes: u64,
    workbook_part: String,
    content_types: ContentTypes,
    relationships: BTreeMap<String, Vec<Relationship>>,
    compatibility_warnings: Vec<PackageCompatibilityWarning>,
    unaddressable_external_relationship_sources: BTreeSet<String>,
}

impl std::fmt::Debug for Package {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Package")
            .field("sha256", &self.sha256)
            .field("input_bytes", &self.input_bytes)
            .field("expanded_bytes", &self.expanded_bytes)
            .field("workbook_part", &self.workbook_part)
            .field("parts", &self.parts.len())
            .finish()
    }
}

impl Package {
    pub fn open(path: impl AsRef<Path>, limits: &Limits) -> Result<Self, PackageError> {
        limits.check_processing_time(Instant::now())?;
        let bytes = read_input_bytes(path.as_ref(), limits.max_input_bytes)?;
        Self::from_bytes(bytes, limits)
    }

    pub fn from_bytes(bytes: Vec<u8>, limits: &Limits) -> Result<Self, PackageError> {
        let started = Instant::now();
        Limits::check("input bytes", bytes.len() as u64, limits.max_input_bytes)?;
        if bytes.starts_with(LEGACY_HANCELL_MAGIC) {
            return Err(unsupported(
                PackageFormat::HanCell2010Binary,
                "legacy HanCell 2010 binary header",
            ));
        }
        if bytes.starts_with(OLE_MAGIC) {
            let encrypted = ole_directory_has_stream(&bytes, "EncryptedPackage")
                && ole_directory_has_stream(&bytes, "EncryptionInfo");
            return Err(unsupported(
                if encrypted {
                    PackageFormat::Encrypted
                } else {
                    PackageFormat::OleCompound
                },
                if encrypted {
                    "encrypted Office compound wrapper"
                } else {
                    "OLE compound documents are outside the supported scope"
                },
            ));
        }
        if !bytes.starts_with(b"PK\x03\x04") && !bytes.starts_with(b"PK\x05\x06") {
            return Err(unsupported(
                PackageFormat::Unknown,
                "unrecognized file signature",
            ));
        }
        // ZipArchive allocates its member directory during construction. Bound
        // actual central records before handing untrusted bytes to that parser.
        let preflight = zip_directory::preflight_zip(&bytes, limits)?;
        let input_bytes = bytes.len() as u64;
        let sha256 = hex::encode(Sha256::digest(&bytes));
        let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(zip_error)?;
        if archive.len() as u64 != preflight.entries {
            return Err(malformed(
                "ZIP member count or names disagree with the central directory",
            ));
        }
        if archive.has_overlapping_entries().map_err(zip_error)? {
            return Err(malformed("ZIP member headers or data overlap"));
        }
        let mut compatibility_warnings = preflight.compatibility_warnings;
        let mut warning_bytes = preflight.warning_bytes;
        let mut parts = BTreeMap::new();
        let mut canonical_names = BTreeMap::new();
        let mut declared_expanded = 0u64;
        let mut declared_compressed = 0u64;
        let mut actual_expanded = 0u64;
        let mut opening_parts = BTreeMap::new();
        let mut cache_remaining = if input_bytes <= MAX_CACHE_INPUT_BYTES {
            MAX_OPENING_CACHE_BYTES.min(limits.max_xml_retained_bytes)
        } else {
            0
        };
        let mut verified_xml = BTreeMap::new();
        let mut verified_remaining = if input_bytes <= MAX_CACHE_INPUT_BYTES {
            MAX_VERIFIED_XML_BYTES.min(limits.max_xml_retained_bytes)
        } else {
            0
        };
        for index in 0..archive.len() {
            limits.check_processing_time(started)?;
            let (name, expanded_bytes, compressed_bytes, directory, data_start, compression) = {
                let file = archive.by_index_raw(index).map_err(zip_error)?;
                if file.encrypted() {
                    return Err(unsupported(
                        PackageFormat::Encrypted,
                        "encrypted ZIP member",
                    ));
                }
                let original_name = file.name().map_err(zip_error)?.into_owned();
                // Some Windows writers use backslashes for ZIP paths. Treat
                // them as separators only after rejecting traversal and all
                // aliases in the resulting package namespace below. The
                // archive and its hashed bytes remain untouched.
                let name = original_name.replace('\\', "/");
                let directory = file.is_dir() || name.ends_with('/');
                validate_member_name(&name, directory)?;
                if name != original_name {
                    push_compatibility_warning(
                        &mut compatibility_warnings,
                        &mut warning_bytes,
                        PackageCompatibilityWarning {
                            code: "zip_backslash_separator",
                            part: Some(name.clone()),
                            message: format!(
                                "ZIP member name {original_name:?} uses backslash separators; resolved as {name:?}"
                            ),
                        },
                        limits,
                    )?;
                }
                if file.is_symlink() {
                    return Err(malformed("ZIP symbolic links are not package parts"));
                }
                let start = file
                    .data_start()
                    .ok_or_else(|| malformed("missing ZIP member data offset"))?;
                (
                    name,
                    file.size(),
                    file.compressed_size(),
                    directory,
                    start,
                    file.compression(),
                )
            };
            if !matches!(
                compression,
                zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
            ) {
                return Err(unsupported(
                    PackageFormat::Unknown,
                    "unsupported ZIP compression method",
                ));
            }
            if data_start
                .checked_add(compressed_bytes)
                .is_none_or(|end| end > preflight.central_start)
            {
                return Err(malformed(
                    "ZIP member data overlaps or exceeds its central directory",
                ));
            }
            Limits::check("part bytes", expanded_bytes, limits.max_part_bytes)?;
            Limits::check(
                "compressed part bytes",
                compressed_bytes,
                limits.max_input_bytes,
            )?;
            declared_expanded = declared_expanded
                .checked_add(expanded_bytes)
                .ok_or_else(|| malformed("ZIP expanded size overflow"))?;
            declared_compressed = declared_compressed
                .checked_add(compressed_bytes)
                .ok_or_else(|| malformed("ZIP compressed size overflow"))?;
            Limits::check(
                "expanded bytes",
                declared_expanded,
                limits.max_expanded_bytes,
            )?;
            Limits::check(
                "compressed member bytes",
                declared_compressed,
                limits.max_input_bytes,
            )?;
            let canonical_key = name.to_ascii_lowercase();
            if canonical_names
                .insert(canonical_key, name.clone())
                .is_some()
            {
                return Err(malformed("duplicate or case-ambiguous ZIP member name"));
            }
            let mut file = archive.by_index(index).map_err(zip_error)?;
            let mut retained = None;
            if (1..=cache_remaining.max(verified_remaining)).contains(&expanded_bytes)
                && !directory
                && compression == zip::CompressionMethod::Deflated
            {
                let opening_part =
                    name.eq_ignore_ascii_case(CONTENT_TYPES_PART) || is_relationship_part(&name);
                let (parts, remaining, max_parts) = if opening_part {
                    (
                        &mut opening_parts,
                        &mut cache_remaining,
                        MAX_OPENING_CACHE_PARTS,
                    )
                } else {
                    (
                        &mut verified_xml,
                        &mut verified_remaining,
                        MAX_VERIFIED_XML_PARTS,
                    )
                };
                if expanded_bytes <= *remaining
                    && parts.len() < max_parts
                    && (opening_part
                        || name
                            .rsplit_once('.')
                            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("xml")))
                {
                    retained = Some((
                        parts,
                        remaining,
                        Vec::with_capacity(expanded_bytes as usize),
                    ));
                }
            }
            let actual = stream_member(
                &mut file,
                retained.as_mut().map(|(_, _, bytes)| bytes),
                expanded_bytes,
                limits.max_part_bytes,
                limits.max_expanded_bytes.saturating_sub(actual_expanded),
                started,
                limits,
            )?;
            if let Some((parts, remaining, bytes)) = retained {
                *remaining -= actual;
                parts.insert(index, bytes);
            }
            actual_expanded = actual_expanded
                .checked_add(actual)
                .ok_or_else(|| malformed("ZIP expanded size overflow"))?;
            Limits::check("expanded bytes", actual_expanded, limits.max_expanded_bytes)?;
            if directory {
                if actual != 0 {
                    return Err(malformed("nonempty ZIP directory member"));
                }
            } else {
                parts.insert(
                    name,
                    Part {
                        index,
                        expanded_bytes,
                        compressed_bytes,
                    },
                );
            }
        }
        let mut package = Self {
            archive: RefCell::new(archive),
            verified_xml,
            inventoried_opening_xml: BTreeSet::new(),
            parts,
            canonical_names,
            limits: limits.clone(),
            started,
            sha256,
            input_bytes,
            expanded_bytes: actual_expanded,
            workbook_part: String::new(),
            content_types: ContentTypes::default(),
            relationships: BTreeMap::new(),
            compatibility_warnings,
            unaddressable_external_relationship_sources: BTreeSet::new(),
        };
        let mut read_opening_part = |package: &Self, name: &str| {
            package.check_elapsed()?;
            let (_, part) = package
                .part(name)
                .ok_or_else(|| PackageError::MissingPart(name.to_owned()))?;
            match opening_parts.remove(&part.index) {
                Some(bytes) => Ok(bytes),
                None => package.read_part_data(part),
            }
        };
        let has_types = package.contains(CONTENT_TYPES_PART);
        if has_types {
            let (types, has_empty_inventory) =
                parse_content_types(&read_opening_part(&package, CONTENT_TYPES_PART)?, limits)?;
            package.content_types = types;
            if has_empty_inventory {
                package.remember_empty_opening_inventory(CONTENT_TYPES_PART);
            }
        } else if !package.contains(WORKBOOK_PART) {
            return Err(unsupported(
                PackageFormat::ZipWithoutWorkbook,
                "ZIP has no OOXML content-types part",
            ));
        }
        let relationship_parts: Vec<String> = package
            .part_names()
            .filter(|name| is_relationship_part(name))
            .map(str::to_owned)
            .collect();
        let mut retained_relationship_bytes = 0u64;
        for part in relationship_parts {
            let lexical_source = relationship_source(&part)?;
            let source = package
                .canonical_names
                .get(&lexical_source.to_ascii_lowercase())
                .cloned()
                .unwrap_or_else(|| lexical_source.clone());
            if source != lexical_source {
                push_compatibility_warning(
                    &mut package.compatibility_warnings,
                    &mut warning_bytes,
                    PackageCompatibilityWarning {
                        code: "relationship_source_case_mismatch",
                        part: Some(part.clone()),
                        message: format!(
                            "Relationship source {lexical_source:?} resolves to the unique package member {source:?}"
                        ),
                    },
                    limits,
                )?;
            }
            let relationship_bytes = read_opening_part(&package, &part)?;
            let allow_unaddressable_external_path = package.content_type(&source)
                == Some(
                    "application/vnd.openxmlformats-officedocument.spreadsheetml.pivotCacheDefinition+xml",
                );
            let (mut relationships, has_unaddressable_external_path, has_empty_inventory) =
                parse_relationships(
                    &relationship_bytes,
                    &source,
                    allow_unaddressable_external_path,
                    limits,
                )?;
            if has_empty_inventory {
                package.remember_empty_opening_inventory(&part);
            }
            if has_unaddressable_external_path {
                // An unsupported pivot cache can contain an external-path
                // placeholder with neither an ID nor a target. It cannot be
                // addressed or fetched. Keep its exact lexical evidence and
                // source hashes, and inventory its presence separately rather
                // than inventing either missing attribute.
                let lexical_xml = match std::str::from_utf8(&relationship_bytes) {
                    Ok(text) => format!("UTF-8 {text:?}"),
                    Err(_) => format!("hex {}", hex::encode(&relationship_bytes)),
                };
                push_compatibility_warning(
                    &mut package.compatibility_warnings,
                    &mut warning_bytes,
                    PackageCompatibilityWarning {
                        code: "unaddressable_pivot_external_relationship",
                        part: Some(part.clone()),
                        message: format!(
                            "Unsupported pivot-cache externalLinkPath relationship has no Id or Target; no target was inferred. Package SHA-256 {}; relationship part SHA-256 {}; original XML: {lexical_xml}",
                            package.sha256,
                            hex::encode(Sha256::digest(&relationship_bytes)),
                        ),
                    },
                    limits,
                )?;
                package
                    .unaddressable_external_relationship_sources
                    .insert(source.clone());
            }
            for rel in &mut relationships {
                if let Some(target) = &mut rel.resolved_target {
                    if let Some(canonical) =
                        package.canonical_names.get(&target.to_ascii_lowercase())
                    {
                        *target = canonical.clone();
                    }
                }
                retained_relationship_bytes = retained_relationship_bytes.saturating_add(
                    (std::mem::size_of::<Relationship>() * 2
                        + rel.id.len()
                        + rel.relationship_type.len()
                        + rel.target.len()
                        + rel.resolved_target.as_ref().map_or(0, String::len))
                        as u64,
                );
                Limits::check(
                    "relationship retained bytes",
                    retained_relationship_bytes,
                    limits.max_xml_retained_bytes,
                )?;
            }
            if package
                .relationships
                .insert(source, relationships)
                .is_some()
            {
                return Err(malformed("duplicate relationship source part"));
            }
        }
        package.workbook_part = package.identify_workbook(has_types, &mut warning_bytes)?;
        package.check_elapsed()?;
        Ok(package)
    }

    fn remember_empty_opening_inventory(&mut self, name: &str) {
        if self.inventoried_opening_xml.len() < MAX_OPENING_CACHE_PARTS
            && let Some(index) = self.part(name).map(|(_, part)| part.index)
        {
            self.inventoried_opening_xml.insert(index);
        }
    }

    pub(crate) fn opening_xml_has_empty_inventory(&self, name: &str) -> bool {
        (name.eq_ignore_ascii_case(CONTENT_TYPES_PART) || is_relationship_part(name))
            && self
                .parts
                .get(name)
                .is_some_and(|part| self.inventoried_opening_xml.contains(&part.index))
    }

    fn identify_workbook(
        &mut self,
        has_types: bool,
        warning_bytes: &mut u64,
    ) -> Result<String, PackageError> {
        let mut roots = self
            .relationships
            .get("")
            .into_iter()
            .flatten()
            .filter(|rel| {
                matches!(
                    rel.relationship_type.as_str(),
                    OFFICE_DOCUMENT_REL | STRICT_OFFICE_DOCUMENT_REL
                )
            });
        let root = roots.next();
        if roots.next().is_some() {
            return Err(malformed("multiple package officeDocument relationships"));
        }
        let missing_root = !self.contains(ROOT_RELS);
        let canonical = self.part(WORKBOOK_PART).map(|(part, _)| part);
        let workbook = if let Some(root) = root {
            if root.target_mode == TargetMode::External {
                return Err(malformed("workbook relationship cannot be external"));
            }
            root.resolved_target
                .clone()
                .ok_or_else(|| malformed("workbook has no internal target"))?
        } else if let Some(canonical) = canonical.filter(|_| {
            missing_root
                && !self
                    .content_types
                    .overrides
                    .iter()
                    .any(|(part, kind)| part != WORKBOOK_PART && workbook_content_type(kind))
        }) {
            canonical.to_owned()
        } else {
            let has_workbook_type = self
                .content_types
                .overrides
                .values()
                .any(|ct| workbook_content_type(ct));
            if has_workbook_type {
                return Err(malformed(
                    "workbook content type has no package officeDocument relationship",
                ));
            }
            return Err(unsupported(
                PackageFormat::ZipWithoutWorkbook,
                "OOXML ZIP contains no spreadsheet workbook",
            ));
        };
        let generic_workbook_type = has_types
            && missing_root
            && self.content_types.overrides.is_empty()
            && self.content_type(&workbook) == Some("application/xml");
        if has_types && !generic_workbook_type {
            let content_type = self
                .content_type(&workbook)
                .ok_or_else(|| malformed("workbook has no content type"))?;
            if !workbook_content_type(content_type) {
                return Err(unsupported(
                    PackageFormat::ZipWithoutWorkbook,
                    "officeDocument is not an XML spreadsheet workbook",
                ));
            }
        } else if !workbook.eq_ignore_ascii_case(WORKBOOK_PART) {
            return Err(unsupported(
                PackageFormat::ZipWithoutWorkbook,
                "ZIP has no OOXML content-types part",
            ));
        }
        let document = parse_xml(&self.read_part_bytes(&workbook)?, &self.limits)?;
        let is_workbook = document.root.local_name() == "workbook"
            && xml::is_spreadsheet_namespace(document.root.namespace());
        if missing_root || !has_types {
            if !is_workbook
                || !self.has_recoverable_worksheet(
                    &workbook,
                    &document.root,
                    generic_workbook_type,
                )?
            {
                return Err(unsupported(
                    PackageFormat::ZipWithoutWorkbook,
                    "incomplete ZIP has no identifiable SpreadsheetML workbook and worksheet",
                ));
            }
            for (missing, code, part, message) in [
                (
                    !has_types,
                    "missing_package_content_types",
                    CONTENT_TYPES_PART,
                    "Package content types are absent; identified the workbook by its canonical path, SpreadsheetML root, and worksheet binding",
                ),
                (
                    missing_root,
                    "missing_package_relationships",
                    ROOT_RELS,
                    "Package root relationships are absent; identified the workbook by its canonical path, SpreadsheetML root, and worksheet binding",
                ),
                (
                    generic_workbook_type,
                    "generic_workbook_content_type",
                    CONTENT_TYPES_PART,
                    "The workbook has only a generic XML type; identified its canonical SpreadsheetML root and single worksheet",
                ),
            ] {
                if missing {
                    push_compatibility_warning(
                        &mut self.compatibility_warnings,
                        warning_bytes,
                        PackageCompatibilityWarning {
                            code,
                            part: Some(part.to_owned()),
                            message: message.to_owned(),
                        },
                        &self.limits,
                    )?;
                }
            }
        } else if !is_workbook {
            return Err(malformed(
                "workbook part has an unexpected root or namespace",
            ));
        }
        Ok(workbook)
    }

    fn has_recoverable_worksheet(
        &self,
        workbook: &str,
        root: &XmlNode,
        generic_workbook_type: bool,
    ) -> Result<bool, PackageError> {
        let relationships = self
            .relationships
            .get(workbook)
            .map_or(&[][..], Vec::as_slice);
        let is_spreadsheet = |node: &&XmlNode| xml::is_spreadsheet_namespace(node.namespace());
        let mut nodes = root
            .children
            .iter()
            .filter(is_spreadsheet)
            .filter(|node| node.local_name() == "sheets")
            .flat_map(|node| &node.children)
            .filter(is_spreadsheet)
            .filter(|node| node.local_name() == "sheet");
        if generic_workbook_type {
            return Ok(nodes.next().is_some_and(|node| {
                node.attr("name").is_some_and(|name| !name.is_empty())
                    && node.attr("sheetId") == Some("1")
                    && node.attr_ns(xml::OFFICE_REL_NS, "id").is_none()
                    && node.attr_ns(xml::STRICT_OFFICE_REL_NS, "id").is_none()
                    && self.implicit_worksheet(workbook, Some("1")).is_some()
            }) && nodes.next().is_none());
        }
        for (index, node) in nodes.enumerate() {
            self.check_elapsed()?;
            Limits::check("sheets", index as u64 + 1, self.limits.max_sheets)?;
            if node.attr("name").is_none_or(str::is_empty) {
                continue;
            }
            let id = node
                .attr_ns(xml::OFFICE_REL_NS, "id")
                .or_else(|| node.attr_ns(xml::STRICT_OFFICE_REL_NS, "id"));
            if relationships.iter().any(|rel| {
                Some(rel.id.as_str()) == id
                    && matches!(
                        rel.relationship_type.as_str(),
                        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"
                            | "http://purl.oclc.org/ooxml/officeDocument/relationships/worksheet"
                    )
                    && rel.resolved_target.as_deref().is_some_and(|target| {
                        self.canonical_compatible_part(target, WORKSHEET_CONTENT_TYPE).is_some()
                    })
            }) || self.implicit_worksheet(workbook, node.attr("sheetId")).is_some()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn implicit_worksheet(
        &self,
        workbook: &str,
        sheet_id: Option<&str>,
    ) -> Option<&str> {
        if self.contains(WORKBOOK_RELS) {
            return None;
        }
        self.canonical_worksheet(workbook, sheet_id)
    }

    pub(crate) fn canonical_worksheet(
        &self,
        workbook: &str,
        sheet_id: Option<&str>,
    ) -> Option<&str> {
        if !workbook.eq_ignore_ascii_case(WORKBOOK_PART) {
            return None;
        }
        let sheet_id = sheet_id?;
        let id = sheet_id.parse::<u32>().ok()?;
        if id == 0 || id.to_string() != sheet_id {
            return None;
        }
        let target = format!("xl/worksheets/sheet{id}.xml");
        self.canonical_compatible_part(&target, WORKSHEET_CONTENT_TYPE)
    }

    pub(crate) fn implicit_workbook_resource(
        &self,
        target: &str,
        content_type: &str,
        relationships: &[Relationship],
        recover_declared: bool,
    ) -> Option<&str> {
        let complete_manifest = self.contains(CONTENT_TYPES_PART) && self.contains(ROOT_RELS);
        if !self.workbook_part.eq_ignore_ascii_case(WORKBOOK_PART)
            || relationships.iter().any(|rel| {
                rel.resolved_target
                    .as_deref()
                    .is_some_and(|part| part.eq_ignore_ascii_case(target))
            })
        {
            return None;
        }
        let part = self.canonical_compatible_part(target, content_type)?;
        (!complete_manifest || (recover_declared && self.content_type(part) == Some(content_type)))
            .then_some(part)
    }

    fn canonical_compatible_part(&self, part: &str, content_type: &str) -> Option<&str> {
        let (canonical, _) = self.part(part)?;
        self.content_type(canonical)
            .is_none_or(|declared| {
                declared == content_type || matches!(declared, "application/xml" | "text/xml")
            })
            .then_some(canonical)
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub fn format(&self) -> PackageFormat {
        PackageFormat::OoxmlSpreadsheet
    }
    pub fn input_size(&self) -> u64 {
        self.input_bytes
    }
    /// Give a secondary reader the same validated, hashed input snapshot.
    #[cfg(not(target_os = "wasi"))]
    pub(crate) fn original_bytes(&self) -> Vec<u8> {
        self.archive.borrow().clone().into_inner().into_inner()
    }
    pub fn expanded_size(&self) -> u64 {
        self.expanded_bytes
    }
    pub fn workbook_part(&self) -> &str {
        &self.workbook_part
    }
    pub fn part_names(&self) -> impl Iterator<Item = &str> {
        self.parts.keys().map(String::as_str)
    }
    pub(crate) fn manifest_sheet_parts(&self) -> impl Iterator<Item = &str> {
        self.part_names().filter(|part| {
            matches!(
                self.content_type(part),
                Some(WORKSHEET_CONTENT_TYPE | CHARTSHEET_CONTENT_TYPE)
            )
        })
    }
    pub fn contains(&self, name: &str) -> bool {
        self.part(name).is_some()
    }
    pub fn part_size(&self, name: &str) -> Option<u64> {
        self.part(name).map(|(_, p)| p.expanded_bytes)
    }
    pub fn compressed_part_size(&self, name: &str) -> Option<u64> {
        self.part(name).map(|(_, p)| p.compressed_bytes)
    }
    pub fn content_types(&self) -> &ContentTypes {
        &self.content_types
    }
    pub fn compatibility_warnings(&self) -> &[PackageCompatibilityWarning] {
        &self.compatibility_warnings
    }
    /// Unsupported external-path placeholders with neither an ID nor a target.
    /// Their exact relationship XML is preserved in compatibility warnings.
    pub fn unaddressable_external_relationship_sources(&self) -> impl Iterator<Item = &str> {
        self.unaddressable_external_relationship_sources
            .iter()
            .map(String::as_str)
    }
    pub fn content_type(&self, name: &str) -> Option<&str> {
        self.content_types.get(name)
    }
    pub fn relationships(&self, source_part: &str) -> Result<Vec<Relationship>, PackageError> {
        self.check_elapsed()?;
        Ok(self.relationships_for(source_part).to_vec())
    }
    pub(crate) fn relationships_for(&self, source_part: &str) -> &[Relationship] {
        let source = if source_part.is_empty() {
            ""
        } else {
            self.canonical_names
                .get(&source_part.to_ascii_lowercase())
                .map_or(source_part, String::as_str)
        };
        self.relationships.get(source).map_or(&[], Vec::as_slice)
    }
    pub(crate) fn workbook_prefixed_part(
        &self,
        workbook: &str,
        rel: &Relationship,
    ) -> Option<&str> {
        let (directory, _) = workbook.rsplit_once('/')?;
        let resolved = rel.resolved_target.as_deref()?;
        // Some producers store the workbook directory in a relative sheet target.
        // Keep the standard resolution whenever that part exists.
        if !rel.target.strip_prefix(directory)?.starts_with('/') || self.contains(resolved) {
            return None;
        }
        let target = resolve_relationship_target("", &rel.target).ok()?;
        self.part(&target).map(|(name, _)| name)
    }

    pub fn all_relationships(&self) -> impl Iterator<Item = (&str, &[Relationship])> {
        self.relationships
            .iter()
            .map(|(source, rels)| (source.as_str(), rels.as_slice()))
    }
    pub fn check_elapsed(&self) -> Result<(), PackageError> {
        self.limits.check_processing_time(self.started)?;
        Ok(())
    }
    fn part(&self, name: &str) -> Option<(&str, &Part)> {
        self.canonical_names
            .get(&name.to_ascii_lowercase())
            .and_then(|canonical| {
                self.parts
                    .get(canonical)
                    .map(|part| (canonical.as_str(), part))
            })
    }
    /// Load one part with an actual byte bound. Legitimate rereads do not count
    /// again against the unique package's total expanded-byte budget.
    pub fn read_part(&self, name: &str) -> Result<Vec<u8>, PackageError> {
        self.read_part_bytes(name).map(Cow::into_owned)
    }

    pub(crate) fn read_part_bytes(&self, name: &str) -> Result<Cow<'_, [u8]>, PackageError> {
        self.check_elapsed()?;
        let (_, part) = self
            .part(name)
            .ok_or_else(|| PackageError::MissingPart(name.to_owned()))?;
        // The archive is immutable after validation. Cached XML can be parsed
        // directly without decompressing or copying it again.
        match self.verified_xml.get(&part.index) {
            Some(bytes) => Ok(Cow::Borrowed(bytes)),
            None => self.read_part_data(part).map(Cow::Owned),
        }
    }

    fn read_part_data(&self, part: &Part) -> Result<Vec<u8>, PackageError> {
        let mut archive = self.archive.borrow_mut();
        let mut file = archive.by_index(part.index).map_err(zip_error)?;
        let verified_size = usize::try_from(part.expanded_bytes)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::OutOfMemory))?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(verified_size)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::OutOfMemory))?;
        stream_member(
            &mut file,
            Some(&mut output),
            part.expanded_bytes,
            self.limits.max_part_bytes,
            self.limits.max_part_bytes,
            self.started,
            &self.limits,
        )?;
        Ok(output)
    }
}

fn malformed(message: impl Into<String>) -> PackageError {
    PackageError::MalformedPackage(message.into())
}
fn push_compatibility_warning(
    warnings: &mut Vec<PackageCompatibilityWarning>,
    retained_bytes: &mut u64,
    warning: PackageCompatibilityWarning,
    limits: &Limits,
) -> Result<(), PackageError> {
    *retained_bytes = retained_bytes.saturating_add(
        (std::mem::size_of::<PackageCompatibilityWarning>() * 2
            + warning.part.as_ref().map_or(0, String::len)
            + warning.message.len()) as u64,
    );
    Limits::check(
        "package warning retained bytes",
        *retained_bytes,
        limits.max_xml_retained_bytes,
    )?;
    warnings.push(warning);
    Ok(())
}
fn unsupported(format: PackageFormat, reason: impl Into<String>) -> PackageError {
    PackageError::UnsupportedFormat {
        format,
        reason: reason.into(),
    }
}
fn zip_error(error: zip::result::ZipError) -> PackageError {
    match error {
        zip::result::ZipError::UnsupportedArchive(reason) => {
            unsupported(PackageFormat::Unknown, reason)
        }
        error => malformed(error.to_string()),
    }
}

fn stream_member(
    reader: &mut impl Read,
    mut output: Option<&mut Vec<u8>>,
    declared: u64,
    part_limit: u64,
    remaining_total: u64,
    started: Instant,
    limits: &Limits,
) -> Result<u64, PackageError> {
    let cap = part_limit.min(remaining_total);
    let mut actual = 0u64;
    let mut buffer = [0u8; 32 * 1024];
    loop {
        limits.check_processing_time(started)?;
        let read_bound = buffer
            .len()
            .min(cap.saturating_sub(actual).saturating_add(1) as usize);
        let count = reader
            .read(&mut buffer[..read_bound])
            .map_err(|e| malformed(format!("ZIP decompression/CRC failed: {e}")))?;
        if count == 0 {
            break;
        }
        actual = actual
            .checked_add(count as u64)
            .ok_or_else(|| malformed("expanded size overflow"))?;
        Limits::check("actual part bytes", actual, part_limit)?;
        Limits::check("actual remaining expanded bytes", actual, remaining_total)?;
        if let Some(data) = &mut output
            && actual <= declared
        {
            data.extend_from_slice(&buffer[..count]);
        }
    }
    if actual != declared {
        return Err(malformed("ZIP declared and actual expanded sizes disagree"));
    }
    Ok(actual)
}

fn validate_member_name(name: &str, directory: bool) -> Result<(), PackageError> {
    if name.is_empty()
        || name.starts_with('/')
        || name.contains(['\\', ':', '?', '#'])
        || name.chars().any(char::is_control)
    {
        return Err(malformed("unsafe ZIP member name"));
    }
    let path = if directory {
        name.strip_suffix('/').unwrap_or(name)
    } else {
        name
    };
    if path
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(malformed("unsafe ZIP member path segment"));
    }
    Ok(())
}

/// Resolve an internal relationship URI inside its package. Relative `..`
/// steps may reach a parent directory but cannot escape the package root.
pub fn resolve_relationship_target(
    source_part: &str,
    target: &str,
) -> Result<String, PackageError> {
    if target.is_empty() || target.contains(['\\', '?']) || target.chars().any(char::is_control) {
        return Err(malformed("unsafe or empty internal relationship target"));
    }
    let path = target.split_once('#').map_or(target, |(path, _)| path);
    if path.starts_with("//") || path.contains(':') {
        return Err(malformed(
            "URI scheme or authority in internal relationship target",
        ));
    }
    if path.is_empty() {
        if source_part.is_empty() {
            return Err(malformed("root relationship target is only a fragment"));
        }
        return Ok(source_part.to_owned());
    }
    let decoded = percent_decode_path(path)?;
    let mut components: Vec<&str> = if decoded.starts_with('/') {
        Vec::new()
    } else {
        source_part
            .rsplit_once('/')
            .map_or(Vec::new(), |(parent, _)| parent.split('/').collect())
    };
    for segment in decoded.trim_start_matches('/').split('/') {
        match segment {
            "" => return Err(malformed("empty internal relationship path segment")),
            "." => {}
            ".." => {
                if components.pop().is_none() {
                    return Err(malformed("relationship target traverses outside package"));
                }
            }
            segment => components.push(segment),
        }
    }
    if components.is_empty() {
        return Err(malformed("relationship target resolves to package root"));
    }
    let resolved = components.join("/");
    validate_member_name(&resolved, false)?;
    Ok(resolved)
}

fn percent_decode_path(path: &str) -> Result<String, PackageError> {
    let input = path.as_bytes();
    let mut output = Vec::with_capacity(input.len());
    let mut index = 0;
    while index < input.len() {
        if input[index] == b'%' {
            let pair = input
                .get(index + 1..index + 3)
                .ok_or_else(|| malformed("invalid percent escape in target"))?;
            let hex_digit = |byte: u8| match byte {
                b'0'..=b'9' => Some(byte - b'0'),
                b'a'..=b'f' => Some(byte - b'a' + 10),
                b'A'..=b'F' => Some(byte - b'A' + 10),
                _ => None,
            };
            let byte = hex_digit(pair[0])
                .zip(hex_digit(pair[1]))
                .map(|(a, b)| a * 16 + b)
                .ok_or_else(|| malformed("invalid percent escape in target"))?;
            if matches!(byte, b'/' | b'\\' | b':' | b'?' | b'#' | b'%') || byte.is_ascii_control() {
                return Err(malformed("unsafe escaped character in relationship target"));
            }
            output.push(byte);
            index += 3;
        } else {
            output.push(input[index]);
            index += 1;
        }
    }
    String::from_utf8(output).map_err(|_| malformed("relationship target is not UTF-8"))
}

fn required_attr<'a>(node: &'a XmlNode, name: &str) -> Result<&'a str, PackageError> {
    node.attributes
        .iter()
        .find(|a| a.name.namespace.is_none() && a.name.local_name == name)
        .map(|a| a.value.as_str())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            malformed(format!(
                "{} is missing unqualified {name}",
                node.local_name()
            ))
        })
}

fn empty_opening_inventory(document: &xml::XmlDocument, namespace: &str) -> bool {
    // The opening parser validated the root and direct child vocabulary.
    // For a single standard namespace and whitespace-only leaves, the
    // generic observer has no extension, cell metadata or text evidence.
    !document.has_ooxml_text_escapes
        && document.extension_elements == 0
        && document.namespace_uris.len() == 1
        && document.namespace_uris.contains(namespace)
        && document.root.text.trim().is_empty()
        && document
            .root
            .children
            .iter()
            .all(|child| child.children.is_empty() && child.text.trim().is_empty())
}

fn parse_content_types(
    bytes: &[u8],
    limits: &Limits,
) -> Result<(ContentTypes, bool), PackageError> {
    let doc = parse_xml(bytes, limits)?;
    if !doc.root.is(xml::CONTENT_TYPES_NS, "Types") {
        return Err(malformed("invalid content-types root"));
    }
    let mut types = ContentTypes::default();
    for node in &doc.root.children {
        let content_type = required_attr(node, "ContentType")?.to_owned();
        if node.is(xml::CONTENT_TYPES_NS, "Default") {
            let extension = required_attr(node, "Extension")?;
            if extension.contains(['/', '\\', ':', '.']) {
                return Err(malformed("invalid content-types extension"));
            }
            if types
                .defaults
                .insert(extension.to_ascii_lowercase(), content_type)
                .is_some()
            {
                return Err(malformed("duplicate content-types default"));
            }
        } else if node.is(xml::CONTENT_TYPES_NS, "Override") {
            let part = required_attr(node, "PartName")?;
            if !part.starts_with('/') {
                return Err(malformed("content-type override must be absolute"));
            }
            let name = resolve_relationship_target("", part)?;
            if types
                .overrides
                .insert(name.to_ascii_lowercase(), content_type)
                .is_some()
            {
                return Err(malformed("duplicate content-types override"));
            }
        } else {
            return Err(malformed("unexpected content-types child"));
        }
    }
    Ok((types, empty_opening_inventory(&doc, xml::CONTENT_TYPES_NS)))
}

fn parse_relationships(
    bytes: &[u8],
    source: &str,
    allow_unaddressable_external_path: bool,
    limits: &Limits,
) -> Result<(Vec<Relationship>, bool, bool), PackageError> {
    let doc = parse_xml(bytes, limits)?;
    if !doc.root.is(xml::PACKAGE_REL_NS, "Relationships") {
        return Err(malformed("invalid relationships root"));
    }
    let mut ids = BTreeSet::new();
    let mut rels = Vec::new();
    let mut has_unaddressable_external_path = false;
    for node in &doc.root.children {
        if !node.is(xml::PACKAGE_REL_NS, "Relationship") {
            return Err(malformed("unexpected relationships child"));
        }
        if allow_unaddressable_external_path
            && node.attr("Id").is_none()
            && node.attr("Target").is_none()
            && node.attr("TargetMode") == Some("External")
            && matches!(
                node.attr("Type"),
                Some(
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLinkPath"
                        | "http://purl.oclc.org/ooxml/officeDocument/relationships/externalLinkPath"
                )
            )
            && node.children.is_empty()
            && node.text.trim().is_empty()
        {
            has_unaddressable_external_path = true;
            continue;
        }
        let id = required_attr(node, "Id")?.to_owned();
        if !ids.insert(id.clone()) {
            return Err(malformed("duplicate relationship ID"));
        }
        let relationship_type = required_attr(node, "Type")?.to_owned();
        let target = required_attr(node, "Target")?.to_owned();
        let target_mode = match node.attr("TargetMode") {
            None | Some("Internal") => TargetMode::Internal,
            Some("External") => TargetMode::External,
            _ => return Err(malformed("invalid relationship TargetMode")),
        };
        let resolved_target = if target_mode == TargetMode::Internal {
            Some(resolve_relationship_target(source, &target)?)
        } else {
            None
        };
        rels.push(Relationship {
            id,
            relationship_type,
            target,
            target_mode,
            resolved_target,
        });
    }
    Ok((
        rels,
        has_unaddressable_external_path,
        empty_opening_inventory(&doc, xml::PACKAGE_REL_NS),
    ))
}

fn workbook_content_type(content_type: &str) -> bool {
    matches!(
        content_type,
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"
            | "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml"
            | "application/vnd.ms-excel.sheet.macroEnabled.main+xml"
            | "application/vnd.ms-excel.template.macroEnabled.main+xml"
    )
}

fn is_relationship_part(part: &str) -> bool {
    part == "_rels/.rels"
        || (part.ends_with(".rels")
            && part
                .rsplit_once('/')
                .is_some_and(|(parent, _)| parent == "_rels" || parent.ends_with("/_rels")))
}

pub fn relationship_source(relationship_part: &str) -> Result<String, PackageError> {
    if relationship_part == "_rels/.rels" {
        return Ok(String::new());
    }
    let (parent, file) = relationship_part
        .rsplit_once('/')
        .ok_or_else(|| malformed("invalid relationship part name"))?;
    let parent = if parent == "_rels" {
        ""
    } else {
        parent
            .strip_suffix("/_rels")
            .ok_or_else(|| malformed("invalid relationship part directory"))?
    };
    let filename = file
        .strip_suffix(".rels")
        .filter(|name| !name.is_empty())
        .ok_or_else(|| malformed("invalid relationship source filename"))?;
    Ok(if parent.is_empty() {
        filename.to_owned()
    } else {
        format!("{parent}/{filename}")
    })
}

// Directory stream names are UTF-16LE in 128-byte compound-directory entries.
// This only classifies unsupported wrappers; it never decodes their contents.
fn ole_directory_has_stream(bytes: &[u8], expected: &str) -> bool {
    bytes
        .get(512..)
        .into_iter()
        .flat_map(|tail| tail.chunks_exact(128))
        .any(|entry| {
            if entry[66] != 2 {
                return false;
            }
            let length = u16::from_le_bytes([entry[64], entry[65]]) as usize;
            if !(2..=64).contains(&length) || length % 2 != 0 {
                return false;
            }
            let units: Vec<u16> = entry[..length - 2]
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            String::from_utf16(&units).is_ok_and(|name| name == expected)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{ZipWriter, write::SimpleFileOptions};

    #[test]
    fn opening_inventory_requires_standard_leaf_xml() {
        let limits = Limits::default();
        for (body, safe) in [
            (
                r#"<Relationship Id="r" Type="urn:test" Target="part.xml"/>"#,
                true,
            ),
            (
                r#"<Relationship Id="r" Type="urn:test" Target="part.xml" xmlns:x="urn:foreign" x:flag="saved"/>"#,
                false,
            ),
            (
                r#"<Relationship Id="r" Type="urn:test" Target="part.xml">_x0041_</Relationship>"#,
                false,
            ),
            (
                r#"<Relationship Id="r" Type="urn:test" Target="part.xml"><Relationship/></Relationship>"#,
                false,
            ),
        ] {
            let bytes = format!(
                r#"<Relationships xmlns="{}">{body}</Relationships>"#,
                xml::PACKAGE_REL_NS
            );
            let (_, _, has_empty_inventory) =
                parse_relationships(bytes.as_bytes(), "", false, &limits).unwrap();
            assert_eq!(has_empty_inventory, safe, "{body}");
        }
    }

    fn zip_parts(parts: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in parts {
            writer
                .start_file(
                    *name,
                    SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated),
                )
                .unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }
    fn minimal(extra: &[(&str, &[u8])]) -> Vec<u8> {
        minimal_namespace(xml::SPREADSHEET_NS, extra)
    }
    fn minimal_namespace(namespace: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
        let types = format!(
            r#"<Types xmlns="{}"><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#,
            xml::CONTENT_TYPES_NS
        );
        let rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="root" Type="{OFFICE_DOCUMENT_REL}" Target="xl/workbook.xml"/></Relationships>"#,
            xml::PACKAGE_REL_NS
        );
        let workbook = format!(r#"<workbook xmlns="{namespace}"><sheets/></workbook>"#);
        let mut parts = vec![
            ("[Content_Types].xml", types.as_bytes()),
            ("_rels/.rels", rels.as_bytes()),
            ("xl/workbook.xml", workbook.as_bytes()),
        ];
        parts.extend_from_slice(extra);
        zip_parts(&parts)
    }

    #[test]
    fn input_reads_use_actual_bytes_when_file_size_changes_after_metadata() {
        let data = b"file contents";
        for declared_bytes in [0, 4, 20] {
            let bytes = read_input_with_size(Cursor::new(data), declared_bytes, true, 20).unwrap();
            assert_eq!(bytes.as_slice(), data);
        }
    }

    #[test]
    fn input_rejects_declared_and_actual_limits_in_the_original_order() {
        let data = b"file contents";
        for (declared, limit, actual) in [(15, 10, 15), (4, 10, 11)] {
            let error = read_input_with_size(Cursor::new(data), declared, true, limit).unwrap_err();
            let PackageError::Limit(error) = error else {
                panic!("expected input limit error");
            };
            assert_eq!(error, LimitError::new("input bytes", limit, actual));
        }
    }

    #[test]
    fn large_declared_sizes_and_unbounded_limits_do_not_overflow_capacity() {
        let data = b"file contents";
        let bytes = read_input_with_size(Cursor::new(data), u64::MAX, true, u64::MAX).unwrap();
        assert_eq!(bytes.as_slice(), data);
    }

    #[test]
    fn verified_beta_namespaces_preserve_original_bytes_and_do_not_admit_lookalikes() {
        for namespace in [xml::BETA2_SPREADSHEET_NS, xml::BETA2_TR_SPREADSHEET_NS] {
            let bytes = minimal_namespace(namespace, &[]);
            let expected = hex::encode(Sha256::digest(&bytes));
            let package = Package::from_bytes(bytes, &Limits::default()).unwrap();
            assert_eq!(package.sha256(), expected);
            assert_eq!(
                package.read_part(package.workbook_part()).unwrap(),
                format!(r#"<workbook xmlns="{namespace}"><sheets/></workbook>"#).as_bytes()
            );
        }
        for namespace in [
            "http://schemas.openxmlformats.org/spreadsheetml/2006/6/main",
            "http://schemas.openxmlformats.org/spreadsheetml/2006/7/main/extra",
        ] {
            assert!(matches!(
                Package::from_bytes(minimal_namespace(namespace, &[]), &Limits::default()),
                Err(PackageError::MalformedPackage(_))
            ));
        }
    }

    #[test]
    fn verified_xml_is_borrowed_on_rereads_and_cache_overflow_streams() {
        let oversized = vec![b'x'; MAX_VERIFIED_XML_BYTES as usize + 1];
        let package = Package::from_bytes(
            minimal(&[
                ("other/oversized.xml", &oversized),
                ("xl/test.XML", b"<test/>"),
                ("other/unrelated.bin", b"unrelated"),
                ("xl/empty.xml", b""),
            ]),
            &Limits::default(),
        )
        .unwrap();

        for name in ["xl/test.xml", "XL/TEST.XML"] {
            let bytes = package.read_part_bytes(name).unwrap();
            assert!(matches!(bytes, Cow::Borrowed(_)));
            assert_eq!(bytes.as_ref(), b"<test/>");
            assert_eq!(package.read_part(name).unwrap(), b"<test/>");
        }
        for (name, expected) in [
            ("other/oversized.xml", oversized.as_slice()),
            ("other/unrelated.bin", b"unrelated".as_slice()),
            ("xl/empty.xml", b"".as_slice()),
        ] {
            let bytes = package.read_part_bytes(name).unwrap();
            assert!(matches!(bytes, Cow::Owned(_)));
            assert_eq!(bytes.as_ref(), expected);
        }
    }

    #[test]
    fn verified_xml_does_not_retain_stored_members() {
        let settlement = include_bytes!("../../../fixtures/synthetic/settlement.cell");
        let package = Package::from_bytes(settlement.to_vec(), &Limits::default()).unwrap();
        let bytes = package.read_part_bytes(WORKBOOK_PART).unwrap();
        assert!(matches!(bytes, Cow::Owned(_)));
        assert_eq!(bytes.as_ref(), package.read_part(WORKBOOK_PART).unwrap());
    }

    #[test]
    fn reread_reserves_verified_size_across_multiple_chunks() {
        let data: Vec<u8> = (0..20_000u32).flat_map(u32::to_le_bytes).collect();
        let bytes = minimal(&[("payload.bin", &data)]);
        let package = Package::from_bytes(bytes, &Limits::default()).unwrap();
        let output = package.read_part("payload.bin").unwrap();
        assert_eq!(output, data);
        assert_eq!(output.capacity(), data.len());
    }

    #[test]
    fn detection_and_hash_use_original_content() {
        let bytes = minimal(&[]);
        let expected = hex::encode(Sha256::digest(&bytes));
        let package = Package::from_bytes(bytes.clone(), &Limits::default()).unwrap();
        assert_eq!(package.format(), PackageFormat::OoxmlSpreadsheet);
        assert_eq!(package.sha256(), expected);
        assert_eq!(package.input_size(), bytes.len() as u64);
        assert_eq!(package.workbook_part(), "xl/workbook.xml");
        assert!(
            package
                .read_part("xl/workbook.xml")
                .unwrap()
                .starts_with(b"<workbook")
        );
        assert!(matches!(
            Package::from_bytes(
                b"HCell Document File V2010 rest".to_vec(),
                &Limits::default()
            ),
            Err(PackageError::UnsupportedFormat {
                format: PackageFormat::HanCell2010Binary,
                ..
            })
        ));
        assert!(matches!(
            Package::from_bytes(zip_parts(&[("hello", b"world")]), &Limits::default()),
            Err(PackageError::UnsupportedFormat {
                format: PackageFormat::ZipWithoutWorkbook,
                ..
            })
        ));
    }

    #[test]
    fn budgets_and_unsafe_members_fail_before_extraction() {
        let bytes = minimal(&[("large", &[b'x'; 8192])]);
        let limits = Limits {
            max_part_bytes: 1024,
            ..Limits::default()
        };
        assert!(matches!(
            Package::from_bytes(bytes.clone(), &limits),
            Err(PackageError::Limit(_))
        ));
        let limits = Limits {
            max_expanded_bytes: 1024,
            ..Limits::default()
        };
        assert!(matches!(
            Package::from_bytes(bytes.clone(), &limits),
            Err(PackageError::Limit(_))
        ));
        let limits = Limits {
            max_zip_entries: 1,
            ..Limits::default()
        };
        assert!(matches!(
            Package::from_bytes(bytes, &limits),
            Err(PackageError::Limit(_))
        ));
        for name in [
            "../evil",
            "a/../evil",
            "/evil",
            "\\evil",
            "a\\..\\evil",
            "a\\\\evil",
            "a//evil",
            "C:evil",
        ] {
            assert!(
                matches!(
                    Package::from_bytes(minimal(&[(name, b"x")]), &Limits::default()),
                    Err(PackageError::MalformedPackage(_))
                ),
                "{name}"
            );
        }
    }

    #[test]
    fn relationship_targets_stay_in_package_and_external_targets_are_evidence() {
        assert_eq!(
            resolve_relationship_target("xl/worksheets/sheet1.xml", "../comments1.xml").unwrap(),
            "xl/comments1.xml"
        );
        assert_eq!(
            resolve_relationship_target("xl/workbook.xml", "/xl/styles.xml").unwrap(),
            "xl/styles.xml"
        );
        for target in [
            "../../outside",
            "https://example.com/a",
            "//example.com/a",
            "%2e%2e/%2e%2e/outside",
            "a%2fb",
            "a\\b",
        ] {
            assert!(
                resolve_relationship_target("xl/workbook.xml", target).is_err(),
                "{target}"
            );
        }
        let rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="url" Type="urn:hyperlink" Target="https://example.invalid/a" TargetMode="External"/></Relationships>"#,
            xml::PACKAGE_REL_NS
        );
        let package = Package::from_bytes(
            minimal(&[("xl/_rels/workbook.xml.rels", rels.as_bytes())]),
            &Limits::default(),
        )
        .unwrap();
        let rels = package.relationships("xl/workbook.xml").unwrap();
        assert_eq!(rels[0].target_mode, TargetMode::External);
        assert!(rels[0].resolved_target.is_none());
    }

    #[test]
    fn opening_relationship_parts_must_pass_crc_before_parsing() {
        let mut bytes = minimal(&[("_rels/test.xml.rels", b"<invalid relationship XML")]);
        let central = bytes
            .windows(4)
            .rposition(|window| window == b"PK\x01\x02")
            .unwrap();
        let local =
            u32::from_le_bytes(bytes[central + 42..central + 46].try_into().unwrap()) as usize;
        bytes[central + 16] ^= 1;
        bytes[local + 14] ^= 1;
        let error = Package::from_bytes(bytes, &Limits::default()).unwrap_err();
        assert!(error.to_string().contains("ZIP decompression/CRC failed"));
    }

    #[test]
    fn damaged_zip_and_lied_expanded_sizes_are_rejected() {
        let mut bytes = minimal(&[("test", b"some payload")]);
        bytes.truncate(bytes.len() - 3);
        assert!(matches!(
            Package::from_bytes(bytes, &Limits::default()),
            Err(PackageError::MalformedPackage(_))
        ));
        let mut bytes = minimal(&[("test", &[b'z'; 8192])]);
        let central = bytes
            .windows(4)
            .rposition(|window| window == b"PK\x01\x02")
            .unwrap();
        bytes[central + 24..central + 28].copy_from_slice(&1u32.to_le_bytes());
        let limits = Limits {
            max_part_bytes: 1024,
            ..Limits::default()
        };
        assert!(matches!(
            Package::from_bytes(bytes, &limits),
            Err(PackageError::Limit(_)) | Err(PackageError::MalformedPackage(_))
        ));
    }
}
