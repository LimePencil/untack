use super::*;
use crate::model::sheet_rule_counts;
use crate::{
    address::CellRange,
    model::{
        ExtensionContent, ExtensionElement, NameScope, RichValueContent, Sheet, SheetVisibility,
        Workbook,
    },
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn workbook_summary(workbook: &Workbook, extra_extension_count: usize) -> Value {
    let mut summary = json!({
        "schema_version": workbook.schema_version,
        "source": workbook.source,
        "format": workbook.format,
        "extractor": workbook.extractor,
        "format_version": workbook.format_version,
        "producer": workbook.producer,
        "date_system": workbook.date_system,
        "date_system_attribute": workbook.date_system_attribute,
        "sheet_count": workbook.sheets.len(),
        "hidden_sheet_count": workbook.sheets.iter().filter(|sheet| sheet.visibility != SheetVisibility::Visible).count(),
        "formula_results": "saved_only_freshness_unknown",
        "pivot_cache_count": workbook.pivot_caches.len(),
        "binary_pivot_cache_count": workbook.binary_pivot_caches.len(),
        "person_count": workbook.people.len(), "extension_content_count": workbook.extension_content.len() + extra_extension_count,
        "opaque_extension_count": workbook.opaque_extensions.len(),
        "xml_map_info_count": workbook.xml_maps.len(),
        "cell_metadata_part_count": workbook.cell_metadata.len(),
        "rich_value_part_count": workbook.rich_value_parts.len(),
    });
    if let Some(properties) = &workbook.calculation_properties {
        summary["calculation_properties"] = json!(properties);
    }
    if !workbook.binary_recalculation_ids.is_empty() {
        summary["binary_recalculation_id_count"] = json!(workbook.binary_recalculation_ids.len());
    }
    summary
}

fn sheet_summary(sheet: &Sheet, stored_cell_count: u64) -> Value {
    let mut summary = json!({
        "id": sheet.id, "name": sheet.name, "order": sheet.order,
        "visibility": sheet.visibility, "part": sheet.part,
        "source_sheet_id": sheet.source_sheet_id, "relationship_id": sheet.relationship_id,
        "declared_bounds": sheet.declared_bounds, "declared_bounds_raw": sheet.declared_bounds_raw,
        "observed_bounds": sheet.observed_bounds, "stored_cell_count": stored_cell_count,
        "merged_range_count": sheet.merges.len(),
        "row_metadata_count": sheet.rows.len(), "column_metadata_count": sheet.columns.len(),
        "hyperlink_count": sheet.hyperlinks.len(),
        "data_validation_count": sheet.data_validations.as_ref().map_or(0, |rules| rules.rules.len()),
        "pivot_table_count": sheet.pivot_tables.len(),
        "binary_pivot_table_count": sheet.binary_pivot_tables.len(),
        "drawing_text_count": sheet.drawing_text.len(),
        "threaded_comment_count": sheet.threaded_comments.len(),
        "data_validation_extension_count": sheet.data_validation_extensions.len(),
        "xml_cell_binding_count": sheet.xml_cell_bindings.len(),
        "xml_table_binding_count": sheet.xml_table_bindings.len(),
        "rule_counts": sheet_rule_counts(sheet),
    });
    if let Some(name_raw) = &sheet.name_raw {
        summary["name_raw"] = json!(name_raw);
    }
    if sheet.rows_hidden_by_default {
        summary["rows_hidden_by_default"] = json!(true);
    }
    summary
}

pub(super) fn add_workbook_metadata(
    page: &mut Page<'_>,
    sheet: Option<&Sheet>,
    records: ExtensionRecords<'_>,
) -> Result<(), QueryError> {
    let workbook = page.workbook;
    page.add_lazy("workbook", document_source(workbook), || {
        let extra_extension_count = match &records {
            ExtensionRecords::Range(rows) => rows.values().map(Vec::len).sum(),
            _ => 0,
        };
        Ok(workbook_summary(workbook, extra_extension_count))
    })?;
    for coverage in &workbook.coverage {
        if sheet.is_none_or(|sheet| {
            coverage.sheet_ids.is_empty() || coverage.sheet_ids.contains(&sheet.id)
        }) {
            page.add("coverage", document_source(workbook), coverage)?;
        }
    }
    for diagnostic in &workbook.diagnostics {
        if sheet.is_none_or(|sheet| {
            diagnostic
                .source
                .as_ref()
                .is_none_or(|source| source.sheet_id == sheet.id)
        }) {
            let source = diagnostic
                .source
                .as_ref()
                .map_or_else(|| document_source(workbook), QueryCitation::from);
            page.add("diagnostic", source, diagnostic)?;
        }
    }
    for name in &workbook.defined_names {
        if sheet.is_none_or(
            |sheet| !matches!(&name.scope, NameScope::Sheet { sheet_id } if sheet_id != &sheet.id),
        ) {
            let source = match &name.scope {
                NameScope::Sheet { sheet_id } => QueryCitation {
                    file_hash: &workbook.source.sha256,
                    sheet_id: Some(sheet_id),
                    range: None,
                },
                _ => document_source(workbook),
            };
            page.add("defined_name", source, name)?;
        }
    }
    for reference in &workbook.external_references {
        page.add("external_reference", document_source(workbook), reference)?;
    }
    for (person_index, person) in workbook.people.iter().enumerate() {
        page.add_lazy("person", document_source(workbook), || {
            let mut data = project_fields(person, &["properties"])?;
            data["person_index"] = json!(person_index);
            data["property_count"] = json!(person.properties.len());
            Ok(data)
        })?;
        add_element_trees(
            page,
            "person_element",
            document_source(workbook),
            &json!({
                "source_part": person.source_part, "person_index": person_index, "person_id": person.id,
            }),
            &person.properties,
        )?;
    }
    add_extension_content(page, sheet, records)?;
    add_opaque_extensions(page)?;
    add_pivot_caches(page)?;
    add_binary_pivot_caches(page)?;
    add_xml_maps(page)?;
    add_cell_metadata(page)?;
    for (record_index, record) in workbook.native_table_records.iter().enumerate() {
        page.add_lazy("native_table_record", document_source(workbook), || {
            let mut data = serde_json::to_value(record).map_err(serialization_error)?;
            data["record_index"] = json!(record_index);
            Ok(data)
        })?;
    }
    for (record_index, record) in workbook.binary_recalculation_ids.iter().enumerate() {
        page.add_lazy("binary_recalculation_id", document_source(workbook), || {
            let mut data = serde_json::to_value(record).map_err(serialization_error)?;
            data["record_index"] = json!(record_index);
            Ok(data)
        })?;
    }
    Ok(())
}

fn extension_part_owners(
    workbook: &Workbook,
    mut check_time: impl FnMut() -> Result<(), QueryError>,
) -> Result<BTreeMap<&str, Vec<&Sheet>>, QueryError> {
    let mut owners: BTreeMap<&str, Vec<&Sheet>> = BTreeMap::new();
    for sheet in &workbook.sheets {
        check_time()?;
        let mut register = |part| {
            let entries = owners.entry(part).or_default();
            if !entries.iter().any(|owner| owner.id == sheet.id) {
                entries.push(sheet);
            }
        };
        register(sheet.part.as_str());
        for pivot in &sheet.pivot_tables {
            register(pivot.source_part.as_str());
        }
        for text in &sheet.drawing_text {
            register(text.source_part.as_str());
        }
        for image in &sheet.images {
            register(image.drawing_part.as_str());
        }
        for comment in &sheet.threaded_comments {
            register(comment.source_part.as_str());
        }
        for binding in &sheet.xml_cell_bindings {
            register(binding.source_part.as_str());
        }
        for binding in &sheet.xml_table_bindings {
            register(binding.source_part.as_str());
        }
        for comment in &sheet.unattached_comments {
            register(comment.comment.source_part.as_str());
        }
        for cell in &sheet.cells {
            check_time()?;
            for comment in &cell.comments {
                register(comment.source_part.as_str());
            }
        }
    }
    Ok(owners)
}

pub(super) enum ExtensionRecords<'a> {
    Full,
    Range(&'a BTreeMap<usize, Vec<u64>>),
    Cached(&'a mut ExtensionIndex),
}

fn leaf_items(root: &ExtensionElement) -> Option<u64> {
    root.children
        .is_empty()
        .then(|| 2 + root.attributes.len() as u64 + root.text_segments.len() as u64)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtensionSpanKind {
    Excluded,
    Leaf(u64),
    Tree,
}

struct ExtensionSpan {
    end: usize,
    kind: ExtensionSpanKind,
}

#[derive(Default)]
pub(super) struct ExtensionIndex {
    // A RangeReader borrows one immutable workbook. Source ownership can
    // depend on the selected sheet and visibility, but not on the A1 range.
    selection: Option<(usize, bool)>,
    spans: Vec<ExtensionSpan>,
}

impl ExtensionIndex {
    fn build(
        &mut self,
        key: (usize, bool),
        page: &Page<'_>,
        included: impl Fn(&str) -> bool,
    ) -> Result<(), QueryError> {
        const MAX_SPANS: usize = 128;
        let mut spans = Vec::<ExtensionSpan>::new();
        for (index, extension) in page.workbook.extension_content.iter().enumerate() {
            page.check_time()?;
            let root = &extension.element;
            let kind = if !included(&extension.source_part) {
                ExtensionSpanKind::Excluded
            } else if let Some(width) = leaf_items(root) {
                ExtensionSpanKind::Leaf(width)
            } else {
                ExtensionSpanKind::Tree
            };
            if let Some(last) = spans.last_mut()
                && last.kind == kind
            {
                last.end = index + 1;
            } else if spans.len() == MAX_SPANS {
                // Remember that this view is fragmented and keep using its ordinary traversal.
                spans = Vec::new();
                break;
            } else {
                spans.push(ExtensionSpan {
                    end: index + 1,
                    kind,
                });
            }
        }
        self.selection = Some(key);
        self.spans = spans;
        Ok(())
    }

    fn add(&self, page: &mut Page<'_>) -> Result<(), QueryError> {
        let workbook = page.workbook;
        let mut index = 0;
        for span in &self.spans {
            page.check_time()?;
            if span.kind == ExtensionSpanKind::Excluded {
                index = span.end;
                continue;
            }
            while index < span.end {
                if let ExtensionSpanKind::Leaf(width) = span.kind {
                    index += page.skip_unrequested_records(span.end - index, width)?;
                    if index == span.end {
                        break;
                    }
                }
                let extension = &workbook.extension_content[index];
                add_extension_record(page, extension, index, extension.source_element_index)?;
                index += 1;
            }
        }
        Ok(())
    }
}

fn add_extension_content(
    page: &mut Page<'_>,
    selected: Option<&Sheet>,
    records: ExtensionRecords<'_>,
) -> Result<(), QueryError> {
    let workbook = page.workbook;
    if workbook.extension_content.is_empty()
        || ![
            "extension_content",
            "extension_element",
            "extension_attribute",
            "extension_text_segment",
        ]
        .into_iter()
        .any(|kind| page.includes_kind(kind))
    {
        return Ok(());
    }
    let (repeated_rows, extension_index) = match records {
        ExtensionRecords::Full => (None, None),
        ExtensionRecords::Range(rows) => (Some(rows), None),
        ExtensionRecords::Cached(index) => (None, Some(index)),
    };
    let mut index_to_build = None;
    if workbook.extension_content.len() >= 256
        && let (Some(sheet), Some(cache)) = (selected, extension_index)
    {
        let key = (
            std::ptr::from_ref(sheet).addr(),
            page.options.include_hidden,
        );
        if cache.selection != Some(key) {
            index_to_build = Some((cache, key));
        } else if !cache.spans.is_empty() {
            return cache.add(page);
        }
    }
    let all_sheets = selected.is_none()
        && (page.options.include_hidden
            || workbook
                .sheets
                .iter()
                .all(|sheet| sheet.visibility == SheetVisibility::Visible));
    let owners = if all_sheets {
        BTreeMap::new()
    } else {
        extension_part_owners(workbook, || page.check_time())?
    };
    let options = page.options;
    let included = |part: &str| {
        owners.get(part).is_none_or(|owners| {
            owners.iter().any(|owner| {
                sheet_visible(owner, options)
                    && selected.is_none_or(|selected| selected.id == owner.id)
            })
        })
    };
    if let Some((cache, key)) = index_to_build {
        cache.build(key, page, &included)?;
        if !cache.spans.is_empty() {
            return cache.add(page);
        }
    }
    let mut index = 0;
    for (physical_index, extension) in workbook.extension_content.iter().enumerate() {
        let repeats = repeated_rows
            .and_then(|runs| runs.get(&physical_index))
            .map_or(&[][..], Vec::as_slice);
        if !included(&extension.source_part) {
            page.check_time()?;
            index += 1 + repeats.len();
            continue;
        }
        let record_count = 1 + repeats.len();
        let width = leaf_items(&extension.element);
        let mut record_offset = 0;
        while record_offset < record_count {
            if let Some(width) = width {
                let skipped = page.skip_unrequested_records(record_count - record_offset, width)?;
                index += skipped;
                record_offset += skipped;
                if record_offset == record_count {
                    break;
                }
            }
            let ordinal = if record_offset == 0 {
                extension.source_element_index
            } else {
                repeats[record_offset - 1]
            };
            page.check_time()?;
            add_extension_record(page, extension, index, ordinal)?;
            index += 1;
            record_offset += 1;
        }
    }
    Ok(())
}

fn add_extension_record(
    page: &mut Page<'_>,
    extension: &ExtensionContent,
    index: usize,
    ordinal: u64,
) -> Result<(), QueryError> {
    let workbook = page.workbook;
    page.add_lazy("extension_content", document_source(workbook), || {
        let mut data = project_fields(extension, &["element"])?;
        data["extension_index"] = json!(index);
        data["source_element_index"] = json!(ordinal);
        Ok(data)
    })?;
    visit_elements(std::slice::from_ref(&extension.element), |node, path| {
        let source = document_source(workbook);
        page.add_lazy("extension_element", source, || {
            let mut data = project_fields(node, &["children", "attributes", "text_segments"])?;
            data["extension_index"] = json!(index);
            data["source_part"] = json!(extension.source_part);
            data["source_element_index"] = json!(ordinal);
            data["node_path"] = json!(path);
            data["child_count"] = json!(node.children.len());
            data["attribute_count"] = json!(node.attributes.len());
            data["text_segment_count"] = json!(node.text_segments.len());
            Ok(data)
        })?;
        for (attribute_index, attribute) in node.attributes.iter().enumerate() {
            page.add_lazy("extension_attribute", source, || {
                Ok(json!({ "extension_index": index, "node_path": path,
                    "attribute_index": attribute_index, "attribute": attribute }))
            })?;
        }
        for (segment_index, segment) in node.text_segments.iter().enumerate() {
            page.add_lazy("extension_text_segment", source, || {
                let mut data = project_fields(segment, &[])?;
                data["extension_index"] = json!(index);
                data["node_path"] = json!(path);
                data["segment_index"] = json!(segment_index);
                Ok(data)
            })?;
        }
        Ok(())
    })
}

fn add_opaque_extensions(page: &mut Page<'_>) -> Result<(), QueryError> {
    let workbook = page.workbook;
    let chunk_size = page.options.text_limit as usize;
    for (index, extension) in workbook.opaque_extensions.iter().enumerate() {
        let total = extension.raw_hex.len();
        page.add_lazy("opaque_extension", document_source(workbook), || {
            let mut data = project_fields(extension, &["raw_hex"])?;
            data["opaque_extension_index"] = json!(index);
            data["raw_hex_chars"] = json!(total);
            data["chunk_count"] = json!(total.div_ceil(chunk_size));
            Ok(data)
        })?;
        for (chunk_index, chunk) in extension.raw_hex.as_bytes().chunks(chunk_size).enumerate() {
            page.add_lazy(
                "opaque_extension_raw_hex",
                document_source(workbook),
                || {
                    // The model stores encoded bytes, so character and byte offsets
                    // are identical. Reject an invalid authored model without ever
                    // copying the original unbounded hex string into a Value.
                    if !chunk.iter().all(u8::is_ascii_hexdigit) {
                        return Err(QueryError::new(
                            "invalid_model",
                            "opaque extension raw_hex is not hexadecimal",
                        ));
                    }
                    let text = std::str::from_utf8(chunk).expect("validated hexadecimal ASCII");
                    Ok(json!({
                        "opaque_extension_index": index, "chunk_index": chunk_index,
                        "raw_hex_offset": chunk_index * chunk_size, "raw_hex_total_chars": total,
                        "raw_hex": text,
                    }))
                },
            )?;
        }
    }
    Ok(())
}

fn add_pivot_caches(page: &mut Page<'_>) -> Result<(), QueryError> {
    let workbook = page.workbook;
    for cache in &workbook.pivot_caches {
        // Cache records and shared-item pools can contain millions of values.
        // Build only the current item, never a JSON copy of the whole cache.
        page.add_lazy("pivot_cache", document_source(workbook), || {
            let mut data = project_fields(cache, &["fields", "records", "source", "metadata"])?;
            data["field_count"] = json!(cache.fields.len());
            data["records_present"] = json!(cache.records.is_some());
            data["record_count"] = json!(cache.records.as_ref().map(|records| records.rows.len()));
            data["metadata_count"] = json!(cache.metadata.len());
            data["source"] = match &cache.source {
                Some(source) => {
                    let mut summary = project_fields(source, &["metadata"])?;
                    summary["metadata_count"] = json!(source.metadata.len());
                    summary
                }
                None => Value::Null,
            };
            Ok(data)
        })?;
        add_element_trees(
            page,
            "pivot_cache_metadata",
            document_source(workbook),
            &json!({ "cache_id": cache.cache_id, "section": "cache" }),
            &cache.metadata,
        )?;
        if let Some(source) = &cache.source {
            add_element_trees(
                page,
                "pivot_cache_metadata",
                document_source(workbook),
                &json!({ "cache_id": cache.cache_id, "section": "source" }),
                &source.metadata,
            )?;
        }
        for field in &cache.fields {
            page.add_lazy("pivot_cache_field", document_source(workbook), || {
                let mut data = project_fields(field, &["shared_items", "metadata"])?;
                data["cache_id"] = json!(cache.cache_id);
                data["metadata_count"] = json!(field.metadata.len());
                data["shared_items"] = match &field.shared_items {
                    Some(shared) => {
                        let mut data = project_fields(shared, &["items"])?;
                        data["item_count"] = json!(shared.items.len());
                        data
                    }
                    None => Value::Null,
                };
                Ok(data)
            })?;
            add_element_trees(
                page,
                "pivot_cache_metadata",
                document_source(workbook),
                &json!({ "cache_id": cache.cache_id, "field_index": field.index, "section": "field" }),
                &field.metadata,
            )?;
            if let Some(shared) = &field.shared_items {
                for (index, value) in shared.items.iter().enumerate() {
                    page.add_lazy("pivot_cache_shared_item", document_source(workbook), || {
                        Ok(json!({
                            "cache_id": cache.cache_id, "field_index": field.index,
                            "item_index": index, "item": value,
                        }))
                    })?;
                }
            }
        }
        if let Some(records) = &cache.records {
            page.add_lazy("pivot_cache_records", document_source(workbook), || {
                let mut data = project_fields(records, &["rows", "row_metadata", "metadata"])?;
                data["cache_id"] = json!(cache.cache_id);
                data["row_count"] = json!(records.rows.len());
                data["row_metadata_count"] = json!(records.row_metadata.len());
                data["metadata_count"] = json!(records.metadata.len());
                Ok(data)
            })?;
            add_element_trees(
                page,
                "pivot_cache_metadata",
                document_source(workbook),
                &json!({ "cache_id": cache.cache_id, "section": "records" }),
                &records.metadata,
            )?;
            for (index, values) in records.rows.iter().enumerate() {
                page.add_lazy("pivot_cache_record", document_source(workbook), || {
                    Ok(json!({ "cache_id": cache.cache_id, "row_index": index, "values": values }))
                })?;
            }
            for (row_index, metadata) in &records.row_metadata {
                add_element_trees(
                    page,
                    "pivot_cache_record_metadata",
                    document_source(workbook),
                    &json!({ "cache_id": cache.cache_id, "row_index": row_index }),
                    std::slice::from_ref(metadata),
                )?;
            }
        }
    }
    Ok(())
}

fn add_xml_maps(page: &mut Page<'_>) -> Result<(), QueryError> {
    let workbook = page.workbook;
    for (info_index, info) in workbook.xml_maps.iter().enumerate() {
        page.add_lazy("xml_map_info", document_source(workbook), || {
            let mut data = project_fields(info, &["schemas", "maps", "properties"])?;
            data["map_info_index"] = json!(info_index);
            data["schema_count"] = json!(info.schemas.len());
            data["map_count"] = json!(info.maps.len());
            data["property_count"] = json!(info.properties.len());
            Ok(data)
        })?;
        add_element_trees(
            page,
            "xml_map_element",
            document_source(workbook),
            &json!({ "map_info_index": info_index, "source_part": info.source_part, "section": "info" }),
            &info.properties,
        )?;
        for (schema_index, schema) in info.schemas.iter().enumerate() {
            page.add_lazy("xml_map_schema", document_source(workbook), || {
                let mut data = project_fields(schema, &["properties"])?;
                data["map_info_index"] = json!(info_index);
                data["schema_index"] = json!(schema_index);
                data["source_part"] = json!(info.source_part);
                data["property_count"] = json!(schema.properties.len());
                Ok(data)
            })?;
            add_element_trees(
                page,
                "xml_map_element",
                document_source(workbook),
                &json!({ "map_info_index": info_index, "schema_index": schema_index,
                    "source_part": info.source_part, "section": "schema" }),
                &schema.properties,
            )?;
        }
        for (map_index, map) in info.maps.iter().enumerate() {
            page.add_lazy("xml_map", document_source(workbook), || {
                let mut data = project_fields(map, &["properties", "data_binding"])?;
                data["map_info_index"] = json!(info_index);
                data["map_index"] = json!(map_index);
                data["source_part"] = json!(info.source_part);
                data["property_count"] = json!(map.properties.len());
                data["data_binding_present"] = json!(map.data_binding.is_some());
                Ok(data)
            })?;
            add_element_trees(
                page,
                "xml_map_element",
                document_source(workbook),
                &json!({ "map_info_index": info_index, "map_index": map_index,
                    "source_part": info.source_part, "section": "map" }),
                &map.properties,
            )?;
            if let Some(binding) = &map.data_binding {
                page.add_lazy("xml_map_data_binding", document_source(workbook), || {
                    let mut data = project_fields(binding, &["properties"])?;
                    data["map_info_index"] = json!(info_index);
                    data["map_index"] = json!(map_index);
                    data["source_part"] = json!(info.source_part);
                    data["property_count"] = json!(binding.properties.len());
                    Ok(data)
                })?;
                add_element_trees(
                    page,
                    "xml_map_element",
                    document_source(workbook),
                    &json!({ "map_info_index": info_index, "map_index": map_index,
                        "source_part": info.source_part, "section": "data_binding" }),
                    &binding.properties,
                )?;
            }
        }
    }
    Ok(())
}

fn add_cell_metadata(page: &mut Page<'_>) -> Result<(), QueryError> {
    let workbook = page.workbook;
    for (part_index, part) in workbook.cell_metadata.iter().enumerate() {
        page.add_lazy("cell_metadata_part", document_source(workbook), || {
            let mut data = project_fields(
                part,
                &[
                    "metadata_types",
                    "future_metadata",
                    "cell_metadata",
                    "value_metadata",
                    "properties",
                ],
            )?;
            data["part_index"] = json!(part_index);
            data["metadata_type_count"] = json!(part.metadata_types.len());
            data["future_metadata_count"] = json!(part.future_metadata.len());
            data["cell_metadata_count"] = json!(part.cell_metadata.len());
            data["value_metadata_count"] = json!(part.value_metadata.len());
            data["property_count"] = json!(part.properties.len());
            Ok(data)
        })?;
        for metadata_type in &part.metadata_types {
            page.add_lazy("cell_metadata_type", document_source(workbook), || {
                let mut data = project_fields(metadata_type, &[])?;
                data["part_index"] = json!(part_index);
                data["source_part"] = json!(part.source_part);
                Ok(data)
            })?;
        }
        for (future_index, future) in part.future_metadata.iter().enumerate() {
            page.add_lazy("future_cell_metadata", document_source(workbook), || {
                let mut data = project_fields(future, &["blocks"])?;
                data["part_index"] = json!(part_index);
                data["source_part"] = json!(part.source_part);
                data["future_index"] = json!(future_index);
                data["block_count"] = json!(future.blocks.len());
                Ok(data)
            })?;
            for block in &future.blocks {
                page.add_lazy(
                    "future_cell_metadata_block",
                    document_source(workbook),
                    || {
                        let mut data =
                            project_fields(block, &["dynamic_arrays", "rich_value_indices"])?;
                        data["part_index"] = json!(part_index);
                        data["source_part"] = json!(part.source_part);
                        data["future_index"] = json!(future_index);
                        data["dynamic_array_count"] = json!(block.dynamic_arrays.len());
                        data["rich_value_index_count"] = json!(block.rich_value_indices.len());
                        Ok(data)
                    },
                )?;
                for (property_index, properties) in block.dynamic_arrays.iter().enumerate() {
                    page.add_lazy(
                        "saved_dynamic_array_properties",
                        document_source(workbook),
                        || {
                            Ok(
                                json!({ "part_index": part_index, "source_part": part.source_part,
                            "future_index": future_index, "block_index": block.index,
                            "property_index": property_index, "properties": properties }),
                            )
                        },
                    )?;
                }
                for (reference_index, value_index) in block.rich_value_indices.iter().enumerate() {
                    page.add_lazy(
                        "cell_metadata_rich_value_reference",
                        document_source(workbook),
                        || {
                            Ok(
                                json!({ "part_index": part_index, "source_part": part.source_part,
                            "future_index": future_index, "block_index": block.index,
                            "reference_index": reference_index, "value_index": value_index }),
                            )
                        },
                    )?;
                }
            }
        }
        for (section, blocks) in [
            ("cell", &part.cell_metadata),
            ("value", &part.value_metadata),
        ] {
            for block in blocks {
                page.add_lazy("cell_metadata_block", document_source(workbook), || {
                    let mut data = project_fields(block, &["records"])?;
                    data["part_index"] = json!(part_index);
                    data["source_part"] = json!(part.source_part);
                    data["section"] = json!(section);
                    data["record_count"] = json!(block.records.len());
                    Ok(data)
                })?;
                for (record_index, record) in block.records.iter().enumerate() {
                    page.add_lazy("cell_metadata_record", document_source(workbook), || {
                        Ok(
                            json!({ "part_index": part_index, "source_part": part.source_part,
                            "section": section, "block_index": block.index,
                            "record_index": record_index, "record": record }),
                        )
                    })?;
                }
            }
        }
        add_element_trees(
            page,
            "cell_metadata_element",
            document_source(workbook),
            &json!({ "part_index": part_index, "source_part": part.source_part }),
            &part.properties,
        )?;
    }
    add_rich_values(page)
}

fn add_rich_values(page: &mut Page<'_>) -> Result<(), QueryError> {
    let workbook = page.workbook;
    for (part_index, part) in workbook.rich_value_parts.iter().enumerate() {
        let (content_kind, count) = match &part.content {
            RichValueContent::Data { values } => ("data", values.len()),
            RichValueContent::Structures { structures } => ("structures", structures.len()),
            RichValueContent::Types { global_key_flags } => ("types", global_key_flags.len()),
            RichValueContent::Relationships { relationships } => {
                ("relationships", relationships.len())
            }
        };
        page.add_lazy("rich_value_part", document_source(workbook), || {
            let mut data = project_fields(part, &["content", "properties"])?;
            data["part_index"] = json!(part_index);
            data["content_kind"] = json!(content_kind);
            data["entry_count"] = json!(count);
            data["property_count"] = json!(part.properties.len());
            Ok(data)
        })?;
        match &part.content {
            RichValueContent::Data { values } => {
                for record in values {
                    page.add_lazy("rich_value_record", document_source(workbook), || {
                        let mut data = project_fields(record, &["values"])?;
                        data["part_index"] = json!(part_index);
                        data["source_part"] = json!(part.source_part);
                        data["value_count"] = json!(record.values.len());
                        Ok(data)
                    })?;
                    for (value_index, value) in record.values.iter().enumerate() {
                        page.add_lazy("rich_value_scalar", document_source(workbook), || {
                            Ok(json!({ "part_index": part_index, "source_part": part.source_part,
                                "record_index": record.index, "value_index": value_index, "value": value }))
                        })?;
                    }
                }
            }
            RichValueContent::Structures { structures } => {
                for structure in structures {
                    page.add_lazy("rich_value_structure", document_source(workbook), || {
                        let mut data = project_fields(structure, &["keys"])?;
                        data["part_index"] = json!(part_index);
                        data["source_part"] = json!(part.source_part);
                        data["key_count"] = json!(structure.keys.len());
                        Ok(data)
                    })?;
                    for (key_index, key) in structure.keys.iter().enumerate() {
                        page.add_lazy("rich_value_key", document_source(workbook), || {
                            Ok(json!({ "part_index": part_index, "source_part": part.source_part,
                                "structure_index": structure.index, "key_index": key_index, "key": key }))
                        })?;
                    }
                }
            }
            RichValueContent::Types { global_key_flags } => {
                for (key_index, key) in global_key_flags.iter().enumerate() {
                    page.add_lazy("rich_value_key_flags", document_source(workbook), || {
                        let mut data = project_fields(key, &["flags"])?;
                        data["part_index"] = json!(part_index);
                        data["source_part"] = json!(part.source_part);
                        data["key_index"] = json!(key_index);
                        data["flag_count"] = json!(key.flags.len());
                        Ok(data)
                    })?;
                    for (flag_index, flag) in key.flags.iter().enumerate() {
                        page.add_lazy("rich_value_key_flag", document_source(workbook), || {
                            Ok(
                                json!({ "part_index": part_index, "source_part": part.source_part,
                                "key_index": key_index, "flag_index": flag_index, "flag": flag }),
                            )
                        })?;
                    }
                }
            }
            RichValueContent::Relationships { relationships } => {
                for relationship in relationships {
                    page.add_lazy("rich_value_relationship", document_source(workbook), || {
                        let mut data = project_fields(relationship, &[])?;
                        data["part_index"] = json!(part_index);
                        data["source_part"] = json!(part.source_part);
                        Ok(data)
                    })?;
                }
            }
        }
        add_element_trees(
            page,
            "rich_value_element",
            document_source(workbook),
            &json!({ "part_index": part_index, "source_part": part.source_part }),
            &part.properties,
        )?;
    }
    Ok(())
}

fn add_binary_pivot_caches(page: &mut Page<'_>) -> Result<(), QueryError> {
    let workbook = page.workbook;
    for cache in &workbook.binary_pivot_caches {
        page.add_lazy("binary_pivot_cache", document_source(workbook), || {
            let mut data =
                project_fields(cache, &["definition_records", "data", "record_metadata"])?;
            data["definition_record_count"] = json!(cache.definition_records.len());
            data["data_present"] = json!(cache.data.is_some());
            data["record_metadata_count"] = json!(cache.record_metadata.len());
            Ok(data)
        })?;
        for (index, record) in cache.definition_records.iter().enumerate() {
            page.add_lazy("binary_pivot_cache_definition_record", document_source(workbook), || {
                Ok(json!({ "cache_index": cache.index, "record_index": index, "record": record }))
            })?;
        }
        for (metadata_index, metadata) in cache.record_metadata.iter().enumerate() {
            page.add_lazy(
                "binary_pivot_cache_record_metadata",
                document_source(workbook),
                || {
                    Ok(json!({ "cache_index": cache.index, "section": "definition",
                    "metadata_index": metadata_index, "metadata": metadata }))
                },
            )?;
        }
        let Some(data) = &cache.data else { continue };
        page.add_lazy("binary_pivot_cache_data", document_source(workbook), || {
            let mut summary = project_fields(
                data,
                &["fields", "rows", "other_records", "record_metadata"],
            )?;
            summary["cache_index"] = json!(cache.index);
            summary["field_count"] = json!(data.fields.len());
            summary["row_count"] = json!(data.rows.len());
            summary["other_record_count"] = json!(data.other_records.len());
            summary["record_metadata_count"] = json!(data.record_metadata.len());
            Ok(summary)
        })?;
        for field in &data.fields {
            page.add_lazy(
                "binary_pivot_cache_field",
                document_source(workbook),
                || {
                    let mut data = project_fields(
                        field,
                        &[
                            "items",
                            "other_records",
                            "discrete_group_maps",
                            "record_metadata",
                        ],
                    )?;
                    data["cache_index"] = json!(cache.index);
                    data["item_count"] = json!(field.items.len());
                    data["other_record_count"] = json!(field.other_records.len());
                    data["discrete_group_map_count"] = json!(field.discrete_group_maps.len());
                    data["record_metadata_count"] = json!(field.record_metadata.len());
                    Ok(data)
                },
            )?;
            for (index, item) in field.items.iter().enumerate() {
                page.add_lazy("binary_pivot_cache_item", document_source(workbook), || {
                    Ok(json!({
                        "cache_index": cache.index, "field_index": field.index,
                        "item_index": index, "item": item,
                    }))
                })?;
            }
            for (index, record) in field.other_records.iter().enumerate() {
                page.add_lazy(
                    "binary_pivot_cache_field_record",
                    document_source(workbook),
                    || {
                        Ok(json!({
                            "cache_index": cache.index, "field_index": field.index,
                            "record_index": index, "record": record,
                        }))
                    },
                )?;
            }
            for (map_index, map) in field.discrete_group_maps.iter().enumerate() {
                page.add_lazy(
                    "binary_pivot_cache_discrete_group_map",
                    document_source(workbook),
                    || {
                        let mut data = project_fields(map, &["item_indices"])?;
                        data["cache_index"] = json!(cache.index);
                        data["field_index"] = json!(field.index);
                        data["map_index"] = json!(map_index);
                        data["item_count"] = json!(map.item_indices.len());
                        Ok(data)
                    },
                )?;
                for (item_index, group_item_index) in map.item_indices.iter().enumerate() {
                    page.add_lazy(
                        "binary_pivot_cache_discrete_group_item",
                        document_source(workbook),
                        || {
                            Ok(
                                json!({ "cache_index": cache.index, "field_index": field.index,
                            "map_index": map_index, "item_index": item_index,
                            "group_item_index": group_item_index }),
                            )
                        },
                    )?;
                }
            }
            for (metadata_index, metadata) in field.record_metadata.iter().enumerate() {
                page.add_lazy(
                    "binary_pivot_cache_record_metadata",
                    document_source(workbook),
                    || {
                        Ok(
                            json!({ "cache_index": cache.index, "field_index": field.index,
                        "metadata_index": metadata_index, "metadata": metadata }),
                        )
                    },
                )?;
            }
        }
        for (index, row) in data.rows.iter().enumerate() {
            page.add_lazy("binary_pivot_cache_row", document_source(workbook), || {
                Ok(json!({ "cache_index": cache.index, "row_index": index, "row": row }))
            })?;
        }
        for (index, record) in data.other_records.iter().enumerate() {
            page.add_lazy("binary_pivot_cache_record", document_source(workbook), || {
                Ok(json!({ "cache_index": cache.index, "record_index": index, "record": record }))
            })?;
        }
        for (metadata_index, metadata) in data.record_metadata.iter().enumerate() {
            page.add_lazy(
                "binary_pivot_cache_record_metadata",
                document_source(workbook),
                || {
                    Ok(json!({ "cache_index": cache.index,
                    "metadata_index": metadata_index, "metadata": metadata }))
                },
            )?;
        }
    }
    Ok(())
}

fn add_sheet_features(
    page: &mut Page<'_>,
    sheet: &Sheet,
    requested: Option<CellRange>,
    visibility: &VisibilityIndex,
) -> Result<(), QueryError> {
    let workbook = page.workbook;
    for text in &sheet.drawing_text {
        page.check_time()?;
        if (page.options.include_hidden || text.hidden != Some(true))
            && anchor_selected(text.anchor, requested, visibility)
        {
            page.add(
                "drawing_text",
                sheet_source(workbook, sheet, text.anchor),
                text,
            )?;
        }
    }
    for image in &sheet.images {
        page.check_time()?;
        if image_selected(image, requested, page.options.include_hidden, visibility) {
            page.add("image", sheet_source(workbook, sheet, image.anchor), image)?;
        }
    }
    if let Some(validations) = &sheet.data_validations {
        page.add_lazy(
            "data_validations",
            sheet_source(workbook, sheet, None),
            || {
                let mut data = project_fields(validations, &["rules"])?;
                data["rule_count"] = json!(validations.rules.len());
                Ok(data)
            },
        )?;
        for (index, validation) in validations.rules.iter().enumerate() {
            page.check_time()?;
            if rule_ranges_selected(&validation.references, requested, visibility) {
                page.add_lazy(
                    "data_validation",
                    rule_source(workbook, sheet, &validation.references),
                    || {
                        let mut data =
                            serde_json::to_value(validation).map_err(serialization_error)?;
                        data["validation_index"] = json!(index);
                        data["source_part"] = json!(validations.source_part);
                        Ok(data)
                    },
                )?;
            }
        }
    }
    for pivot in &sheet.pivot_tables {
        page.check_time()?;
        let anchor = pivot.location.as_ref().and_then(|location| location.range);
        if anchor_selected(anchor, requested, visibility) {
            page.add("pivot_table", sheet_source(workbook, sheet, anchor), pivot)?;
        }
    }
    for (table_index, pivot) in sheet.binary_pivot_tables.iter().enumerate() {
        page.check_time()?;
        if !anchor_selected(Some(pivot.body), requested, visibility) {
            continue;
        }
        let source = sheet_source(workbook, sheet, Some(pivot.body));
        page.add_lazy("binary_pivot_table", source, || {
            let mut data = project_fields(
                pivot,
                &["fields", "other_records", "layout_lines", "record_metadata"],
            )?;
            data["table_index"] = json!(table_index);
            data["field_count"] = json!(pivot.fields.len());
            data["other_record_count"] = json!(pivot.other_records.len());
            data["layout_line_count"] = json!(pivot.layout_lines.len());
            data["record_metadata_count"] = json!(pivot.record_metadata.len());
            Ok(data)
        })?;
        for field in &pivot.fields {
            page.add_lazy("binary_pivot_table_field", source, || {
                let mut data = project_fields(field, &["items"])?;
                data["table_index"] = json!(table_index);
                data["item_count"] = json!(field.items.len());
                Ok(data)
            })?;
            for (item_index, item) in field.items.iter().enumerate() {
                page.add_lazy("binary_pivot_table_item", source, || {
                    Ok(
                        json!({ "table_index": table_index, "field_index": field.index,
                        "item_index": item_index, "item": item }),
                    )
                })?;
            }
        }
        for (record_index, record) in pivot.other_records.iter().enumerate() {
            page.add_lazy("binary_pivot_table_record", source, || {
                Ok(json!({ "table_index": table_index, "record_index": record_index, "record": record }))
            })?;
        }
        for (line_index, line) in pivot.layout_lines.iter().enumerate() {
            page.add_lazy("binary_pivot_table_line", source, || {
                Ok(json!({ "table_index": table_index, "line_index": line_index, "line": line }))
            })?;
        }
        for (metadata_index, metadata) in pivot.record_metadata.iter().enumerate() {
            page.add_lazy("binary_pivot_table_record_metadata", source, || {
                Ok(json!({ "table_index": table_index, "metadata_index": metadata_index, "metadata": metadata }))
            })?;
        }
    }
    add_rule_extensions(page, sheet, requested, visibility)?;
    add_extended_sheet_metadata(page, sheet, requested, visibility)?;
    // Physical ID references stay unanchored; derived associations are separate.
    for (record_index, record) in sheet.native_table_records.iter().enumerate() {
        page.add_lazy(
            "native_table_record",
            sheet_source(workbook, sheet, None),
            || {
                let mut data = serde_json::to_value(record).map_err(serialization_error)?;
                data["record_index"] = json!(record_index);
                Ok(data)
            },
        )?;
    }
    add_xml_bindings(page, sheet, requested, visibility)?;
    let filter = sheet.binary_worksheet_auto_filter.as_ref();
    let disjoint_filter = filter
        .filter(|filter| requested.is_some_and(|requested| !filter.range.intersects(requested)));
    for (record_index, record) in sheet.binary_auto_filter_records.iter().enumerate() {
        page.check_time()?;
        if disjoint_filter.is_some_and(|filter| {
            record_index == filter.info_record_index
                || filter
                    .criteria
                    .binary_search_by_key(&record_index, |criterion| criterion.record_index)
                    .is_ok()
        }) {
            continue;
        }
        page.add_lazy(
            "binary_auto_filter_record",
            sheet_source(workbook, sheet, None),
            || {
                let mut data = serde_json::to_value(record).map_err(serialization_error)?;
                data["record_index"] = json!(record_index);
                Ok(data)
            },
        )?;
    }
    if let Some(filter) = filter
        && anchor_selected(Some(filter.range), requested, visibility)
    {
        page.add(
            "binary_worksheet_auto_filter",
            sheet_source(workbook, sheet, Some(filter.range)),
            filter,
        )?;
    }
    for (association_index, association) in sheet.native_table_associations.iter().enumerate() {
        if requested.is_some_and(|requested| {
            association
                .range
                .is_some_and(|range| !range.intersects(requested))
        }) {
            continue;
        }
        page.add_lazy(
            "native_table_association",
            sheet_source(workbook, sheet, association.range),
            || {
                let mut data = serde_json::to_value(association).map_err(serialization_error)?;
                data["association_index"] = json!(association_index);
                Ok(data)
            },
        )?;
    }
    Ok(())
}

fn add_xml_bindings(
    page: &mut Page<'_>,
    sheet: &Sheet,
    requested: Option<CellRange>,
    visibility: &VisibilityIndex,
) -> Result<(), QueryError> {
    let workbook = page.workbook;
    for (binding_index, binding) in sheet.xml_cell_bindings.iter().enumerate() {
        page.check_time()?;
        if !anchor_selected(binding.range, requested, visibility) {
            continue;
        }
        let source = sheet_source(workbook, sheet, binding.range);
        page.add_lazy("xml_cell_binding", source, || {
            let mut data = project_fields(binding, &["mapping", "properties"])?;
            data["binding_index"] = json!(binding_index);
            data["property_count"] = json!(binding.properties.len());
            data["mapping"] = match &binding.mapping {
                Some(mapping) => {
                    let mut summary = project_fields(mapping, &["properties"])?;
                    summary["property_count"] = json!(mapping.properties.len());
                    summary
                }
                None => Value::Null,
            };
            Ok(data)
        })?;
        add_element_trees(
            page,
            "xml_binding_element",
            source,
            &json!({ "binding_index": binding_index, "source_part": binding.source_part, "section": "cell" }),
            &binding.properties,
        )?;
        if let Some(mapping) = &binding.mapping {
            add_element_trees(
                page,
                "xml_binding_element",
                source,
                &json!({ "binding_index": binding_index, "source_part": binding.source_part, "section": "cell_mapping" }),
                &mapping.properties,
            )?;
        }
    }
    for (binding_index, binding) in sheet.xml_table_bindings.iter().enumerate() {
        page.check_time()?;
        if !anchor_selected(binding.table_range, requested, visibility) {
            continue;
        }
        let source = sheet_source(workbook, sheet, binding.table_range);
        page.add_lazy("xml_table_binding", source, || {
            let mut data = project_fields(binding, &["mapping", "properties"])?;
            data["binding_index"] = json!(binding_index);
            data["property_count"] = json!(binding.properties.len());
            let mut mapping = project_fields(&binding.mapping, &["properties"])?;
            mapping["property_count"] = json!(binding.mapping.properties.len());
            data["mapping"] = mapping;
            Ok(data)
        })?;
        add_element_trees(
            page,
            "xml_binding_element",
            source,
            &json!({ "binding_index": binding_index, "source_part": binding.source_part, "section": "table_column" }),
            &binding.properties,
        )?;
        add_element_trees(
            page,
            "xml_binding_element",
            source,
            &json!({ "binding_index": binding_index, "source_part": binding.source_part, "section": "table_mapping" }),
            &binding.mapping.properties,
        )?;
    }
    Ok(())
}

fn add_extended_sheet_metadata(
    page: &mut Page<'_>,
    sheet: &Sheet,
    requested: Option<CellRange>,
    visibility: &VisibilityIndex,
) -> Result<(), QueryError> {
    let workbook = page.workbook;
    for (index, comment) in sheet.threaded_comments.iter().enumerate() {
        page.check_time()?;
        if !anchor_selected(comment.range, requested, visibility) {
            continue;
        }
        let source = sheet_source(workbook, sheet, comment.range);
        page.add_lazy("threaded_comment", source, || {
            let mut data = project_fields(comment, &["mentions", "properties"])?;
            data["comment_index"] = json!(index);
            data["mention_count"] = json!(comment.mentions.len());
            data["property_count"] = json!(comment.properties.len());
            Ok(data)
        })?;
        for (mention_index, mention) in comment.mentions.iter().enumerate() {
            page.add_lazy("threaded_comment_mention", source, || {
                Ok(json!({ "comment_index": index, "mention_index": mention_index, "mention": mention }))
            })?;
        }
        add_element_trees(
            page,
            "threaded_comment_element",
            source,
            &json!({ "comment_index": index }),
            &comment.properties,
        )?;
    }
    Ok(())
}

fn add_rule_extensions(
    page: &mut Page<'_>,
    sheet: &Sheet,
    requested: Option<CellRange>,
    visibility: &VisibilityIndex,
) -> Result<(), QueryError> {
    let workbook = page.workbook;
    for (index, extension) in sheet.data_validation_extensions.iter().enumerate() {
        page.check_time()?;
        let validations = &extension.validations;
        if !validations.rules.is_empty()
            && !validations
                .rules
                .iter()
                .any(|rule| rule_ranges_selected(&rule.references, requested, visibility))
        {
            continue;
        }
        let source = sheet_source(workbook, sheet, None);
        page.add_lazy("data_validations_extension", source, || {
            let mut data = project_fields(extension, &["validations", "rule_metadata"])?;
            data["extension_index"] = json!(index);
            data["validations"] = project_fields(validations, &["rules", "other_elements"])?;
            data["rule_count"] = json!(validations.rules.len());
            data["rule_metadata_count"] = json!(extension.rule_metadata.len());
            data["other_element_count"] = json!(validations.other_elements.len());
            Ok(data)
        })?;
        add_element_trees(
            page,
            "data_validation_extension_element",
            source,
            &json!({ "extension_index": index, "section": "validations_other_elements" }),
            &validations.other_elements,
        )?;
        for (rule_index, rule) in validations.rules.iter().enumerate() {
            page.check_time()?;
            if !rule_ranges_selected(&rule.references, requested, visibility) {
                continue;
            }
            let source = rule_source(workbook, sheet, &rule.references);
            page.add_lazy("data_validation_extension_rule", source, || {
                let mut data = project_fields(rule, &["other_elements"])?;
                data["extension_index"] = json!(index);
                data["rule_index"] = json!(rule_index);
                data["other_element_count"] = json!(rule.other_elements.len());
                Ok(data)
            })?;
            if let Some(metadata) = extension.rule_metadata.get(rule_index) {
                page.add_lazy("data_validation_extension_metadata", source, || {
                    Ok(json!({ "extension_index": index, "rule_index": rule_index, "metadata": metadata }))
                })?;
            }
            add_element_trees(
                page,
                "data_validation_extension_element",
                source,
                &json!({ "extension_index": index, "rule_index": rule_index, "section": "rule_other_elements" }),
                &rule.other_elements,
            )?;
        }
        // A deserialized evidence model can contain unmatched metadata. Keep
        // it recoverable without assigning the range of a nonexistent rule.
        for (rule_index, metadata) in extension
            .rule_metadata
            .iter()
            .enumerate()
            .skip(validations.rules.len())
        {
            page.add_lazy("data_validation_extension_metadata", sheet_source(workbook, sheet, None), || {
                Ok(json!({ "extension_index": index, "rule_index": rule_index, "metadata": metadata }))
            })?;
        }
    }
    Ok(())
}

pub(super) fn add_sheet_metadata(
    page: &mut Page<'_>,
    sheet: &Sheet,
    range: Option<CellRange>,
    visibility: &VisibilityIndex,
    omitted_cells: u64,
) -> Result<(), QueryError> {
    let workbook = page.workbook;
    page.add_lazy(
        "sheet",
        sheet_source(workbook, sheet, range.or(sheet.observed_bounds)),
        || {
            let mut summary = sheet_summary(sheet, sheet.cells.len() as u64 + omitted_cells);
            if let Some(range) = range {
                summary["requested_range"] = json!(range);
                summary["absent_records"] =
                    json!("not_materialized; only explicit stored cells are returned");
            }
            Ok(summary)
        },
    )?;
    for merge in &sheet.merges {
        if range.is_none_or(|range| merge.range.intersects(range)) {
            page.add(
                "merge",
                sheet_source(workbook, sheet, Some(merge.range)),
                merge,
            )?;
        }
    }
    // Visibility definitions remain inspectable even when the cell policy excludes hidden content.
    for row in &sheet.rows {
        if range.is_none_or(|range| range.start().row() <= row.row && row.row <= range.end().row())
        {
            page.add(
                "row",
                sheet_source(workbook, sheet, Some(row_range(row.row)?)),
                row,
            )?;
        }
    }
    for column in &sheet.columns {
        if range.is_none_or(|range| {
            range.start().column() <= column.last && column.first <= range.end().column()
        }) {
            page.add(
                "column",
                sheet_source(
                    workbook,
                    sheet,
                    Some(column_range(column.first, column.last)?),
                ),
                column,
            )?;
        }
    }
    for hyperlink in &sheet.hyperlinks {
        if anchor_selected(Some(hyperlink.range), range, visibility) {
            page.add(
                "hyperlink",
                sheet_source(workbook, sheet, Some(hyperlink.range)),
                hyperlink,
            )?;
        }
    }
    for comment in &sheet.unattached_comments {
        if range.is_none_or(|range| range.contains(comment.address))
            && visibility.address_visible(comment.address)
        {
            page.add(
                "unattached_comment",
                sheet_source(workbook, sheet, Some(CellRange::single(comment.address))),
                comment,
            )?;
        }
    }
    add_sheet_features(page, sheet, range, visibility)?;
    for diagnostic in &sheet.diagnostics {
        let source = diagnostic.source.as_ref().map_or_else(
            || sheet_source(workbook, sheet, range.or(sheet.observed_bounds)),
            QueryCitation::from,
        );
        page.add("diagnostic", source, diagnostic)?;
    }
    Ok(())
}
