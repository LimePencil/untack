//! Saved metadata records and dynamic/rich values, without calculation or
//! rendering. Office's one-based cell indices differ from the ISO prose:
//! <https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/2fd4e47f-0965-4c60-95bd-cff980b6c325>
//! Rich values use the positional keys and zero-based indices in MS-XLSX 5.21:
//! <https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/9058338f-cf3b-4a7b-8f84-622e180eacc5>

use super::strings::{decoded_attribute, decoded_string};
use super::*;

const DYNAMIC: &str = "http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray";
const RICH: &str = "http://schemas.microsoft.com/office/spreadsheetml/2017/richdata";
const RICH_TYPES: &str = "http://schemas.microsoft.com/office/spreadsheetml/2017/richdata2";
const RICH_RELS: &str = "http://schemas.microsoft.com/office/spreadsheetml/2022/richvaluerel";
const DYNAMIC_URI: &str = "{bdbb8cdc-fa1e-496e-a857-3c3f30c029c3}";
const RICH_URI: &str = "{3e2802c4-a4d2-4d8b-9148-e3be6c30e623}";
const DATA_REL: &str = "http://schemas.microsoft.com/office/2017/06/relationships/rdRichValue";
const STRUCTURE_REL: &str =
    "http://schemas.microsoft.com/office/2017/06/relationships/rdRichValueStructure";
const TYPES_REL: &str =
    "http://schemas.microsoft.com/office/2017/06/relationships/rdRichValueTypes";
const VALUE_RELS_REL: &str =
    "http://schemas.microsoft.com/office/2022/10/relationships/richValueRel";

fn position(index: usize, one_based: bool) -> Result<u32, PackageError> {
    u32::try_from(index)
        .ok()
        .and_then(|index| index.checked_add(u32::from(one_based)))
        .ok_or_else(|| malformed("metadata index overflow"))
}

fn parsed_index(node: &XmlNode, attribute: &str) -> Option<u32> {
    node.attr(attribute).and_then(parse_uint)
}

fn parsed_bool(node: &XmlNode, attribute: &str) -> Option<bool> {
    node.attr(attribute)
        .and_then(|value| boolean(scalar_text(value), attribute).ok())
}

fn property(
    node: &XmlNode,
    budget: &mut Budget<'_>,
) -> Result<ExtendedMetadataElement, PackageError> {
    budget.metadata_item()?;
    Ok(ExtendedMetadataElement {
        name: copied(node.local_name(), budget)?,
        namespace: copied_option(node.namespace(), budget)?,
        attributes: counted_attributes(node, budget)?,
        text: copied(&node.text, budget)?,
        children: properties(node, budget)?,
    })
}

fn properties(
    node: &XmlNode,
    budget: &mut Budget<'_>,
) -> Result<Vec<ExtendedMetadataElement>, PackageError> {
    node.children
        .iter()
        .map(|node| property(node, budget))
        .collect()
}

fn ns_children<'a>(
    node: &'a XmlNode,
    namespace: &'a str,
    name: &'a str,
) -> impl Iterator<Item = &'a XmlNode> {
    node.children
        .iter()
        .filter(move |child| child.is(namespace, name))
}

fn unknown_children(node: &XmlNode, namespace: &str, names: &[&str]) -> bool {
    node.children
        .iter()
        .any(|child| child.namespace() != Some(namespace) || !names.contains(&child.local_name()))
}

fn count_incomplete(
    node: &XmlNode,
    actual: usize,
    part: &str,
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
) -> Result<bool, PackageError> {
    count_hint(node, actual, part, budget, &mut workbook.diagnostics)
}

/// Called for each physical, selected worksheet c node while rows stream.
pub(super) fn cell_references(
    node: &XmlNode,
    budget: &mut Budget<'_>,
) -> Result<Option<Box<CellMetadataReference>>, PackageError> {
    if node.attr("cm").is_none() && node.attr("vm").is_none() {
        return Ok(None);
    }
    budget.metadata_item()?;
    let mut attributes = BTreeMap::new();
    for name in ["cm", "vm"] {
        if let Some(value) = node.attr(name) {
            attributes.insert(copied(name, budget)?, copied(value, budget)?);
        }
    }
    Ok(Some(Box::new(CellMetadataReference {
        cell_metadata_index: parsed_index(node, "cm"),
        value_metadata_index: parsed_index(node, "vm"),
        metadata_part: None,
        attributes,
    })))
}

fn metadata_blocks(
    node: &XmlNode,
    budget: &mut Budget<'_>,
    incomplete: &mut bool,
) -> Result<Vec<CellMetadataBlock>, PackageError> {
    *incomplete |= unknown_children(node, node.namespace().unwrap_or(""), &["bk"]);
    let mut result = Vec::new();
    for (index, block) in children(node, "bk").enumerate() {
        budget.metadata_item()?;
        *incomplete |= unknown_children(block, block.namespace().unwrap_or(""), &["rc"]);
        let mut records = Vec::new();
        for record in children(block, "rc") {
            budget.metadata_item()?;
            let type_index = parsed_index(record, "t");
            let record_index = parsed_index(record, "v");
            *incomplete |= type_index.is_none()
                || type_index == Some(0)
                || record_index.is_none()
                || !record.children.is_empty();
            records.push(CellMetadataRecord {
                metadata_type_index: type_index,
                metadata_record_index: record_index,
                attributes: counted_attributes(record, budget)?,
            });
        }
        *incomplete |= records.is_empty();
        result.push(CellMetadataBlock {
            index: position(index, true)?,
            records,
            attributes: counted_attributes(block, budget)?,
        });
    }
    Ok(result)
}

fn future_block(
    node: &XmlNode,
    index: usize,
    name: Option<&str>,
    budget: &mut Budget<'_>,
    incomplete: &mut bool,
    dynamic_partial: &mut bool,
) -> Result<FutureCellMetadataBlock, PackageError> {
    budget.metadata_item()?;
    let mut dynamic_arrays = Vec::new();
    let mut rich_value_indices = Vec::new();
    *incomplete |= unknown_children(node, node.namespace().unwrap_or(""), &["extLst"]);
    for list in children(node, "extLst") {
        *incomplete |= unknown_children(list, list.namespace().unwrap_or(""), &["ext"]);
        for extension in children(list, "ext") {
            if extension.children.is_empty() {
                *incomplete = true;
            }
            for payload in &extension.children {
                if payload.is(DYNAMIC, "dynamicArrayProperties")
                    && name == Some("XLDAPR")
                    && extension
                        .attr("uri")
                        .is_some_and(|uri| uri.eq_ignore_ascii_case(DYNAMIC_URI))
                {
                    budget.metadata_item()?;
                    let dynamic = parsed_bool(payload, "fDynamic");
                    let collapsed = parsed_bool(payload, "fCollapsed");
                    let partial = (payload.attr("fDynamic").is_some() && dynamic.is_none())
                        || (payload.attr("fCollapsed").is_some() && collapsed.is_none())
                        || collapsed == Some(true)
                        || !payload.children.is_empty();
                    *incomplete |= partial;
                    *dynamic_partial |= partial;
                    dynamic_arrays.push(SavedDynamicArrayProperties {
                        dynamic,
                        collapsed,
                        attributes: counted_attributes(payload, budget)?,
                    });
                } else if payload.is(RICH, "rvb")
                    && name == Some("XLRICHVALUE")
                    && extension
                        .attr("uri")
                        .is_some_and(|uri| uri.eq_ignore_ascii_case(RICH_URI))
                {
                    budget.metadata_item()?;
                    let value_index = parsed_index(payload, "i");
                    *incomplete |= value_index.is_none() || !payload.children.is_empty();
                    rich_value_indices.push(value_index);
                } else {
                    *incomplete = true;
                    if payload.namespace() == Some(DYNAMIC) {
                        *dynamic_partial = true;
                    }
                }
            }
        }
    }
    *incomplete |= dynamic_arrays.is_empty() && rich_value_indices.is_empty();
    *incomplete |= dynamic_arrays.len() > 1 || rich_value_indices.len() > 1;
    *dynamic_partial |= dynamic_arrays.len() > 1;
    Ok(FutureCellMetadataBlock {
        index: position(index, false)?,
        dynamic_arrays,
        rich_value_indices,
        attributes: counted_attributes(node, budget)?,
    })
}

struct MetadataSource<'a> {
    source: &'a str,
    part: &'a str,
    rel: &'a Relationship,
}

fn metadata_part(
    document: &XmlDocument,
    MetadataSource { source, part, rel }: MetadataSource<'_>,
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<CellMetadataPart, PackageError> {
    let root = &document.root;
    if !spreadsheet(root) || root.local_name() != "metadata" {
        return Err(malformed(format!("invalid metadata root in {part}")));
    }
    budget.metadata_item()?;
    let alternatives = document
        .raw_elements
        .iter()
        .any(|(ns, local)| ns.as_deref() == Some(crate::xml::MC_NS) && local == "AlternateContent");
    let mut incomplete = alternatives
        || root.children.iter().any(|node| {
            !spreadsheet(node)
                || !matches!(
                    node.local_name(),
                    "metadataTypes" | "futureMetadata" | "cellMetadata" | "valueMetadata"
                )
        });
    let mut dynamic_partial = alternatives;
    let mut types = Vec::new();
    if let Some(collection) = singleton(root, "metadataTypes")? {
        incomplete |= unknown_children(
            collection,
            collection.namespace().unwrap_or(""),
            &["metadataType"],
        );
        for (index, node) in children(collection, "metadataType").enumerate() {
            budget.metadata_item()?;
            incomplete |= node.attr("name").is_none() || !node.children.is_empty();
            types.push(CellMetadataType {
                index: position(index, true)?,
                name: copied_option(node.attr("name"), budget)?,
                attributes: counted_attributes(node, budget)?,
            });
        }
        incomplete |= count_incomplete(collection, types.len(), part, workbook, budget)?;
    }
    let mut future = Vec::new();
    let mut names = BTreeSet::new();
    for collection in children(root, "futureMetadata") {
        budget.metadata_item()?;
        let name = copied_option(collection.attr("name"), budget)?;
        incomplete |= name.is_none()
            || !names.insert(name.clone())
            || unknown_children(collection, collection.namespace().unwrap_or(""), &["bk"]);
        let blocks = children(collection, "bk")
            .enumerate()
            .map(|(index, node)| {
                future_block(
                    node,
                    index,
                    name.as_deref(),
                    budget,
                    &mut incomplete,
                    &mut dynamic_partial,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        incomplete |= count_incomplete(collection, blocks.len(), part, workbook, budget)?;
        future.push(FutureCellMetadata {
            name,
            blocks,
            attributes: counted_attributes(collection, budget)?,
        });
    }
    let mut cell_metadata = Vec::new();
    let mut value_metadata = Vec::new();
    for (local, output) in [
        ("cellMetadata", &mut cell_metadata),
        ("valueMetadata", &mut value_metadata),
    ] {
        if let Some(collection) = singleton(root, local)? {
            *output = metadata_blocks(collection, budget, &mut incomplete)?;
            incomplete |= count_incomplete(collection, output.len(), part, workbook, budget)?;
        }
    }
    for block in cell_metadata.iter().chain(&value_metadata) {
        for record in &block.records {
            let type_name = record
                .metadata_type_index
                .and_then(|index| index.checked_sub(1))
                .and_then(|index| types.get(index as usize))
                .and_then(|item| item.name.as_deref());
            let collection = future
                .iter()
                .find(|collection| collection.name.as_deref() == type_name && type_name.is_some());
            if record
                .metadata_record_index
                .and_then(|index| {
                    collection.and_then(|collection| collection.blocks.get(index as usize))
                })
                .is_none()
            {
                incomplete = true;
            }
        }
    }
    let has_dynamic = future
        .iter()
        .flat_map(|future| &future.blocks)
        .any(|block| !block.dynamic_arrays.is_empty());
    if has_dynamic {
        mark(features, "dynamic_arrays", part, dynamic_partial);
    }
    if future
        .iter()
        .flat_map(|future| &future.blocks)
        .any(|block| !block.rich_value_indices.is_empty())
    {
        mark(features, "rich_values", part, incomplete);
    }
    mark(features, "cell_metadata", part, incomplete);
    Ok(CellMetadataPart {
        source_part: copied(part, budget)?,
        relationship_source_part: copied(source, budget)?,
        relationship_id: copied(&rel.id, budget)?,
        metadata_types: types,
        future_metadata: future,
        cell_metadata,
        value_metadata,
        attributes: counted_attributes(root, budget)?,
        properties: properties(root, budget)?,
    })
}

fn rich_part(
    document: &XmlDocument,
    MetadataSource { source, part, rel }: MetadataSource<'_>,
    package: &Package,
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<RichValuePart, PackageError> {
    let root = &document.root;
    budget.metadata_item()?;
    let mut incomplete = document
        .raw_elements
        .iter()
        .any(|(ns, local)| ns.as_deref() == Some(crate::xml::MC_NS) && local == "AlternateContent");
    let content = match rel.relationship_type.as_str() {
        DATA_REL => {
            if !root.is(RICH, "rvData") {
                return Err(malformed(format!("invalid rvData root in {part}")));
            }
            incomplete |=
                unknown_children(root, RICH, &["rv"]) || parsed_index(root, "count").is_none();
            let mut values = Vec::new();
            for (index, node) in ns_children(root, RICH, "rv").enumerate() {
                budget.metadata_item()?;
                let structure_index = parsed_index(node, "s");
                incomplete |=
                    structure_index.is_none() || unknown_children(node, RICH, &["v", "fb"]);
                let mut scalars = Vec::new();
                for scalar in ns_children(node, RICH, "v") {
                    budget.metadata_item()?;
                    incomplete |= !scalar.children.is_empty();
                    scalars.push(RichValueScalar {
                        source_text: copied(&scalar.text, budget)?,
                        text: decoded_string(&scalar.text, budget)?,
                        attributes: counted_attributes(scalar, budget)?,
                    });
                }
                incomplete |= scalars.is_empty();
                values.push(RichValueRecord {
                    index: position(index, false)?,
                    structure_index,
                    values: scalars,
                    attributes: counted_attributes(node, budget)?,
                });
            }
            incomplete |= count_incomplete(root, values.len(), part, workbook, budget)?;
            RichValueContent::Data { values }
        }
        STRUCTURE_REL => {
            if !root.is(RICH, "rvStructures") {
                return Err(malformed(format!("invalid rvStructures root in {part}")));
            }
            incomplete |=
                unknown_children(root, RICH, &["s"]) || parsed_index(root, "count").is_none();
            let mut structures = Vec::new();
            for (index, node) in ns_children(root, RICH, "s").enumerate() {
                budget.metadata_item()?;
                incomplete |= node.attr("t").is_none() || unknown_children(node, RICH, &["k"]);
                if node.attr("t").is_some_and(|name| {
                    name.starts_with('_') && !matches!(name, "_localImage" | "_error")
                }) {
                    incomplete = true;
                }
                let mut keys = Vec::new();
                for key in ns_children(node, RICH, "k") {
                    budget.metadata_item()?;
                    incomplete |= key.attr("n").is_none()
                        || key
                            .attr("t")
                            .is_some_and(|kind| !matches!(kind, "d" | "i" | "b" | "e" | "s"))
                        || !key.children.is_empty();
                    keys.push(RichValueKey {
                        name: decoded_attribute(key, "n", budget)?,
                        value_type: copied_option(key.attr("t"), budget)?,
                        attributes: counted_attributes(key, budget)?,
                    });
                }
                incomplete |= keys.is_empty();
                if node.attr("t") == Some("_localImage") {
                    incomplete |= !keys.iter().any(|key| {
                        key.name.as_deref() == Some("_rvRel:LocalImageIdentifier")
                            && key.value_type.as_deref() == Some("i")
                    });
                }
                structures.push(RichValueStructure {
                    index: position(index, false)?,
                    value_type: copied_option(node.attr("t"), budget)?,
                    keys,
                    attributes: counted_attributes(node, budget)?,
                });
            }
            incomplete |= count_incomplete(root, structures.len(), part, workbook, budget)?;
            RichValueContent::Structures { structures }
        }
        TYPES_REL => {
            if !root.is(RICH_TYPES, "rvTypesInfo") {
                return Err(malformed(format!("invalid rvTypesInfo root in {part}")));
            }
            incomplete |= unknown_children(root, RICH_TYPES, &["global"]);
            let mut global_key_flags = Vec::new();
            for global in ns_children(root, RICH_TYPES, "global") {
                incomplete |= unknown_children(global, RICH_TYPES, &["keyFlags"]);
                for flags in ns_children(global, RICH_TYPES, "keyFlags") {
                    incomplete |= unknown_children(flags, RICH_TYPES, &["key"]);
                    for key in ns_children(flags, RICH_TYPES, "key") {
                        budget.metadata_item()?;
                        incomplete |= key.attr("name").is_none()
                            || unknown_children(key, RICH_TYPES, &["flag"]);
                        let mut result = Vec::new();
                        for flag in ns_children(key, RICH_TYPES, "flag") {
                            budget.metadata_item()?;
                            let value = parsed_bool(flag, "value");
                            incomplete |= flag.attr("name").is_none()
                                || value.is_none()
                                || !flag.children.is_empty();
                            result.push(RichValueKeyFlag {
                                name: decoded_attribute(flag, "name", budget)?,
                                value,
                                attributes: counted_attributes(flag, budget)?,
                            });
                        }
                        global_key_flags.push(RichValueKeyFlags {
                            name: decoded_attribute(key, "name", budget)?,
                            flags: result,
                            attributes: counted_attributes(key, budget)?,
                        });
                    }
                }
            }
            RichValueContent::Types { global_key_flags }
        }
        VALUE_RELS_REL => {
            if !root.is(RICH_RELS, "richValueRels") {
                return Err(malformed(format!("invalid richValueRels root in {part}")));
            }
            incomplete |= unknown_children(root, RICH_RELS, &["rel"]);
            let saved_relationships = package.relationships(part)?;
            let mut relationships = Vec::new();
            for (index, node) in ns_children(root, RICH_RELS, "rel").enumerate() {
                budget.metadata_item()?;
                let id = relationship_id(node);
                let saved = id.and_then(|id| saved_relationships.iter().find(|rel| rel.id == id));
                incomplete |= saved.is_none() || !node.children.is_empty();
                let relationship = if let Some(saved) = saved {
                    budget.metadata_item()?;
                    incomplete |= saved.target_mode == TargetMode::Internal
                        && !saved
                            .resolved_target
                            .as_deref()
                            .is_some_and(|target| package.contains(target));
                    Some(DrawingRelationshipReference {
                        relationship_id: copied(&saved.id, budget)?,
                        relationship_type: copied(&saved.relationship_type, budget)?,
                        target: copied(&saved.target, budget)?,
                        external: saved.target_mode == TargetMode::External,
                        resolved_part: copied_option(saved.resolved_target.as_deref(), budget)?,
                    })
                } else {
                    None
                };
                relationships.push(RichValueRelationship {
                    index: position(index, false)?,
                    relationship_id: copied_option(id, budget)?,
                    relationship,
                    attributes: counted_attributes(node, budget)?,
                });
            }
            RichValueContent::Relationships { relationships }
        }
        _ => unreachable!("filtered rich metadata relationship"),
    };
    mark(features, "rich_values", part, incomplete);
    Ok(RichValuePart {
        source_part: copied(part, budget)?,
        relationship_source_part: copied(source, budget)?,
        relationship_id: copied(&rel.id, budget)?,
        content,
        attributes: counted_attributes(root, budget)?,
        properties: properties(root, budget)?,
    })
}

fn recognized(rel: &Relationship) -> bool {
    standard_relationship(rel, "sheetMetadata")
        || matches!(
            rel.relationship_type.as_str(),
            DATA_REL | STRUCTURE_REL | TYPES_REL | VALUE_RELS_REL
        )
}

fn validate_links(
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    let unique_metadata = (workbook.cell_metadata.len() == 1).then(|| &workbook.cell_metadata[0]);
    for sheet in &mut workbook.sheets {
        let mut invalid = false;
        let mut present = false;
        for cell in &mut sheet.cells {
            let Some(reference) = cell.metadata.as_mut() else {
                continue;
            };
            present = true;
            if let Some(metadata) = unique_metadata {
                reference.metadata_part = Some(copied(&metadata.source_part, budget)?);
            }
            for (name, index, blocks) in [
                (
                    "cm",
                    reference.cell_metadata_index,
                    unique_metadata.map(|part| &part.cell_metadata),
                ),
                (
                    "vm",
                    reference.value_metadata_index,
                    unique_metadata.map(|part| &part.value_metadata),
                ),
            ] {
                if !reference.attributes.contains_key(name) {
                    continue;
                }
                let valid = match index {
                    Some(0) => true,
                    Some(index) => blocks.is_some_and(|blocks| (index as usize) <= blocks.len()),
                    None => false,
                };
                invalid |= !valid;
            }
        }
        if present {
            mark(features, "cell_metadata", &sheet.part, invalid);
        }
        if invalid {
            diagnostic(
                &mut workbook.diagnostics,
                budget,
                "unresolved_cell_metadata_reference",
                "Some saved cm/vm indices cannot be resolved unambiguously using Office's one-based metadata blocks; lexical indices are retained",
                &sheet.part,
                None,
                Severity::Warning,
            )?;
        }
    }
    let data: Vec<_> = workbook
        .rich_value_parts
        .iter()
        .filter_map(|part| match &part.content {
            RichValueContent::Data { values } => Some((part.source_part.as_str(), values)),
            _ => None,
        })
        .collect();
    let structures: Vec<_> = workbook
        .rich_value_parts
        .iter()
        .filter_map(|part| match &part.content {
            RichValueContent::Structures { structures } => Some(structures),
            _ => None,
        })
        .collect();
    let relations: Vec<_> = workbook
        .rich_value_parts
        .iter()
        .filter_map(|part| match &part.content {
            RichValueContent::Relationships { relationships } => Some(relationships),
            _ => None,
        })
        .collect();
    for part in &workbook.rich_value_parts {
        let invalid = match &part.content {
            RichValueContent::Data { .. } | RichValueContent::Structures { .. } => {
                data.len() != 1 || structures.len() != 1
            }
            RichValueContent::Relationships { .. } => {
                data.len() != 1 || structures.len() != 1 || relations.len() != 1
            }
            RichValueContent::Types { .. } => false,
        };
        if invalid {
            mark(features, "rich_values", &part.source_part, true);
        }
    }
    for (part, values) in &data {
        let mut invalid = structures.len() != 1;
        for value in *values {
            let structure = value.structure_index.and_then(|index| {
                structures
                    .first()
                    .and_then(|structures| structures.get(index as usize))
            });
            if let Some(structure) = structure {
                invalid |= structure.keys.len() != value.values.len();
                for (key, scalar) in structure.keys.iter().zip(&value.values) {
                    if structure.value_type.as_deref() == Some("_localImage")
                        && key.name.as_deref() == Some("_rvRel:LocalImageIdentifier")
                    {
                        invalid |= relations.len() != 1
                            || scalar_text(&scalar.text)
                                .parse::<usize>()
                                .ok()
                                .and_then(|index| {
                                    relations.first().and_then(|relations| relations.get(index))
                                })
                                .and_then(|relation| relation.relationship.as_ref())
                                .is_none();
                    }
                }
            } else {
                invalid = true;
            }
        }
        if invalid {
            mark(features, "rich_values", part, true);
        }
    }
    for part in &workbook.cell_metadata {
        for future in &part.future_metadata {
            for block in &future.blocks {
                for index in &block.rich_value_indices {
                    if data.len() != 1
                        || index
                            .and_then(|index| {
                                data.first()
                                    .and_then(|(_, values)| values.get(index as usize))
                            })
                            .is_none()
                    {
                        mark(features, "cell_metadata", &part.source_part, true);
                        mark(features, "rich_values", &part.source_part, true);
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn extract_workbook(
    package: &Package,
    relationships: &[Relationship],
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
    supported: &mut BTreeSet<String>,
    features: &mut Features,
) -> Result<(), PackageError> {
    let mut pending: Vec<_> = relationships
        .iter()
        .filter(|rel| recognized(rel))
        .cloned()
        .map(|rel| (package.workbook_part().to_owned(), rel))
        .collect();
    let mut seen = BTreeSet::new();
    while let Some((source, rel)) = pending.pop() {
        let feature = if standard_relationship(&rel, "sheetMetadata") {
            "cell_metadata"
        } else {
            "rich_values"
        };
        if rel.target_mode == TargetMode::External {
            mark(features, feature, &source, true);
            diagnostic(
                &mut workbook.diagnostics,
                budget,
                "external_cell_metadata_part",
                "A saved metadata relationship is external; the target is inventoried without opening it",
                &source,
                None,
                Severity::Warning,
            )?;
            continue;
        }
        let part = internal_target(&rel)?;
        if !seen.insert(part.to_owned()) {
            continue;
        }
        let document = xml_part(package, part, budget)?;
        let origin = MetadataSource {
            source: &source,
            part,
            rel: &rel,
        };
        if feature == "cell_metadata" {
            let parsed = metadata_part(&document, origin, workbook, budget, features)?;
            workbook.cell_metadata.push(parsed);
        } else {
            let parsed = rich_part(&document, origin, package, workbook, budget, features)?;
            workbook.rich_value_parts.push(parsed);
        }
        supported.insert(part.to_owned());
        for nested in package.relationships(part)?.into_iter().filter(recognized) {
            pending.push((part.to_owned(), nested));
        }
    }
    // Source order within every collection is stable. Package relationships
    // have no defined order, so order the independent retained parts by path.
    workbook
        .cell_metadata
        .sort_by(|left, right| left.source_part.cmp(&right.source_part));
    workbook
        .rich_value_parts
        .sort_by(|left, right| left.source_part.cmp(&right.source_part));
    validate_links(workbook, budget, features)
}

/// For a cell with a metadata reference, report whether it is inside an MC branch.
pub(super) fn reference_alternatives(node: &XmlNode, ancestors: &[XmlNode]) -> Option<bool> {
    if node.local_name() != "c"
        || (node.attr("cm").is_none() && node.attr("vm").is_none())
        || !spreadsheet(node)
    {
        return None;
    }
    Some(
        ancestors
            .iter()
            .any(|node| node.is(crate::xml::MC_NS, "AlternateContent")),
    )
}

pub(super) fn mark_reference(part: &str, alternatives: bool, features: &mut Features) {
    let consumed = features
        .get("cell_metadata")
        .is_some_and(|(_, parts)| parts.contains(part));
    mark(features, "cell_metadata", part, !consumed || alternatives);
}

/// Raw inventory also sees unselected MC branches and unconsumed orphan parts.
pub(super) fn inventory(document: &XmlDocument, part: &str, features: &mut Features) {
    let alternatives = document.raw_elements.iter().any(|(namespace, local)| {
        namespace.as_deref() == Some(crate::xml::MC_NS) && local == "AlternateContent"
    });
    for (namespace, local) in &document.raw_elements {
        let feature = match namespace.as_deref() {
            Some(DYNAMIC) => Some("dynamic_arrays"),
            Some(RICH | RICH_TYPES | RICH_RELS) => Some("rich_values"),
            Some(SPREADSHEET_NS | STRICT_SPREADSHEET_NS)
                if matches!(
                    local.as_str(),
                    "metadata"
                        | "metadataTypes"
                        | "futureMetadata"
                        | "cellMetadata"
                        | "valueMetadata"
                ) =>
            {
                Some("cell_metadata")
            }
            _ => None,
        };
        if let Some(feature) = feature {
            let consumed = features
                .get(feature)
                .is_some_and(|(_, parts)| parts.contains(part));
            if !consumed || alternatives {
                mark(features, feature, part, true);
            }
        }
    }
}
