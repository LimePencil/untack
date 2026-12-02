//! Read stored PivotTable and PivotCache structures without refreshing a source,
//! resolving aggregates, applying filters, or constructing rendered cell values.

use super::{inventory::inventory_xml, *};

#[cfg(test)]
mod text_tests {
    use super::*;

    #[test]
    fn decoded_attribute_keys_and_values_share_exact_text_budget() {
        let limits = Limits::default();
        let document = parse_xml(
            format!(r#"<cacheField xmlns="{SPREADSHEET_NS}" name="_x0041_" caption="" formula="_x000A_" propertyName="plain"/>"#).as_bytes(),
            &limits,
        ).unwrap();
        let mut budget = Budget::new(&limits, Instant::now());
        let mut decoded = 0;
        let field = cache_field(&document.root, 0, &mut decoded, &mut budget).unwrap();
        assert_eq!(decoded, 2);
        let expected = field
            .attributes
            .iter()
            .chain(field.decoded_attributes.iter())
            .map(|(key, value)| key.len() + value.len())
            .sum::<usize>()
            + field.name.as_ref().unwrap().len()
            + field.caption.as_ref().unwrap().len()
            + field.formula.as_ref().unwrap().len();
        assert_eq!(budget.decoded_text, expected as u64);
        for (allowance, succeeds) in [(expected as u64, true), (expected as u64 - 1, false)] {
            let limits = Limits {
                max_decoded_text_bytes: allowance,
                ..Limits::default()
            };
            let result = cache_field(
                &document.root,
                0,
                &mut 0,
                &mut Budget::new(&limits, Instant::now()),
            );
            assert_eq!(result.is_ok(), succeeds);
            if let Err(error) = result {
                assert!(error.to_string().contains("decoded model text bytes"));
            }
        }
    }
}

fn index(index: usize) -> Result<u32, PackageError> {
    u32::try_from(index).map_err(|_| malformed("pivot collection index overflow"))
}

fn signed(node: &XmlNode, attribute: &str) -> Result<Option<i32>, PackageError> {
    node.attr(attribute)
        .map(|value| {
            scalar_text(value)
                .parse()
                .map_err(|_| malformed(format!("invalid pivot {attribute}: {value}")))
        })
        .transpose()
}

fn metadata(node: &XmlNode, budget: &mut Budget<'_>) -> Result<PivotMetadata, PackageError> {
    budget.metadata_item()?;
    let mut descendants = Vec::new();
    for child in &node.children {
        if !extensions::decoration(child) {
            descendants.push(metadata(child, budget)?);
        }
    }
    Ok(PivotMetadata {
        namespace: copied_option(node.namespace(), budget)?,
        element: copied(node.local_name(), budget)?,
        attributes: counted_attributes(node, budget)?,
        text: copied(&node.text, budget)?,
        children: descendants,
    })
}

fn other_children(
    node: &XmlNode,
    known: &[&str],
    budget: &mut Budget<'_>,
) -> Result<Vec<PivotMetadata>, PackageError> {
    let mut output = Vec::new();
    for child in &node.children {
        if !extensions::decoration(child)
            && (!spreadsheet(child) || !known.contains(&child.local_name()))
        {
            output.push(metadata(child, budget)?);
        }
    }
    Ok(output)
}

/// Preserve additions below typed collection wrappers without copying their
/// ordinary, potentially large item pools a second time. Retained children keep
/// their original wrapper so the extension's field/item scope remains explicit.
fn collection_extras(
    collection: &XmlNode,
    known_child: &str,
    extra_known_child: impl Fn(&XmlNode) -> bool,
    budget: &mut Budget<'_>,
) -> Result<Option<PivotMetadata>, PackageError> {
    let mut extras = Vec::new();
    for child in &collection.children {
        if !extensions::decoration(child)
            && (!spreadsheet(child)
                || child.local_name() != known_child
                || extra_known_child(child))
        {
            extras.push(metadata(child, budget)?);
        }
    }
    if extras.is_empty() {
        return Ok(None);
    }
    budget.metadata_item()?;
    Ok(Some(PivotMetadata {
        namespace: copied_option(collection.namespace(), budget)?,
        element: copied(collection.local_name(), budget)?,
        attributes: counted_attributes(collection, budget)?,
        text: copied(&collection.text, budget)?,
        children: extras,
    }))
}

fn attributes_beyond(node: &XmlNode, known: &str) -> bool {
    node.attributes
        .iter()
        .any(|attribute| attribute.name.namespace.is_some() || attribute.name.local_name != known)
}

fn value(node: &XmlNode, budget: &mut Budget<'_>) -> Result<PivotValue, PackageError> {
    budget.metadata_item()?;
    let kind = if spreadsheet(node) {
        match node.local_name() {
            "m" => PivotValueKind::Missing,
            "n" => PivotValueKind::Number,
            "b" => PivotValueKind::Boolean,
            "e" => PivotValueKind::Error,
            "s" => PivotValueKind::String,
            "d" => PivotValueKind::DateTime,
            "x" => PivotValueKind::SharedIndex,
            _ => PivotValueKind::Unknown,
        }
    } else {
        PivotValueKind::Unknown
    };
    let raw = node.attr("v");
    let numeric_value = if kind == PivotValueKind::Number {
        raw.and_then(|value| scalar_text(value).parse::<f64>().ok())
            .filter(|value| value.is_finite())
    } else {
        None
    };
    // Invalid saved scalars remain lexical evidence instead of becoming zero,
    // false, or an invented valid index. Their kind remains explicit.
    let boolean_value = if kind == PivotValueKind::Boolean {
        raw.and_then(|value| match scalar_text(value) {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        })
    } else {
        None
    };
    let shared_index = if kind == PivotValueKind::SharedIndex {
        raw.and_then(parse_uint)
    } else {
        None
    };
    let extras = if kind == PivotValueKind::Unknown {
        vec![metadata(node, budget)?]
    } else {
        other_children(node, &[], budget)?
    };
    // Cache records can contain over a million scalars. Retain v only once;
    // allocating a BTreeMap node for every v would dwarf the actual evidence.
    let mut attributes = BTreeMap::new();
    for attribute in &node.attributes {
        if (attribute.name.namespace.is_none() && attribute.name.local_name == "v")
            || extensions::formatting_attribute(node, &attribute.name)
        {
            continue;
        }
        let key = match &attribute.name.namespace {
            Some(namespace) => format!("{{{namespace}}}{}", attribute.name.local_name),
            None => attribute.name.local_name.clone(),
        };
        budget.text(&key)?;
        attributes.insert(key, copied(&attribute.value, budget)?);
    }
    Ok(PivotValue {
        kind,
        raw_value: copied_option(raw, budget)?,
        numeric_value,
        boolean_value,
        shared_index,
        attributes,
        metadata: extras,
    })
}

fn source(node: &XmlNode, budget: &mut Budget<'_>) -> Result<PivotCacheSource, PackageError> {
    budget.metadata_item()?;
    let worksheet = singleton(node, "worksheetSource")?
        .map(|node| {
            budget.metadata_item()?;
            let reference = copied_option(node.attr("ref"), budget)?;
            Ok::<_, PackageError>(PivotWorksheetSource {
                range: reference.as_deref().and_then(|value| value.parse().ok()),
                reference,
                sheet: copied_option(node.attr("sheet"), budget)?,
                name: copied_option(node.attr("name"), budget)?,
                relationship_id: copied_option(relationship_id(node), budget)?,
                attributes: counted_attributes(node, budget)?,
            })
        })
        .transpose()?;
    let mut extras = other_children(node, &["worksheetSource"], budget)?;
    if let Some(worksheet) = singleton(node, "worksheetSource")? {
        if !worksheet.children.is_empty() {
            extras.push(metadata(worksheet, budget)?);
        }
    }
    Ok(PivotCacheSource {
        source_type: copied_option(node.attr("type"), budget)?,
        connection_id: optional_uint(node, "connectionId")?,
        attributes: counted_attributes(node, budget)?,
        worksheet,
        metadata: extras,
    })
}

fn cache_field(
    node: &XmlNode,
    position: usize,
    decoded_contexts: &mut u64,
    budget: &mut Budget<'_>,
) -> Result<PivotCacheField, PackageError> {
    budget.metadata_item()?;
    let mut decoded_attributes = BTreeMap::new();
    // ISO 29500 cacheField defines exactly these attributes as ST_Xstring.
    // Namespaced lookalikes and unknown attributes remain uninterpreted.
    for attribute in &node.attributes {
        if attribute.name.namespace.is_some()
            || !matches!(
                attribute.name.local_name.as_str(),
                "name" | "caption" | "formula" | "propertyName"
            )
            || !crate::xml::has_ooxml_attribute_escape(
                &node.name,
                &attribute.name,
                &attribute.value,
            )
        {
            continue;
        }
        let (decoded, complete) = crate::xstring::decode_with_status(&attribute.value);
        if decoded != attribute.value {
            budget.text(&decoded)?;
            decoded_attributes.insert(copied(&attribute.name.local_name, budget)?, decoded);
        }
        *decoded_contexts += u64::from(complete);
    }
    let shared_items = singleton(node, "sharedItems")?
        .map(|shared| {
            budget.metadata_item()?;
            let mut items = Vec::new();
            for item in &shared.children {
                items.push(value(item, budget)?);
            }
            Ok::<_, PackageError>(PivotSharedItems {
                declared_count: optional_uint(shared, "count")?,
                attributes: counted_attributes(shared, budget)?,
                items,
            })
        })
        .transpose()?;
    Ok(PivotCacheField {
        decoded_attributes,
        index: index(position)?,
        name: copied_option(node.attr("name"), budget)?,
        caption: copied_option(node.attr("caption"), budget)?,
        formula: copied_option(node.attr("formula"), budget)?,
        number_format_id: optional_uint(node, "numFmtId")?,
        attributes: counted_attributes(node, budget)?,
        shared_items,
        metadata: other_children(node, &["sharedItems"], budget)?,
    })
}

fn parse_records(
    package: &Package,
    rel: &Relationship,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<PivotCacheRecords, PackageError> {
    let part = internal_target(rel)?;
    budget.check_time()?;
    let bytes = package.read_part_bytes(part)?;
    let remaining = remaining_xml_limits(budget)?;
    let mut rows = Vec::new();
    let mut row_metadata = BTreeMap::new();
    let mut read_record = |node: &XmlNode| -> Result<(), PackageError> {
        budget.metadata_item()?;
        if !node.attributes.is_empty() || !node.text.is_empty() {
            budget.metadata_item()?;
            row_metadata.insert(
                index(rows.len())?,
                PivotMetadata {
                    namespace: copied_option(node.namespace(), budget)?,
                    element: copied(node.local_name(), budget)?,
                    attributes: counted_attributes(node, budget)?,
                    text: copied(&node.text, budget)?,
                    children: Vec::new(),
                },
            );
        }
        let mut row = Vec::new();
        for item in &node.children {
            row.push(value(item, budget)?);
        }
        rows.push(row);
        Ok(())
    };
    let document = crate::xml::parse_xml_records::<PackageError>(
        &bytes,
        &remaining,
        "pivotCacheRecords",
        "r",
        &mut read_record,
    )
    .map_err(|error| global_time_error(error, budget))?;
    let root = &document.root;
    if root.local_name() != "pivotCacheRecords" || !spreadsheet(root) {
        return Err(malformed(format!(
            "invalid pivot cache records root in {part}"
        )));
    }
    // The XML reader emits effective compatibility records in source order and
    // removes them from this remaining metadata tree.
    inventory_xml(&document, part, features, budget);
    mark(features, "pivot_structures", part, false);
    Ok(PivotCacheRecords {
        source_part: copied(part, budget)?,
        relationship_id: copied(&rel.id, budget)?,
        declared_count: optional_uint(root, "count")?,
        attributes: counted_attributes(root, budget)?,
        rows,
        row_metadata,
        metadata: other_children(root, &["r"], budget)?,
    })
}

fn parse_cache(
    package: &Package,
    registration: &XmlNode,
    rel: &Relationship,
    budget: &mut Budget<'_>,
    supported: &mut BTreeSet<String>,
    features: &mut Features,
) -> Result<PivotCache, PackageError> {
    budget.metadata_item()?;
    let part = internal_target(rel)?;
    let document = xml_part(package, part, budget)?;
    let root = &document.root;
    if root.local_name() != "pivotCacheDefinition" || !spreadsheet(root) {
        return Err(malformed(format!(
            "invalid pivot cache definition root in {part}"
        )));
    }
    let mut fields = Vec::new();
    let mut decoded_contexts = 0;
    let field_collection = singleton(root, "cacheFields")?;
    if let Some(collection) = field_collection {
        for (position, field) in children(collection, "cacheField").enumerate() {
            fields.push(cache_field(field, position, &mut decoded_contexts, budget)?);
        }
    }
    let cache_relationships = package.relationships(part)?;
    let records = match relationship_id(root) {
        Some(id) => {
            let record_rel = relationship(&cache_relationships, id)?;
            if !standard_relationship(record_rel, "pivotCacheRecords") {
                return Err(malformed(format!(
                    "pivot cache records {id} has wrong relationship type"
                )));
            }
            let records = parse_records(package, record_rel, budget, features)?;
            supported.insert(records.source_part.clone());
            Some(records)
        }
        None => None,
    };
    let mut relationships = Vec::new();
    for rel in &cache_relationships {
        budget.metadata_item()?;
        relationships.push(PivotRelationship {
            id: copied(&rel.id, budget)?,
            relationship_type: copied(&rel.relationship_type, budget)?,
            target: copied(&rel.target, budget)?,
            external: rel.target_mode == TargetMode::External,
            resolved_part: copied_option(rel.resolved_target.as_deref(), budget)?,
        });
    }
    if decoded_contexts != 0 {
        budget
            .decoded_escape_contexts
            .insert(part.to_owned(), decoded_contexts);
    }
    inventory_xml(&document, part, features, budget);
    supported.insert(part.to_owned());
    mark(features, "pivot_structures", part, false);
    let mut extras = other_children(root, &["cacheSource", "cacheFields"], budget)?;
    if let Some(collection) = field_collection {
        if let Some(extra) = collection_extras(collection, "cacheField", |_| false, budget)? {
            extras.push(extra);
        }
    }
    Ok(PivotCache {
        cache_id: uint(required_attr(registration, "cacheId")?, "pivot cacheId")?,
        relationship_id: copied(&rel.id, budget)?,
        source_part: copied(part, budget)?,
        registration_attributes: counted_attributes(registration, budget)?,
        attributes: counted_attributes(root, budget)?,
        declared_record_count: optional_uint(root, "recordCount")?,
        source: singleton(root, "cacheSource")?
            .map(|node| source(node, budget))
            .transpose()?,
        fields,
        fields_attributes: field_collection
            .map(|node| counted_attributes(node, budget))
            .transpose()?,
        records,
        relationships,
        metadata: extras,
    })
}

fn field(
    node: &XmlNode,
    position: usize,
    budget: &mut Budget<'_>,
) -> Result<PivotField, PackageError> {
    budget.metadata_item()?;
    let mut items = Vec::new();
    let collection = singleton(node, "items")?;
    if let Some(collection) = collection {
        for item in children(collection, "item") {
            budget.metadata_item()?;
            items.push(PivotFieldItem {
                cache_index: optional_uint(item, "x")?,
                item_type: copied_option(item.attr("t"), budget)?,
                hidden: optional_bool(item, "h")?,
                attributes: counted_attributes(item, budget)?,
            });
        }
    }
    let mut extras = other_children(node, &["items"], budget)?;
    if let Some(collection) = collection {
        if let Some(extra) =
            collection_extras(collection, "item", |item| !item.children.is_empty(), budget)?
        {
            extras.push(extra);
        }
    }
    Ok(PivotField {
        index: index(position)?,
        name: copied_option(node.attr("name"), budget)?,
        axis: copied_option(node.attr("axis"), budget)?,
        data_field: optional_bool(node, "dataField")?,
        attributes: counted_attributes(node, budget)?,
        items,
        items_attributes: collection
            .map(|node| counted_attributes(node, budget))
            .transpose()?,
        metadata: extras,
    })
}

fn axis_fields(
    root: &XmlNode,
    local: &str,
    budget: &mut Budget<'_>,
) -> Result<Vec<i32>, PackageError> {
    let mut output = Vec::new();
    if let Some(collection) = singleton(root, local)? {
        for node in children(collection, "field") {
            budget.metadata_item()?;
            output.push(signed(node, "x")?.ok_or_else(|| malformed("pivot field has no x"))?);
        }
    }
    Ok(output)
}

fn axis_items(
    root: &XmlNode,
    local: &str,
    budget: &mut Budget<'_>,
) -> Result<Vec<PivotAxisItem>, PackageError> {
    let mut output = Vec::new();
    if let Some(collection) = singleton(root, local)? {
        for node in children(collection, "i") {
            budget.metadata_item()?;
            let mut item_indices = Vec::new();
            for item in children(node, "x") {
                budget.metadata_item()?;
                item_indices.push(optional_uint(item, "v")?);
            }
            output.push(PivotAxisItem {
                item_type: copied_option(node.attr("t"), budget)?,
                repeated_count: optional_uint(node, "r")?,
                data_field_index: optional_uint(node, "i")?,
                item_indices,
                attributes: counted_attributes(node, budget)?,
            });
        }
    }
    Ok(output)
}

fn parse_table(
    package: &Package,
    rel: &Relationship,
    budget: &mut Budget<'_>,
    supported: &mut BTreeSet<String>,
    features: &mut Features,
) -> Result<PivotTable, PackageError> {
    budget.metadata_item()?;
    let part = internal_target(rel)?;
    let document = xml_part(package, part, budget)?;
    let root = &document.root;
    if root.local_name() != "pivotTableDefinition" || !spreadsheet(root) {
        return Err(malformed(format!("invalid pivot table root in {part}")));
    }
    let location_node = singleton(root, "location")?;
    let location = location_node
        .map(|node| {
            budget.metadata_item()?;
            let reference = copied_option(node.attr("ref"), budget)?;
            Ok::<_, PackageError>(PivotLocation {
                range: reference.as_deref().and_then(|value| value.parse().ok()),
                reference,
                first_header_row: optional_uint(node, "firstHeaderRow")?,
                first_data_row: optional_uint(node, "firstDataRow")?,
                first_data_column: optional_uint(node, "firstDataCol")?,
                attributes: counted_attributes(node, budget)?,
            })
        })
        .transpose()?;
    let mut fields = Vec::new();
    if let Some(collection) = singleton(root, "pivotFields")? {
        for (position, node) in children(collection, "pivotField").enumerate() {
            fields.push(field(node, position, budget)?);
        }
    }
    let mut page_fields = Vec::new();
    if let Some(collection) = singleton(root, "pageFields")? {
        for node in children(collection, "pageField") {
            budget.metadata_item()?;
            page_fields.push(PivotPageField {
                field_index: signed(node, "fld")?,
                item: optional_uint(node, "item")?,
                hierarchy: signed(node, "hier")?,
                name: copied_option(node.attr("name"), budget)?,
                attributes: counted_attributes(node, budget)?,
            });
        }
    }
    let mut data_fields = Vec::new();
    if let Some(collection) = singleton(root, "dataFields")? {
        for node in children(collection, "dataField") {
            budget.metadata_item()?;
            data_fields.push(PivotDataField {
                name: copied_option(node.attr("name"), budget)?,
                field_index: optional_uint(node, "fld")?,
                subtotal: copied_option(node.attr("subtotal"), budget)?,
                show_data_as: copied_option(node.attr("showDataAs"), budget)?,
                base_field: signed(node, "baseField")?,
                base_item: optional_uint(node, "baseItem")?,
                number_format_id: optional_uint(node, "numFmtId")?,
                attributes: counted_attributes(node, budget)?,
            });
        }
    }
    let mut collection_attributes = BTreeMap::new();
    for local in [
        "pivotFields",
        "rowFields",
        "colFields",
        "pageFields",
        "dataFields",
        "rowItems",
        "colItems",
    ] {
        if let Some(node) = singleton(root, local)? {
            budget.metadata_item()?;
            collection_attributes.insert(copied(local, budget)?, counted_attributes(node, budget)?);
        }
    }
    inventory_xml(&document, part, features, budget);
    supported.insert(part.to_owned());
    mark(features, "pivot_structures", part, false);
    let mut extras = other_children(
        root,
        &[
            "location",
            "pivotFields",
            "rowFields",
            "colFields",
            "pageFields",
            "dataFields",
            "rowItems",
            "colItems",
            "pivotTableStyleInfo",
        ],
        budget,
    )?;
    for (local, child) in [
        ("pivotFields", "pivotField"),
        ("rowFields", "field"),
        ("colFields", "field"),
        ("pageFields", "pageField"),
        ("dataFields", "dataField"),
        ("rowItems", "i"),
        ("colItems", "i"),
    ] {
        if let Some(collection) = singleton(root, local)? {
            let extra = collection_extras(
                collection,
                child,
                |node| match local {
                    "pivotFields" => false, // PivotField retains its own descendants.
                    "rowFields" | "colFields" => {
                        !node.children.is_empty() || attributes_beyond(node, "x")
                    }
                    "rowItems" | "colItems" => node.children.iter().any(|item| {
                        !spreadsheet(item)
                            || item.local_name() != "x"
                            || !item.children.is_empty()
                            || attributes_beyond(item, "v")
                    }),
                    _ => !node.children.is_empty(),
                },
                budget,
            )?;
            if let Some(extra) = extra {
                extras.push(extra);
            }
        }
    }
    if let Some(node) = location_node.filter(|node| !node.children.is_empty()) {
        extras.push(metadata(node, budget)?);
    }
    Ok(PivotTable {
        source_part: copied(part, budget)?,
        relationship_id: copied(&rel.id, budget)?,
        name: copied_option(root.attr("name"), budget)?,
        cache_id: optional_uint(root, "cacheId")?,
        data_caption: copied_option(root.attr("dataCaption"), budget)?,
        attributes: counted_attributes(root, budget)?,
        collection_attributes,
        location,
        fields,
        row_fields: axis_fields(root, "rowFields", budget)?,
        column_fields: axis_fields(root, "colFields", budget)?,
        page_fields,
        data_fields,
        row_items: axis_items(root, "rowItems", budget)?,
        column_items: axis_items(root, "colItems", budget)?,
        metadata: extras,
    })
}

pub(super) fn extract_workbook(
    package: &Package,
    root: &XmlNode,
    relationships: &[Relationship],
    workbook: &mut Workbook,
    budget: &mut Budget<'_>,
    supported: &mut BTreeSet<String>,
    features: &mut Features,
) -> Result<(), PackageError> {
    if let Some(caches) = singleton(root, "pivotCaches")? {
        let mut cache_ids = BTreeSet::new();
        for node in children(caches, "pivotCache") {
            let id = relationship_id(node)
                .ok_or_else(|| malformed("pivotCache has no relationship id"))?;
            let rel = relationship(relationships, id)?;
            if !standard_relationship(rel, "pivotCacheDefinition") {
                return Err(malformed(format!(
                    "pivotCache {id} has wrong relationship type"
                )));
            }
            let cache = parse_cache(package, node, rel, budget, supported, features)?;
            if !cache_ids.insert(cache.cache_id) {
                return Err(malformed("duplicate workbook pivot cacheId"));
            }
            workbook.pivot_caches.push(cache);
        }
    }
    for sheet in &mut workbook.sheets {
        if !budget.includes_sheet(sheet.order) {
            continue;
        }
        let relationships = package.relationships(&sheet.part)?;
        // Pivot Table parts have implicit worksheet relationships: there need
        // not be a referencing element in worksheet XML (ISO 29500 Pivot Table
        // Part). Relationship order gives a stable source order.
        for rel in relationships
            .iter()
            .filter(|rel| standard_relationship(rel, "pivotTable"))
        {
            sheet
                .pivot_tables
                .push(parse_table(package, rel, budget, supported, features)?);
        }
        if !sheet.pivot_tables.is_empty() {
            mark(features, "pivot_structures", &sheet.part, false);
        }
    }
    Ok(())
}
