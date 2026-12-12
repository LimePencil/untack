use super::*;
use crate::model::{DateSystem, DetectedFormat, FileHash, Workbook};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const CONTENT_SCOPE: &str = "agent_context_v2";
const DERIVED_FORMULAS: &str = "cell8_repeated_formula_evidence_v28";
const METADATA_ORDER: &str = "features_v69";
const CELL8_IFERROR: &[u8] = b"cell8_iferror_v3\0";
const CELL8_REPEATED_SHEET_SPANS: &[u8] = b"cell8_repeated_sheet_spans_v1\0";
const BINARY_SHEET_SPANS: &[u8] = b"binary_sheet_spans_v1\0";
const BINARY_IFERROR: &[u8] = b"binary_iferror_v1\0";
const BINARY_WORKSHEET_AUTO_FILTER: &[u8] = b"binary_worksheet_auto_filter_v1\0";
const OOXML_DEFINED_NAME_XSTRING: &[u8] = b"ooxml_defined_name_xstring_v1\0";
const OOXML_FORMULA_XSTRING: &[u8] = b"ooxml_formula_xstring_v1\0";
pub(crate) const OOXML_SHEET_NAME_XSTRING: &[u8] = b"ooxml_sheet_name_xstring_v1\0";
const OOXML_UNSIGNED_ZERO: &[u8] = b"ooxml_unsigned_zero_v2\0";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    version: u8,
    file_hash: FileHash,
    request_hash: String,
    next_index: u64,
}

pub(super) fn workbook_request_hash<T: Serialize>(
    operation: &str,
    request: &T,
    selector: Option<SheetSelector<'_>>,
    workbook: &Workbook,
) -> Result<String, QueryError> {
    let request = serde_json::to_value(request).map_err(serialization_error)?;
    let filter_metadata =
        operation == "inspect" || operation == "read" && request["cells_only"] != true;
    let mut hash = request_value_hash(operation, request, selector)?;
    if let Some(revision) = crate::extract::delimited_cursor_revision(workbook.format) {
        hash = bind_revision(&hash, revision);
    }
    if matches!(operation, "inspect" | "read") {
        if let Some(revision) = crate::legacy::drawing_cursor_revision(workbook.format) {
            hash = bind_revision(&hash, revision);
        }
        if workbook.date_system == DateSystem::Gregorian1900 {
            hash = bind_revision(&hash, b"gregorian1900\0");
        }
        if workbook.format == DetectedFormat::OoxmlSpreadsheet {
            hash = bind_revision(&hash, OOXML_UNSIGNED_ZERO);
            hash = bind_revision(&hash, OOXML_DEFINED_NAME_XSTRING);
        }
        // Picture items extend the metadata sequence only for these workbooks.
        if workbook.sheets.iter().any(|sheet| !sheet.images.is_empty()) {
            hash = bind_revision(&hash, b"images_v1\0");
        }
    }
    if filter_metadata
        && workbook
            .sheets
            .iter()
            .any(|sheet| sheet.binary_worksheet_auto_filter.is_some())
    {
        hash = bind_revision(&hash, BINARY_WORKSHEET_AUTO_FILTER);
    }
    match workbook.format {
        DetectedFormat::HanCell2010Binary => hash = bind_revision(&hash, CELL8_IFERROR),
        DetectedFormat::Biff8Spreadsheet => hash = bind_revision(&hash, BINARY_IFERROR),
        DetectedFormat::OoxmlSpreadsheet => hash = bind_revision(&hash, OOXML_FORMULA_XSTRING),
        _ => {}
    }
    if matches!(
        workbook.format,
        DetectedFormat::HanCell2010Binary | DetectedFormat::Biff8Spreadsheet
    ) {
        hash = bind_revision(&hash, BINARY_SHEET_SPANS);
    }
    if workbook.format == DetectedFormat::HanCell2010Binary {
        hash = bind_revision(&hash, CELL8_REPEATED_SHEET_SPANS);
    }
    if workbook.sheets.iter().any(|sheet| sheet.name_raw.is_some()) {
        hash = bind_revision(&hash, OOXML_SHEET_NAME_XSTRING);
    }
    Ok(hash)
}

pub(super) fn bind_revision(hash: &str, revision: &[u8]) -> String {
    let digest = Sha256::new()
        .chain_update(revision)
        .chain_update(hash.as_bytes());
    hex::encode(digest.finalize())
}

#[cfg(test)]
fn request_hash<T: Serialize>(
    operation: &str,
    request: &T,
    selector: Option<SheetSelector<'_>>,
) -> Result<String, QueryError> {
    request_value_hash(
        operation,
        serde_json::to_value(request).map_err(serialization_error)?,
        selector,
    )
}

fn request_value_hash(
    operation: &str,
    mut value: Value,
    selector: Option<SheetSelector<'_>>,
) -> Result<String, QueryError> {
    if let Some(options) = value.get_mut("options").and_then(Value::as_object_mut) {
        options.remove("continuation");
    }
    let mut binding = json!({ "operation": operation, "request": value });
    if matches!(selector, Some(SheetSelector::Id(_))) {
        // Legacy selectors retain their original cursor binding.
        binding["sheet_selection"] = json!("id");
    }
    if matches!(operation, "inspect" | "read") {
        // Feature metadata changes item sequences and bounded projections.
        // Older cursors must not silently resume with different evidence.
        binding["metadata_order"] = json!(METADATA_ORDER);
        // Added pivot text changes bounded metadata projections.
        binding["pivot_text"] = json!("cache_field_xstring_v1");
    }
    // Compressed native rows add stored cells; v2 keeps copied formula membership
    // as source evidence, changing bounded cell projections in all operations.
    binding["stored_cells"] = json!("native_row_repetition_v2");
    if operation == "read" {
        // Reject cursors issued before cells preceded metadata: their indices
        // refer to a different sequence and would silently skip/repeat evidence.
        binding["item_order"] = json!("cells_first_v1");
        if value["options"]["include_hidden"] == false && value["cells_only"] != true {
            binding["hyperlink_visibility"] = json!("requested_intersection_v1");
        }
    }
    // New reconstructed formulas can add find matches and change bounded cell
    // projections, even though their saved values and coordinates are unchanged.
    binding["derived_formulas"] = json!(DERIVED_FORMULAS);
    // Content-scope changes invalidate all bounded projections and item ordering.
    binding["content_scope"] = json!(CONTENT_SCOPE);
    let bytes = serde_json::to_vec(&binding).map_err(serialization_error)?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

pub(super) fn decode_cursor(
    options: &QueryOptions,
    workbook: &Workbook,
    request_hash: &str,
) -> Result<u64, QueryError> {
    decode_file_cursor(
        options.continuation.as_deref(),
        &workbook.source.sha256,
        request_hash,
    )
}

pub(super) fn decode_file_cursor(
    token: Option<&str>,
    file_hash: &FileHash,
    request_hash: &str,
) -> Result<u64, QueryError> {
    let Some(cursor) = decode_cursor_input(token, file_hash)? else {
        return Ok(0);
    };
    if cursor.request_hash != request_hash {
        return Err(QueryError::new(
            "changed_request",
            "continuation belongs to a different operation or request; preserve every option",
        ));
    }
    usize::try_from(cursor.next_index).map_err(|_| {
        QueryError::new(
            "invalid_continuation",
            "continuation index exceeds this platform's index range",
        )
    })?;
    Ok(cursor.next_index)
}

pub(super) fn validate_continuation_input(
    options: &QueryOptions,
    workbook: &Workbook,
) -> Result<(), QueryError> {
    decode_cursor_input(options.continuation.as_deref(), &workbook.source.sha256).map(|_| ())
}

fn decode_cursor_input(
    token: Option<&str>,
    file_hash: &FileHash,
) -> Result<Option<Cursor>, QueryError> {
    let Some(token) = token else {
        return Ok(None);
    };
    if token.len() > 4096 {
        return Err(QueryError::new(
            "invalid_continuation",
            "continuation is too long",
        ));
    }
    let bytes = hex::decode(token).map_err(|_| {
        QueryError::new("invalid_continuation", "continuation is not a valid token")
    })?;
    let cursor: Cursor = serde_json::from_slice(&bytes).map_err(|_| {
        QueryError::new("invalid_continuation", "continuation is not a valid token")
    })?;
    if cursor.version != 1 {
        return Err(QueryError::new(
            "invalid_continuation",
            "unsupported continuation version",
        ));
    }
    if &cursor.file_hash != file_hash {
        return Err(QueryError::new(
            "changed_input",
            "input SHA256 changed; restart the request without continuation",
        ));
    }
    Ok(Some(cursor))
}

pub(super) fn encode_cursor(
    workbook: &Workbook,
    request_hash: &str,
    next_index: u64,
) -> Result<String, QueryError> {
    encode_file_cursor(&workbook.source.sha256, request_hash, next_index)
}

pub(super) fn encode_file_cursor(
    file_hash: &FileHash,
    request_hash: &str,
    next_index: u64,
) -> Result<String, QueryError> {
    let cursor = Cursor {
        version: 1,
        file_hash: file_hash.clone(),
        request_hash: request_hash.into(),
        next_index,
    };
    Ok(hex::encode(
        serde_json::to_vec(&cursor).map_err(serialization_error)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_drawing_revision(operation: &str, hash: String, format: DetectedFormat) -> String {
        if matches!(operation, "inspect" | "read")
            && let Some(revision) = crate::legacy::drawing_cursor_revision(format)
        {
            return bind_revision(&hash, revision);
        }
        hash
    }

    #[test]
    fn old_read_cursors_require_restart_only_for_visible_metadata_reads() {
        let limits = crate::limits::Limits::default();
        let workbook = crate::extract::extract_bytes(
            include_bytes!("../../../../fixtures/synthetic/agent-report.cell").to_vec(),
            &limits,
        )
        .unwrap();
        for (include_hidden, cells_only) in [(false, false), (true, false), (false, true)] {
            let mut request = ReadRequest {
                cells_only,
                options: QueryOptions {
                    include_hidden,
                    page_size: 1,
                    ..Default::default()
                },
                sheet: "sheet:1".into(),
                range: "A1:D10".parse().unwrap(),
            };
            let mut value = serde_json::to_value(&request).unwrap();
            value["options"]
                .as_object_mut()
                .unwrap()
                .remove("continuation");
            let old_binding = json!({
                "operation": "read",
                "request": value,
                "content_scope": CONTENT_SCOPE,
                "derived_formulas": DERIVED_FORMULAS,
                "item_order": "cells_first_v1",
                "metadata_order": METADATA_ORDER,
                "pivot_text": "cache_field_xstring_v1",
                "stored_cells": "native_row_repetition_v2"
            });
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&old_binding).unwrap()));
            let old_hash = bind_revision(&old_hash, OOXML_UNSIGNED_ZERO);
            let old_hash = bind_revision(&old_hash, OOXML_DEFINED_NAME_XSTRING);
            let old_hash = bind_revision(&old_hash, OOXML_FORMULA_XSTRING);
            request.options.continuation = Some(encode_cursor(&workbook, &old_hash, 1).unwrap());

            let response = read(&workbook, &request, &limits);
            if !include_hidden && !cells_only {
                assert_eq!(response.unwrap_err().code, "changed_request");
            } else {
                assert_eq!(response.unwrap().start_index, 1);
            }
        }
    }

    #[test]
    fn binary_iferror_invalidates_only_cell8_and_biff8_query_cursors() {
        let request = json!({"options": {}});
        let mut workbook = crate::extract::extract_bytes(
            include_bytes!("../../../../fixtures/synthetic/agent-report.cell").to_vec(),
            &crate::limits::Limits::default(),
        )
        .unwrap();
        for format in [
            DetectedFormat::HanCell2010Binary,
            DetectedFormat::Biff8Spreadsheet,
            DetectedFormat::BiffSpreadsheet,
            DetectedFormat::OoxmlSpreadsheet,
        ] {
            workbook.format = format;
            for operation in ["inspect", "read", "find"] {
                let request_hash = request_hash(operation, &request, None).unwrap();
                let request_hash = with_drawing_revision(operation, request_hash, format);
                let old_hash = match format {
                    DetectedFormat::HanCell2010Binary => {
                        let hash = bind_revision(&request_hash, BINARY_SHEET_SPANS);
                        bind_revision(&hash, CELL8_REPEATED_SHEET_SPANS)
                    }
                    DetectedFormat::Biff8Spreadsheet => {
                        bind_revision(&request_hash, BINARY_SHEET_SPANS)
                    }
                    DetectedFormat::OoxmlSpreadsheet => {
                        let mut hash = request_hash;
                        if operation != "find" {
                            hash = bind_revision(&hash, OOXML_UNSIGNED_ZERO);
                            hash = bind_revision(&hash, OOXML_DEFINED_NAME_XSTRING);
                        }
                        bind_revision(&hash, OOXML_FORMULA_XSTRING)
                    }
                    _ => request_hash,
                };
                let options = QueryOptions {
                    continuation: Some(encode_cursor(&workbook, &old_hash, 1).unwrap()),
                    ..QueryOptions::default()
                };
                let current = workbook_request_hash(operation, &request, None, &workbook).unwrap();
                let resumed = decode_cursor(&options, &workbook, &current);
                if matches!(
                    format,
                    DetectedFormat::HanCell2010Binary | DetectedFormat::Biff8Spreadsheet
                ) {
                    assert_eq!(resumed.unwrap_err().code, "changed_request");
                } else {
                    assert_eq!(resumed.unwrap(), 1);
                }
            }
        }
    }

    #[test]
    fn repeated_iferror_restarts_only_cell8_binary_query_cursors() {
        let request = json!({"options": {}});
        let mut workbook = crate::extract::extract_bytes(
            include_bytes!("../../../../fixtures/legacy/biff8.nxl").to_vec(),
            &crate::limits::Limits::default(),
        )
        .unwrap();
        for format in [
            DetectedFormat::HanCell2010Binary,
            DetectedFormat::Biff8Spreadsheet,
        ] {
            workbook.format = format;
            for operation in ["inspect", "read", "find"] {
                let previous = request_hash(operation, &request, None).unwrap();
                let previous = with_drawing_revision(operation, previous, format);
                let revisions: &[&[u8]] = if format == DetectedFormat::HanCell2010Binary {
                    &[BINARY_IFERROR, b"cell8_iferror_v2\0"]
                } else {
                    &[BINARY_IFERROR]
                };
                let current = workbook_request_hash(operation, &request, None, &workbook).unwrap();
                for revision in revisions {
                    let stale_hash = bind_revision(&previous, revision);
                    let mut stale_hash = bind_revision(&stale_hash, BINARY_SHEET_SPANS);
                    if format == DetectedFormat::HanCell2010Binary {
                        stale_hash = bind_revision(&stale_hash, CELL8_REPEATED_SHEET_SPANS);
                    }
                    let options = QueryOptions {
                        continuation: Some(encode_cursor(&workbook, &stale_hash, 1).unwrap()),
                        ..QueryOptions::default()
                    };
                    let resumed = decode_cursor(&options, &workbook, &current);
                    if format == DetectedFormat::HanCell2010Binary {
                        assert_eq!(resumed.unwrap_err().code, "changed_request");
                    } else {
                        assert_eq!(resumed.unwrap(), 1);
                    }
                }
            }
        }
    }

    #[test]
    fn saved_sheet_spans_restart_only_cell8_and_biff8_cursors() {
        let request = json!({"options": {}});
        let mut workbook = crate::extract::extract_bytes(
            include_bytes!("../../../../fixtures/synthetic/agent-report.cell").to_vec(),
            &crate::limits::Limits::default(),
        )
        .unwrap();
        for format in [
            DetectedFormat::HanCell2010Binary,
            DetectedFormat::Biff8Spreadsheet,
            DetectedFormat::BiffSpreadsheet,
            DetectedFormat::OoxmlSpreadsheet,
        ] {
            workbook.format = format;
            for operation in ["inspect", "read", "find"] {
                let previous = request_hash(operation, &request, None).unwrap();
                let previous = with_drawing_revision(operation, previous, format);
                let previous = match format {
                    DetectedFormat::HanCell2010Binary => {
                        let hash = bind_revision(&previous, CELL8_IFERROR);
                        bind_revision(&hash, CELL8_REPEATED_SHEET_SPANS)
                    }
                    DetectedFormat::Biff8Spreadsheet => bind_revision(&previous, BINARY_IFERROR),
                    DetectedFormat::OoxmlSpreadsheet => {
                        let mut hash = previous;
                        if operation != "find" {
                            hash = bind_revision(&hash, OOXML_UNSIGNED_ZERO);
                            hash = bind_revision(&hash, OOXML_DEFINED_NAME_XSTRING);
                        }
                        bind_revision(&hash, OOXML_FORMULA_XSTRING)
                    }
                    _ => previous,
                };
                let options = QueryOptions {
                    continuation: Some(encode_cursor(&workbook, &previous, 1).unwrap()),
                    ..QueryOptions::default()
                };
                let current = workbook_request_hash(operation, &request, None, &workbook).unwrap();
                let resumed = decode_cursor(&options, &workbook, &current);
                if matches!(
                    format,
                    DetectedFormat::HanCell2010Binary | DetectedFormat::Biff8Spreadsheet
                ) {
                    assert_eq!(resumed.unwrap_err().code, "changed_request");
                } else {
                    assert_eq!(resumed.unwrap(), 1);
                }
            }
        }
    }

    #[test]
    fn repeated_sheet_spans_restart_only_cell8_cursors() {
        let request = json!({"options": {}});
        let mut workbook = crate::extract::extract_bytes(
            include_bytes!("../../../../fixtures/legacy/biff8.nxl").to_vec(),
            &crate::limits::Limits::default(),
        )
        .unwrap();
        for format in [
            DetectedFormat::HanCell2010Binary,
            DetectedFormat::Biff8Spreadsheet,
        ] {
            workbook.format = format;
            for operation in ["inspect", "read", "find"] {
                let previous = request_hash(operation, &request, None).unwrap();
                let previous = with_drawing_revision(operation, previous, format);
                let formula_revision = if format == DetectedFormat::HanCell2010Binary {
                    CELL8_IFERROR
                } else {
                    BINARY_IFERROR
                };
                let previous = bind_revision(&previous, formula_revision);
                let previous = bind_revision(&previous, BINARY_SHEET_SPANS);
                let options = QueryOptions {
                    continuation: Some(encode_cursor(&workbook, &previous, 1).unwrap()),
                    ..QueryOptions::default()
                };
                let current = workbook_request_hash(operation, &request, None, &workbook).unwrap();
                let resumed = decode_cursor(&options, &workbook, &current);
                if format == DetectedFormat::HanCell2010Binary {
                    assert_eq!(resumed.unwrap_err().code, "changed_request");
                } else {
                    assert_eq!(resumed.unwrap(), 1);
                }
            }
        }
    }

    #[test]
    fn formula_xstring_invalidates_only_ooxml_query_cursors() {
        let request = json!({"options": {}});
        let mut workbook = crate::extract::extract_bytes(
            include_bytes!("../../../../fixtures/synthetic/agent-report.cell").to_vec(),
            &crate::limits::Limits::default(),
        )
        .unwrap();
        for format in [
            DetectedFormat::OoxmlSpreadsheet,
            DetectedFormat::BiffSpreadsheet,
        ] {
            workbook.format = format;
            for operation in ["inspect", "read", "find"] {
                let mut old_hash = request_hash(operation, &request, None).unwrap();
                if format == DetectedFormat::OoxmlSpreadsheet && operation != "find" {
                    old_hash = bind_revision(&old_hash, OOXML_UNSIGNED_ZERO);
                    old_hash = bind_revision(&old_hash, OOXML_DEFINED_NAME_XSTRING);
                }
                let options = QueryOptions {
                    continuation: Some(encode_cursor(&workbook, &old_hash, 1).unwrap()),
                    ..QueryOptions::default()
                };
                let current = workbook_request_hash(operation, &request, None, &workbook).unwrap();
                let resumed = decode_cursor(&options, &workbook, &current);
                if format == DetectedFormat::OoxmlSpreadsheet {
                    assert_eq!(resumed.unwrap_err().code, "changed_request");
                } else {
                    assert_eq!(resumed.unwrap(), 1);
                }
            }
        }
    }

    #[test]
    fn defined_name_xstring_only_invalidates_ooxml_metadata_query_cursors() {
        let request = json!({"options": {}});
        let workbook = crate::extract::extract_bytes(
            include_bytes!("../../../../fixtures/synthetic/agent-report.cell").to_vec(),
            &crate::limits::Limits::default(),
        )
        .unwrap();
        for operation in ["inspect", "read", "find"] {
            let mut old = request_hash(operation, &request, None).unwrap();
            if operation != "find" {
                old = bind_revision(&old, OOXML_UNSIGNED_ZERO);
            }
            let old = bind_revision(&old, OOXML_FORMULA_XSTRING);
            let options = QueryOptions {
                continuation: Some(encode_cursor(&workbook, &old, 1).unwrap()),
                ..QueryOptions::default()
            };
            let current = workbook_request_hash(operation, &request, None, &workbook).unwrap();
            let resumed = decode_cursor(&options, &workbook, &current);
            if operation == "find" {
                assert_eq!(resumed.unwrap(), 1);
            } else {
                assert_eq!(resumed.unwrap_err().code, "changed_request");
            }
        }
    }

    #[test]
    fn gregorian_calendar_binds_only_read_and_inspect_continuations() {
        let request = json!({"options": {}});
        let mut workbook = crate::extract::extract_bytes(
            include_bytes!("../../../../fixtures/synthetic/agent-report.cell").to_vec(),
            &crate::limits::Limits::default(),
        )
        .unwrap();
        for operation in ["inspect", "read", "find"] {
            workbook.date_system = DateSystem::Excel1900;
            let ordinary_hash =
                workbook_request_hash(operation, &request, None, &workbook).unwrap();
            let options = QueryOptions {
                continuation: Some(encode_cursor(&workbook, &ordinary_hash, 1).unwrap()),
                ..QueryOptions::default()
            };

            workbook.date_system = DateSystem::Gregorian1900;
            let gregorian_hash =
                workbook_request_hash(operation, &request, None, &workbook).unwrap();
            let resumed = decode_cursor(&options, &workbook, &gregorian_hash);
            if operation == "find" {
                assert_eq!(resumed.unwrap(), 1);
            } else {
                assert_eq!(resumed.unwrap_err().code, "changed_request");
            }
        }
    }

    #[test]
    fn pictures_invalidate_only_inspect_and_read_cursors_of_workbooks_with_pictures() {
        let request = json!({"options": {}});
        let mut workbook = crate::extract::extract_bytes(
            include_bytes!("../../../../fixtures/synthetic/agent-report.cell").to_vec(),
            &crate::limits::Limits::default(),
        )
        .unwrap();
        for operation in ["inspect", "read", "find"] {
            workbook.sheets[0].images.clear();
            let before = workbook_request_hash(operation, &request, None, &workbook).unwrap();
            let options = QueryOptions {
                continuation: Some(encode_cursor(&workbook, &before, 1).unwrap()),
                ..QueryOptions::default()
            };
            workbook.sheets[0].images.push(crate::model::SheetImage {
                id: "image1".into(),
                drawing_part: "xl/drawings/drawing1.xml".into(),
                ..Default::default()
            });
            let after = workbook_request_hash(operation, &request, None, &workbook).unwrap();
            let resumed = decode_cursor(&options, &workbook, &after);
            if operation == "find" {
                assert_eq!(resumed.unwrap(), 1);
            } else {
                assert_eq!(resumed.unwrap_err().code, "changed_request");
            }
        }
    }

    #[test]
    fn drawing_revisions_require_binary_metadata_queries_to_restart() {
        let request = json!({"options": {}});
        for bytes in [
            &include_bytes!("../../../../fixtures/hancell/drawings-native.cell")[..],
            &include_bytes!("../../../../fixtures/legacy/biff8.nxl")[..],
        ] {
            let mut workbook =
                crate::extract::extract_bytes(bytes.to_vec(), &crate::limits::Limits::default())
                    .unwrap();
            for sheet in &mut workbook.sheets {
                sheet.images.clear();
            }
            workbook.date_system = DateSystem::Excel1900;
            for operation in ["inspect", "read", "find"] {
                let before = request_hash(operation, &request, None).unwrap();
                let before = if workbook.format == DetectedFormat::HanCell2010Binary {
                    let hash = bind_revision(&before, CELL8_IFERROR);
                    let hash = bind_revision(&hash, BINARY_SHEET_SPANS);
                    bind_revision(&hash, CELL8_REPEATED_SHEET_SPANS)
                } else {
                    let hash = bind_revision(&before, BINARY_IFERROR);
                    bind_revision(&hash, BINARY_SHEET_SPANS)
                };
                let after = workbook_request_hash(operation, &request, None, &workbook).unwrap();
                let options = QueryOptions {
                    continuation: Some(encode_cursor(&workbook, &before, 1).unwrap()),
                    ..QueryOptions::default()
                };
                let resumed = decode_cursor(&options, &workbook, &after);
                if operation == "find" {
                    assert_eq!(resumed.unwrap(), 1);
                } else {
                    assert_eq!(resumed.unwrap_err().code, "changed_request");
                }
            }
        }
    }

    #[test]
    fn signed_zero_attributes_invalidate_only_ooxml_read_and_inspect_cursors() {
        let request = json!({"options": {}});
        let workbooks = [
            (
                &include_bytes!("../../../../fixtures/synthetic/agent-report.cell")[..],
                DetectedFormat::OoxmlSpreadsheet,
            ),
            (
                &include_bytes!("../../../../fixtures/legacy/biff8.nxl")[..],
                DetectedFormat::Biff8Spreadsheet,
            ),
        ];
        for (bytes, format) in workbooks {
            let workbook =
                crate::extract::extract_bytes(bytes.to_vec(), &crate::limits::Limits::default())
                    .unwrap();
            assert_eq!(workbook.format, format);
            for operation in ["inspect", "read", "find"] {
                let mut before = request_hash(operation, &request, None).unwrap();
                if format == DetectedFormat::Biff8Spreadsheet {
                    before = with_drawing_revision(operation, before, format);
                    before = bind_revision(&before, BINARY_IFERROR);
                    before = bind_revision(&before, BINARY_SHEET_SPANS);
                }
                let current = workbook_request_hash(operation, &request, None, &workbook).unwrap();
                let needs_restart =
                    format == DetectedFormat::OoxmlSpreadsheet && operation != "find";
                let before_metadata =
                    needs_restart.then(|| bind_revision(&before, b"ooxml_unsigned_zero_v1\0"));
                for mut before in [Some(before), before_metadata].into_iter().flatten() {
                    if format == DetectedFormat::OoxmlSpreadsheet {
                        if operation != "find" {
                            before = bind_revision(&before, OOXML_DEFINED_NAME_XSTRING);
                        }
                        before = bind_revision(&before, OOXML_FORMULA_XSTRING);
                    }
                    let options = QueryOptions {
                        continuation: Some(encode_cursor(&workbook, &before, 1).unwrap()),
                        ..QueryOptions::default()
                    };
                    let resumed = decode_cursor(&options, &workbook, &current);
                    if needs_restart {
                        assert_eq!(resumed.unwrap_err().code, "changed_request");
                    } else {
                        assert_eq!(resumed.unwrap(), 1);
                    }
                }
            }
        }
    }

    #[test]
    fn repeated_ordinary_formula_text_invalidates_every_query_cursor() {
        let request = json!({"options": {}});
        let workbook = crate::extract::extract_bytes(
            include_bytes!("../../../../fixtures/synthetic/agent-report.cell").to_vec(),
            &crate::limits::Limits::default(),
        )
        .unwrap();
        for (operation, prior_formulas) in
            ["inspect", "read", "find"]
                .into_iter()
                .flat_map(|operation| {
                    [
                        "older_virtual_paths_v1",
                        "cell8_repeated_ordinary_a1_v1",
                        "cell8_repeated_ordinary_a1_v2",
                        "cell8_repeated_ordinary_a1_v3",
                        "cell8_repeated_ordinary_a1_v4",
                        "cell8_repeated_ordinary_a1_v5",
                        "cell8_repeated_ordinary_a1_v6",
                        "cell8_repeated_ordinary_a1_v7",
                        "cell8_repeated_ordinary_a1_v8",
                        "cell8_repeated_ordinary_a1_v9",
                        "cell8_repeated_ordinary_a1_v10",
                        "cell8_repeated_ordinary_a1_v11",
                        "cell8_repeated_ordinary_a1_v12",
                        "cell8_repeated_ordinary_a1_v13",
                        "cell8_repeated_ordinary_a1_v14",
                        "cell8_repeated_ordinary_a1_v15",
                        "cell8_repeated_ordinary_a1_v16",
                        "cell8_repeated_ordinary_a1_v17",
                        "cell8_repeated_ordinary_a1_v18",
                        "cell8_repeated_ordinary_a1_v19",
                        "cell8_repeated_ordinary_a1_v20",
                        "cell8_repeated_ordinary_a1_v21",
                        "cell8_repeated_formula_evidence_v25",
                        "cell8_repeated_formula_evidence_v26",
                        "cell8_repeated_formula_evidence_v27",
                    ]
                    .map(|prior| (operation, prior))
                })
        {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": prior_formulas
            });
            if operation != "find" {
                before["metadata_order"] = json!(METADATA_ORDER);
                before["pivot_text"] = json!("cache_field_xstring_v1");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let token = Cursor {
                version: 1,
                file_hash: workbook.source.sha256.clone(),
                request_hash: hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap())),
                next_index: 1,
            };
            let options = QueryOptions {
                continuation: Some(hex::encode(serde_json::to_vec(&token).unwrap())),
                ..Default::default()
            };
            let current = request_hash(operation, &request, None).unwrap();
            assert_eq!(
                decode_cursor(&options, &workbook, &current)
                    .unwrap_err()
                    .code,
                "changed_request"
            );
            before["derived_formulas"] = json!(DERIVED_FORMULAS);
            assert_eq!(
                current,
                hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()))
            );
        }
    }

    #[test]
    fn prior_metadata_order_invalidates_inspect_and_read_cursors() {
        let request = json!({"options": {}});
        let workbook = crate::extract::extract_bytes(
            include_bytes!("../../../../fixtures/synthetic/agent-report.cell").to_vec(),
            &crate::limits::Limits::default(),
        )
        .unwrap();
        let binding_hash =
            |binding: &Value| hex::encode(Sha256::digest(serde_json::to_vec(binding).unwrap()));
        let options_for_binding = |binding: &Value| {
            let token = Cursor {
                version: 1,
                file_hash: workbook.source.sha256.clone(),
                request_hash: binding_hash(binding),
                next_index: 1,
            };
            QueryOptions {
                continuation: Some(hex::encode(serde_json::to_vec(&token).unwrap())),
                ..Default::default()
            }
        };

        for operation in ["inspect", "read", "find"] {
            let mut binding = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": DERIVED_FORMULAS
            });
            let current = request_hash(operation, &request, None).unwrap();
            if operation == "find" {
                let options = options_for_binding(&binding);
                assert_eq!(decode_cursor(&options, &workbook, &current).unwrap(), 1);
                continue;
            }
            binding["pivot_text"] = json!("cache_field_xstring_v1");
            if operation == "read" {
                binding["item_order"] = json!("cells_first_v1");
            }
            for version in (25..=36).chain(38..=68) {
                binding["metadata_order"] = json!(format!("features_v{version}"));
                let options = options_for_binding(&binding);
                assert_eq!(
                    decode_cursor(&options, &workbook, &current)
                        .unwrap_err()
                        .code,
                    "changed_request",
                    "{operation} cursor for features_v{version}"
                );
            }
            binding["metadata_order"] = json!(METADATA_ORDER);
            assert_eq!(current, binding_hash(&binding), "{operation} cursor");
        }
    }

    #[test]
    fn agent_content_scope_invalidates_all_query_cursors() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "font_evidence": "native_font_rgb_projection_v1",
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": DERIVED_FORMULAS
            });
            if operation != "find" {
                before["metadata_order"] = json!(METADATA_ORDER);
                before["pivot_text"] = json!("cache_field_xstring_v1");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            let workbook = crate::extract::extract_bytes(
                include_bytes!("../../../../fixtures/synthetic/agent-report.cell").to_vec(),
                &crate::limits::Limits::default(),
            )
            .unwrap();
            let token = Cursor {
                version: 1,
                file_hash: workbook.source.sha256.clone(),
                request_hash: old_hash,
                next_index: 1,
            };
            let options = QueryOptions {
                continuation: Some(hex::encode(serde_json::to_vec(&token).unwrap())),
                ..Default::default()
            };
            let current = request_hash(operation, &request, None).unwrap();
            assert_eq!(
                decode_cursor(&options, &workbook, &current)
                    .unwrap_err()
                    .code,
                "changed_request"
            );
        }
    }

    #[test]
    fn chart_fallback_scope_invalidates_all_query_cursors() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": "agent_context_v1",
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": DERIVED_FORMULAS
            });
            if operation != "find" {
                before["metadata_order"] = json!(METADATA_ORDER);
                before["pivot_text"] = json!("cache_field_xstring_v1");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            let workbook = crate::extract::extract_bytes(
                include_bytes!("../../../../fixtures/synthetic/agent-report.cell").to_vec(),
                &crate::limits::Limits::default(),
            )
            .unwrap();
            let token = Cursor {
                version: 1,
                file_hash: workbook.source.sha256.clone(),
                request_hash: old_hash,
                next_index: 1,
            };
            let options = QueryOptions {
                continuation: Some(hex::encode(serde_json::to_vec(&token).unwrap())),
                ..Default::default()
            };
            let current = request_hash(operation, &request, None).unwrap();
            assert_eq!(
                decode_cursor(&options, &workbook, &current)
                    .unwrap_err()
                    .code,
                "changed_request"
            );
        }
    }

    #[test]
    fn older_virtual_paths_invalidate_all_query_cursors() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": "older_name_definitions_v1"
            });
            if operation != "find" {
                before["metadata_order"] = json!("features_v21");
                before["pivot_text"] = json!("cache_field_xstring_v1");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            assert_ne!(request_hash(operation, &request, None).unwrap(), old_hash);
        }
    }

    #[test]
    fn older_name_definitions_invalidate_all_query_cursors() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": "biff34_sheet_context_v1"
            });
            if operation != "find" {
                before["metadata_order"] = json!("features_v21");
                before["pivot_text"] = json!("cache_field_xstring_v1");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            assert_ne!(request_hash(operation, &request, None).unwrap(), old_hash);
        }
    }

    #[test]
    fn older_chart_self_invalidate_metadata_cursors_but_not_find() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": DERIVED_FORMULAS
            });
            if operation != "find" {
                before["metadata_order"] = json!("features_v24");
                before["pivot_text"] = json!("cache_field_xstring_v1");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            assert_eq!(
                request_hash(operation, &request, None).unwrap() == old_hash,
                operation == "find"
            );
        }
    }

    #[test]
    fn older_refst_indices_invalidate_metadata_cursors_but_not_find() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": DERIVED_FORMULAS
            });
            if operation != "find" {
                before["metadata_order"] = json!("features_v23");
                before["pivot_text"] = json!("cache_field_xstring_v1");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            assert_eq!(
                request_hash(operation, &request, None).unwrap() == old_hash,
                operation == "find"
            );
        }
    }

    #[test]
    fn older_chart_names_invalidate_metadata_cursors_but_not_find() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": DERIVED_FORMULAS
            });
            if operation != "find" {
                before["metadata_order"] = json!("features_v22");
                before["pivot_text"] = json!("cache_field_xstring_v1");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            assert_eq!(
                request_hash(operation, &request, None).unwrap() == old_hash,
                operation == "find"
            );
        }
    }

    #[test]
    fn older_chart_identity_invalidates_metadata_cursors_but_not_find() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": DERIVED_FORMULAS
            });
            if operation != "find" {
                before["metadata_order"] = json!("features_v20");
                before["pivot_text"] = json!("cache_field_xstring_v1");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            assert_eq!(
                request_hash(operation, &request, None).unwrap() == old_hash,
                operation == "find"
            );
        }
    }

    #[test]
    fn biff34_sheet_context_invalidates_all_query_cursors() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": "biff2_sheet_context_v1"
            });
            if operation != "find" {
                before["metadata_order"] = json!("features_v19");
                before["pivot_text"] = json!("cache_field_xstring_v1");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            assert_ne!(request_hash(operation, &request, None).unwrap(), old_hash);
        }
    }

    #[test]
    fn repeated_formula_membership_invalidates_all_query_cursors() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v1",
                "derived_formulas": DERIVED_FORMULAS
            });
            if operation != "find" {
                before["metadata_order"] = json!("features_v19");
                before["pivot_text"] = json!("cache_field_xstring_v1");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            assert_ne!(request_hash(operation, &request, None).unwrap(), old_hash);
        }
    }

    #[test]
    fn recalculation_metadata_invalidates_inspect_and_read_but_not_find_cursors() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": DERIVED_FORMULAS
            });
            if operation != "find" {
                before["metadata_order"] = json!("features_v17");
                before["pivot_text"] = json!("cache_field_xstring_v1");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            assert_eq!(
                request_hash(operation, &request, None).unwrap() == old_hash,
                operation == "find"
            );
        }
    }

    #[test]
    fn pivot_text_projections_invalidate_metadata_cursors_but_not_find() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": DERIVED_FORMULAS
            });
            if operation != "find" {
                before["metadata_order"] = json!("features_v17");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            assert_eq!(
                request_hash(operation, &request, None).unwrap() == old_hash,
                operation == "find"
            );
        }
    }

    #[test]
    fn find_cursors_from_before_native_row_repetition_require_restart() {
        let request = serde_json::json!({"text": "x", "options": {}});
        let before = serde_json::json!({"operation": "find", "request": request});
        let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
        let current = request_hash("find", &request, None).unwrap();
        assert_ne!(current, old_hash);
    }

    #[test]
    fn metadata_cursors_from_before_native_row_repetition_require_restart() {
        let limits = crate::limits::Limits::default();
        let workbook = crate::extract::extract_bytes(
            include_bytes!("../../../../fixtures/synthetic/agent-report.cell").to_vec(),
            &limits,
        )
        .unwrap();
        let request = InspectRequest::default();
        let mut value = serde_json::to_value(&request).unwrap();
        value["options"]
            .as_object_mut()
            .unwrap()
            .remove("continuation");
        let old_binding = json!({
            "operation": "inspect", "request": value, "metadata_order": "features_v9"
        });
        let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&old_binding).unwrap()));
        let token = Cursor {
            version: 1,
            file_hash: workbook.source.sha256.clone(),
            request_hash: old_hash,
            next_index: 1,
        };
        let options = QueryOptions {
            continuation: Some(hex::encode(serde_json::to_vec(&token).unwrap())),
            ..Default::default()
        };
        let current = request_hash("inspect", &request, None).unwrap();
        assert_eq!(
            decode_cursor(&options, &workbook, &current)
                .unwrap_err()
                .code,
            "changed_request"
        );
    }

    #[test]
    fn native_totals_labels_change_only_inspect_and_read_cursor_bindings() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut old_binding = json!({
                "operation": operation,
                "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": DERIVED_FORMULAS
            });
            if operation != "find" {
                old_binding["metadata_order"] = json!("features_v15");
            }
            if operation == "read" {
                old_binding["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&old_binding).unwrap()));
            assert_eq!(
                request_hash(operation, &request, None).unwrap() == old_hash,
                operation == "find"
            );
        }
    }
    #[test]
    fn legacy_scope_diagnostics_change_every_query_cursor_binding() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": "external_missing_sheets_v1"
            });
            if operation != "find" {
                before["metadata_order"] = json!("features_v18");
                before["pivot_text"] = json!("cache_field_xstring_v1");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            assert_ne!(request_hash(operation, &request, None).unwrap(), old_hash);
        }
    }

    #[test]
    fn network_paths_change_every_query_cursor_binding() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": "reference_errors_v1"
            });
            if operation != "find" {
                before["metadata_order"] = json!("features_v17");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            assert_ne!(request_hash(operation, &request, None).unwrap(), old_hash);
        }
    }

    #[test]
    fn missing_external_sheets_change_every_query_cursor_binding() {
        let request = json!({"options": {}});
        for operation in ["inspect", "read", "find"] {
            let mut before = json!({
                "operation": operation, "request": request,
                "content_scope": CONTENT_SCOPE,
                "stored_cells": "native_row_repetition_v2",
                "derived_formulas": "shared_formulas_v1"
            });
            if operation != "find" {
                before["metadata_order"] = json!("features_v17");
            }
            if operation == "read" {
                before["item_order"] = json!("cells_first_v1");
            }
            let old_hash = hex::encode(Sha256::digest(serde_json::to_vec(&before).unwrap()));
            assert_ne!(request_hash(operation, &request, None).unwrap(), old_hash);
        }
    }
}
