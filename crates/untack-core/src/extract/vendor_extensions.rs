//! Saved XML maps and single-cell / table-column bindings (ISO 29500-1
//! 18.5.1.7, 18.5.2 and 18.16). Source-only: no XPath, XSD, external file,
//! connection, import, export, or refresh operation is performed.
//! <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.xmlcolumnproperties>
//! <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.xmlproperties>
//! <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.singlexmlcell>

use super::*;

fn properties(
    node: &XmlNode,
    budget: &mut Budget<'_>,
) -> Result<Vec<ExtendedMetadataElement>, PackageError> {
    node.children
        .iter()
        .map(|child| property(child, budget))
        .collect()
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

fn number(node: &XmlNode, name: &str, incomplete: &mut bool) -> Option<u32> {
    node.attr(name).and_then(|value| {
        let parsed = scalar_text(value).parse().ok();
        *incomplete |= parsed.is_none();
        parsed
    })
}

fn flag(node: &XmlNode, name: &str, incomplete: &mut bool) -> Option<bool> {
    node.attr(name).and_then(|value| {
        let parsed = boolean(scalar_text(value), name).ok();
        *incomplete |= parsed.is_none();
        parsed
    })
}

/// Ambiguous singleton children do not acquire a guessed association. Their
/// complete XML is retained in properties and the independent source inventory.
fn unique<'a>(node: &'a XmlNode, name: &str, incomplete: &mut bool) -> Option<&'a XmlNode> {
    let mut nodes = children(node, name);
    let first = nodes.next();
    if nodes.next().is_some() {
        *incomplete = true;
        None
    } else {
        first
    }
}

fn missing(node: &XmlNode, names: &[&str]) -> bool {
    names.iter().any(|name| node.attr(name).is_none())
}

fn has_alternatives(document: &XmlDocument) -> bool {
    document.raw_elements.iter().any(|(namespace, local)| {
        namespace.as_deref() == Some(crate::xml::MC_NS) && local == "AlternateContent"
    })
}

/// Source inventory also sees unselected compatibility branches and orphan
/// parts. Their vocabulary establishes presence, without assigning ownership.
pub(super) fn inventory(document: &XmlDocument, part: &str, features: &mut Features) {
    let present = document.raw_elements.iter().any(|(namespace, local)| {
        crate::xml::is_spreadsheet_namespace(namespace.as_deref())
            && matches!(local.as_str(), "MapInfo" | "singleXmlCells" | "xmlColumnPr")
    });
    let typed = features
        .get("xml_mappings")
        .is_some_and(|(_, parts)| parts.contains(part));
    if present && !typed {
        mark(features, "xml_mappings", part, true);
    }
}

fn warn(
    diagnostics: &mut Vec<Diagnostic>,
    budget: &mut Budget<'_>,
    part: &str,
    message: &str,
) -> Result<(), PackageError> {
    diagnostic(
        diagnostics,
        budget,
        "incomplete_xml_mapping",
        message,
        part,
        None,
        Severity::Warning,
    )
}

fn finish(
    diagnostics: &mut Vec<Diagnostic>,
    budget: &mut Budget<'_>,
    features: &mut Features,
    part: &str,
    incomplete: bool,
) -> Result<(), PackageError> {
    mark(features, "xml_mappings", part, incomplete);
    if incomplete {
        warn(
            diagnostics,
            budget,
            part,
            "Saved XML mapping has missing, invalid, ambiguous, or compatibility-selected metadata; original attributes and XML remain evidence",
        )?;
    }
    Ok(())
}

fn table_association_warning(
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    features: &mut Features,
    part: &str,
) -> Result<(), PackageError> {
    mark(features, "tables", part, true);
    // tablePart is also used by ordinary, non-XML tables. An unresolved table
    // relationship alone does not establish the presence of an XML mapping.
    if features
        .get("xml_mappings")
        .is_some_and(|(_, parts)| parts.contains(part))
    {
        finish(&mut sheet.diagnostics, budget, features, part, true)?;
    } else {
        diagnostic(
            &mut sheet.diagnostics,
            budget,
            "unresolved_table_relationship",
            "Table source relationship is missing, invalid, duplicated, or external; no XML mapping or worksheet anchor is inferred",
            part,
            None,
            Severity::Warning,
        )?;
    }
    Ok(())
}

fn mapping(
    node: &XmlNode,
    budget: &mut Budget<'_>,
    incomplete: &mut bool,
) -> Result<XmlMappingProperties, PackageError> {
    budget.metadata_item()?;
    *incomplete |= missing(node, &["mapId", "xpath", "xmlDataType"]);
    Ok(XmlMappingProperties {
        source_element_index: node.source_element_index(),
        map_id: number(node, "mapId", incomplete),
        xpath: copied_option(node.attr("xpath"), budget)?,
        xml_data_type: copied_option(node.attr("xmlDataType"), budget)?,
        attributes: counted_attributes(node, budget)?,
        properties: properties(node, budget)?,
    })
}

fn data_binding(
    node: &XmlNode,
    budget: &mut Budget<'_>,
    incomplete: &mut bool,
) -> Result<XmlMapDataBinding, PackageError> {
    budget.metadata_item()?;
    *incomplete |= missing(node, &["DataBindingLoadMode"]);
    Ok(XmlMapDataBinding {
        source_element_index: node.source_element_index(),
        name: copied_option(node.attr("DataBindingName"), budget)?,
        file_binding: flag(node, "FileBinding", incomplete),
        connection_id: number(node, "ConnectionID", incomplete),
        file_binding_name: copied_option(node.attr("FileBindingName"), budget)?,
        load_mode: number(node, "DataBindingLoadMode", incomplete),
        attributes: counted_attributes(node, budget)?,
        properties: properties(node, budget)?,
    })
}

fn map(
    node: &XmlNode,
    budget: &mut Budget<'_>,
    incomplete: &mut bool,
) -> Result<XmlMap, PackageError> {
    budget.metadata_item()?;
    *incomplete |= missing(
        node,
        &[
            "ID",
            "Name",
            "RootElement",
            "SchemaID",
            "ShowImportExportValidationErrors",
            "AutoFit",
            "Append",
            "PreserveSortAFLayout",
            "PreserveFormat",
        ],
    );
    let data_binding = unique(node, "DataBinding", incomplete)
        .map(|node| data_binding(node, budget, incomplete))
        .transpose()?;
    let mut other = Vec::new();
    for child in &node.children {
        if !spreadsheet(child) || child.local_name() != "DataBinding" || data_binding.is_none() {
            other.push(property(child, budget)?);
        }
    }
    Ok(XmlMap {
        source_element_index: node.source_element_index(),
        id: number(node, "ID", incomplete),
        name: copied_option(node.attr("Name"), budget)?,
        root_element: copied_option(node.attr("RootElement"), budget)?,
        schema_id: copied_option(node.attr("SchemaID"), budget)?,
        show_import_export_validation_errors: flag(
            node,
            "ShowImportExportValidationErrors",
            incomplete,
        ),
        auto_fit: flag(node, "AutoFit", incomplete),
        append: flag(node, "Append", incomplete),
        preserve_sort_af_layout: flag(node, "PreserveSortAFLayout", incomplete),
        preserve_format: flag(node, "PreserveFormat", incomplete),
        data_binding,
        attributes: counted_attributes(node, budget)?,
        properties: other,
    })
}

fn map_info(
    document: &XmlDocument,
    part: &str,
    relationship_id: &str,
    budget: &mut Budget<'_>,
) -> Result<(XmlMapInfo, bool), PackageError> {
    let root = &document.root;
    budget.metadata_item()?;
    let mut incomplete = has_alternatives(document) || missing(root, &["SelectionNamespaces"]);
    let mut schemas = Vec::new();
    for node in children(root, "Schema") {
        budget.metadata_item()?;
        incomplete |= missing(node, &["ID"]);
        schemas.push(XmlMapSchema {
            source_element_index: node.source_element_index(),
            id: copied_option(node.attr("ID"), budget)?,
            namespace: copied_option(node.attr("Namespace"), budget)?,
            schema_ref: copied_option(node.attr("SchemaRef"), budget)?,
            attributes: counted_attributes(node, budget)?,
            properties: properties(node, budget)?,
        });
    }
    let mut maps = Vec::new();
    for node in children(root, "Map") {
        maps.push(map(node, budget, &mut incomplete)?);
    }
    // Map->schema associations use this part's exact SchemaID string, never
    // schema order, external locations, or a schema with a similar name.
    let mut schema_ids = BTreeMap::<&str, usize>::new();
    for schema in &schemas {
        if let Some(id) = &schema.id {
            *schema_ids.entry(id).or_default() += 1;
        }
    }
    incomplete |= schema_ids.values().any(|count| *count > 1);
    for map in &maps {
        budget.check_time()?;
        incomplete |= map
            .schema_id
            .as_deref()
            .is_none_or(|id| schema_ids.get(id) != Some(&1));
    }
    let mut other = Vec::new();
    for node in &root.children {
        if !spreadsheet(node) || !matches!(node.local_name(), "Schema" | "Map") {
            other.push(property(node, budget)?);
        }
    }
    Ok((
        XmlMapInfo {
            source_part: copied(part, budget)?,
            relationship_id: copied(relationship_id, budget)?,
            source_element_index: root.source_element_index(),
            selection_namespaces: copied_option(root.attr("SelectionNamespaces"), budget)?,
            attributes: counted_attributes(root, budget)?,
            schemas,
            maps,
            properties: other,
        },
        incomplete,
    ))
}

pub(super) fn extract_workbook(
    package: &Package,
    relationships: &[Relationship],
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
    supported: &mut BTreeSet<String>,
    features: &mut Features,
) -> Result<(), PackageError> {
    let mut seen = BTreeSet::new();
    for rel in relationships
        .iter()
        .filter(|rel| standard_relationship(rel, "xmlMaps"))
    {
        if rel.target_mode == TargetMode::External {
            finish(
                &mut workbook.diagnostics,
                budget,
                features,
                package.workbook_part(),
                true,
            )?;
            continue;
        }
        let part = internal_target(rel)?;
        if !seen.insert(part) {
            finish(&mut workbook.diagnostics, budget, features, part, true)?;
            continue;
        }
        let document = xml_part(package, part, budget)?;
        if !spreadsheet(&document.root) || document.root.local_name() != "MapInfo" {
            finish(&mut workbook.diagnostics, budget, features, part, true)?;
            continue;
        }
        let (info, incomplete) = map_info(&document, part, &rel.id, budget)?;
        workbook.xml_maps.push(info);
        supported.insert(part.to_owned());
        finish(
            &mut workbook.diagnostics,
            budget,
            features,
            part,
            incomplete,
        )?;
    }
    let mut ids = BTreeMap::<u32, usize>::new();
    for info in &workbook.xml_maps {
        for map in &info.maps {
            if let Some(id) = map.id {
                *ids.entry(id).or_default() += 1;
            }
        }
    }
    for info in &workbook.xml_maps {
        if info
            .maps
            .iter()
            .any(|map| map.id.is_some_and(|id| ids[&id] != 1))
        {
            finish(
                &mut workbook.diagnostics,
                budget,
                features,
                &info.source_part,
                true,
            )?;
        }
    }
    let mut owners = BTreeMap::<&str, BTreeSet<&str>>::new();
    for sheet in &workbook.sheets {
        for part in sheet
            .xml_cell_bindings
            .iter()
            .map(|binding| binding.source_part.as_str())
            .chain(
                sheet
                    .xml_table_bindings
                    .iter()
                    .map(|binding| binding.source_part.as_str()),
            )
        {
            owners.entry(part).or_default().insert(&sheet.id);
        }
    }
    let ambiguous_parts: BTreeSet<String> = owners
        .into_iter()
        .filter(|(_, sheets)| sheets.len() > 1)
        .map(|(part, _)| part.to_owned())
        .collect();
    for sheet in &mut workbook.sheets {
        let mut unresolved = BTreeSet::new();
        for binding in &sheet.xml_cell_bindings {
            if ambiguous_parts.contains(&binding.source_part)
                || binding
                    .mapping
                    .as_ref()
                    .and_then(|mapping| mapping.map_id)
                    .is_none_or(|id| ids.get(&id) != Some(&1))
            {
                unresolved.insert(binding.source_part.clone());
            }
        }
        for binding in &sheet.xml_table_bindings {
            if ambiguous_parts.contains(&binding.source_part)
                || binding
                    .mapping
                    .map_id
                    .is_none_or(|id| ids.get(&id) != Some(&1))
            {
                unresolved.insert(binding.source_part.clone());
            }
        }
        for part in unresolved {
            mark(features, "xml_mappings", &part, true);
            warn(
                &mut sheet.diagnostics,
                budget,
                &part,
                "XML binding has no unique saved workbook map ID or worksheet owner; no map, schema, or owner association is inferred",
            )?;
        }
    }
    Ok(())
}

fn single_cells(
    document: &XmlDocument,
    part: &str,
    relationship_id: &str,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    let mut incomplete = has_alternatives(document);
    let mut ids = BTreeSet::new();
    for node in children(&document.root, "singleXmlCell") {
        budget.metadata_item()?;
        incomplete |= missing(node, &["id", "r", "connectionId"]);
        let reference = copied_option(node.attr("r"), budget)?;
        let range = reference
            .as_deref()
            .and_then(|value| scalar_text(value).parse::<CellRange>().ok())
            .filter(|range| range.is_single());
        incomplete |= range.is_none();
        let cell_props = unique(node, "xmlCellPr", &mut incomplete);
        incomplete |= cell_props.is_none();
        let xml_props = cell_props.and_then(|node| unique(node, "xmlPr", &mut incomplete));
        incomplete |= xml_props.is_none();
        let mapping = xml_props
            .map(|node| mapping(node, budget, &mut incomplete))
            .transpose()?;
        if let Some(cell_props) = cell_props {
            incomplete |= missing(cell_props, &["id"]);
        }
        let id = number(node, "id", &mut incomplete);
        incomplete |= id.is_some_and(|id| !ids.insert(id));
        sheet.xml_cell_bindings.push(XmlCellBinding {
            source_part: copied(part, budget)?,
            relationship_id: copied(relationship_id, budget)?,
            source_element_index: node.source_element_index(),
            id,
            reference,
            range,
            connection_id: number(node, "connectionId", &mut incomplete),
            cell_property_id: cell_props.and_then(|node| number(node, "id", &mut incomplete)),
            unique_name: copied_option(
                cell_props.and_then(|node| node.attr("uniqueName")),
                budget,
            )?,
            cell_properties_attributes: cell_props
                .map(|node| counted_attributes(node, budget))
                .transpose()?,
            mapping,
            attributes: counted_attributes(node, budget)?,
            properties: properties(node, budget)?,
        });
    }
    finish(&mut sheet.diagnostics, budget, features, part, incomplete)
}

fn table_columns(
    document: &XmlDocument,
    part: &str,
    relationship_id: &str,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    let root = &document.root;
    let mut incomplete = has_alternatives(document);
    let mut present = false;
    let mut column_ids = BTreeSet::new();
    let table_reference = root.attr("ref");
    let table_range =
        table_reference.and_then(|value| scalar_text(value).parse::<CellRange>().ok());
    for collection in children(root, "tableColumns") {
        for (column_index, column) in children(collection, "tableColumn").enumerate() {
            let column_id = number(column, "id", &mut incomplete);
            incomplete |= column_id.is_some_and(|id| !column_ids.insert(id));
            let mappings = children(column, "xmlColumnPr");
            incomplete |= mappings.clone().nth(1).is_some();
            for node in mappings {
                present = true;
                budget.metadata_item()?;
                incomplete |= missing(root, &["id", "ref"])
                    || missing(column, &["id", "name"])
                    || table_range.is_none();
                let mapping = mapping(node, budget, &mut incomplete)?;
                sheet.xml_table_bindings.push(XmlTableBinding {
                    source_part: copied(part, budget)?,
                    relationship_id: copied(relationship_id, budget)?,
                    source_element_index: node.source_element_index(),
                    table_id: number(root, "id", &mut incomplete),
                    table_name: copied_option(root.attr("name"), budget)?,
                    table_reference: copied_option(table_reference, budget)?,
                    table_range,
                    table_attributes: counted_attributes(root, budget)?,
                    column_index: u32::try_from(column_index)
                        .map_err(|_| malformed("XML mapping column index overflow"))?,
                    column_id,
                    column_name: copied_option(column.attr("name"), budget)?,
                    column_attributes: counted_attributes(column, budget)?,
                    denormalized: flag(node, "denormalized", &mut incomplete),
                    mapping,
                    properties: properties(column, budget)?,
                });
            }
        }
    }
    if present {
        incomplete |= children(root, "tableColumns").take(2).count() != 1;
        finish(&mut sheet.diagnostics, budget, features, part, incomplete)?;
    }
    Ok(())
}

pub(super) fn extract_sheet(
    package: &Package,
    worksheet: &XmlDocument,
    relationships: &[Relationship],
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<Vec<String>, PackageError> {
    let root = &worksheet.root;
    let before = sheet.xml_cell_bindings.len() + sheet.xml_table_bindings.len();
    let mut consumed = Vec::new();
    let mut seen = BTreeSet::new();
    for rel in relationships
        .iter()
        .filter(|rel| standard_relationship(rel, "tableSingleCells"))
    {
        if rel.target_mode == TargetMode::External {
            let part = sheet.part.clone();
            finish(&mut sheet.diagnostics, budget, features, &part, true)?;
            continue;
        }
        let part = internal_target(rel)?;
        if !seen.insert(part) {
            finish(&mut sheet.diagnostics, budget, features, part, true)?;
            continue;
        }
        let document = xml_part(package, part, budget)?;
        if !spreadsheet(&document.root) || document.root.local_name() != "singleXmlCells" {
            finish(&mut sheet.diagnostics, budget, features, part, true)?;
            continue;
        }
        single_cells(&document, part, &rel.id, sheet, budget, features)?;
        consumed.push(part.to_owned());
    }
    seen.clear();
    for collection in children(root, "tableParts") {
        for node in children(collection, "tablePart") {
            let rel = relationship_id(node).and_then(|id| {
                let matching: Vec<_> = relationships.iter().filter(|rel| rel.id == id).collect();
                (matching.len() == 1).then(|| matching[0])
            });
            let Some(rel) = rel.filter(|rel| {
                standard_relationship(rel, "table") && rel.target_mode == TargetMode::Internal
            }) else {
                let part = sheet.part.clone();
                table_association_warning(sheet, budget, features, &part)?;
                continue;
            };
            let part = internal_target(rel)?;
            if !seen.insert(part) {
                table_association_warning(sheet, budget, features, part)?;
                continue;
            }
            let document = xml_part(package, part, budget)?;
            if !spreadsheet(&document.root) || document.root.local_name() != "table" {
                table_association_warning(sheet, budget, features, part)?;
                continue;
            }
            table_columns(&document, part, &rel.id, sheet, budget, features)?;
            // A typed XML binding is not complete semantic coverage of a table.
            // Leave the table part's broader unsupported inventory unchanged.
        }
    }
    if has_alternatives(worksheet)
        && before < sheet.xml_cell_bindings.len() + sheet.xml_table_bindings.len()
    {
        let part = sheet.part.clone();
        finish(&mut sheet.diagnostics, budget, features, &part, true)?;
    }
    Ok(consumed)
}
