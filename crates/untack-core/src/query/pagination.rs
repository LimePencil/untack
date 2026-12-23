use super::*;
use crate::{
    limits::{LimitError, Limits},
    model::Workbook,
};
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeSet, time::Instant};

pub(super) fn serialization_error(error: serde_json::Error) -> QueryError {
    QueryError::new("serialization_error", error.to_string())
}

/// Check query option limits and workbook identity before resolving an indirect selection.
/// The query itself still checks the continuation's request binding and position.
pub fn validate_query_input(
    workbook: &Workbook,
    options: &QueryOptions,
    limits: &Limits,
) -> Result<(), QueryError> {
    validate_input_options(workbook, options, limits)?;
    validate_continuation_input(options, workbook)
}

fn validate_input_options(
    workbook: &Workbook,
    options: &QueryOptions,
    limits: &Limits,
) -> Result<(), QueryError> {
    for (name, actual, maximum) in [
        ("page_size", options.page_size, limits.max_response_items),
        (
            "text_limit",
            options.text_limit,
            limits.max_content_chunk_chars,
        ),
        (
            "array_limit",
            options.array_limit,
            limits.max_response_items,
        ),
        (
            "object_limit",
            options.object_limit,
            limits.max_response_items,
        ),
        (
            "max_output_bytes",
            options.max_output_bytes,
            limits.max_output_bytes,
        ),
    ] {
        if actual == 0 || actual > maximum {
            return Err(QueryError::new(
                "invalid_limit",
                format!("{name} must be between 1 and {maximum}"),
            ));
        }
    }
    usize::try_from(options.text_offset).map_err(|_| {
        QueryError::new(
            "invalid_offset",
            "text_offset exceeds this platform's index range",
        )
    })?;
    usize::try_from(options.array_offset).map_err(|_| {
        QueryError::new(
            "invalid_offset",
            "array_offset exceeds this platform's index range",
        )
    })?;
    usize::try_from(options.object_offset).map_err(|_| {
        QueryError::new(
            "invalid_offset",
            "object_offset exceeds this platform's index range",
        )
    })?;
    if options.window_offsets.len() as u64 > limits.max_response_items {
        return Err(QueryError::new(
            "invalid_limit",
            "too many window offset overrides",
        ));
    }
    for (path, offset) in &options.window_offsets {
        let valid_path = (path.is_empty() || path.starts_with('/'))
            && path
                .split('~')
                .skip(1)
                .all(|token| matches!(token.as_bytes().first(), Some(b'0' | b'1')));
        if !valid_path {
            return Err(QueryError::new(
                "invalid_offset",
                "window offset path must be an RFC 6901 JSON pointer",
            ));
        }
        usize::try_from(*offset).map_err(|_| {
            QueryError::new(
                "invalid_offset",
                "window offset exceeds this platform's index range",
            )
        })?;
    }
    if options
        .expected_file_hash
        .as_ref()
        .is_some_and(|hash| hash != &workbook.source.sha256)
    {
        return Err(QueryError::new(
            "changed_input",
            "input SHA256 differs from expected_file_hash; restart against the new input",
        ));
    }
    Ok(())
}

fn pointer_component(text: &str) -> String {
    text.replace('~', "~0").replace('/', "~1")
}

#[derive(Default)]
struct ItemWindows {
    text: Vec<TextWindow>,
    arrays: Vec<ArrayWindow>,
    objects: Vec<ObjectWindow>,
}

fn window_fields(
    value: &mut Value,
    path: &str,
    original_path: &str,
    options: &QueryOptions,
    windows: &mut ItemWindows,
    preserve_anchor: bool,
) {
    match value {
        Value::String(text) => {
            let total = text.chars().count() as u64;
            if total > options.text_limit {
                let offset = options
                    .window_offsets
                    .get(original_path)
                    .copied()
                    .unwrap_or(options.text_offset)
                    .min(total);
                let part: String = text
                    .chars()
                    .skip(offset as usize)
                    .take(options.text_limit as usize)
                    .collect();
                let returned = part.chars().count() as u64;
                let end = offset + returned;
                *text = part;
                windows.text.push(TextWindow {
                    path: path.into(),
                    original_path: original_path.into(),
                    offset,
                    total_chars: total,
                    returned_chars: returned,
                    complete: offset == 0 && end == total,
                    next_offset: (end < total).then_some(end),
                });
            }
        }
        Value::Array(values) => {
            let total = values.len() as u64;
            let mut start = 0;
            if total > options.array_limit {
                let offset = options
                    .window_offsets
                    .get(original_path)
                    .copied()
                    .unwrap_or(options.array_offset)
                    .min(total);
                start = offset;
                let returned = options.array_limit.min(total - offset);
                // Truncate and drain in place rather than cloning unreturned records.
                values.truncate((offset + returned) as usize);
                values.drain(..offset as usize);
                let end = offset + returned;
                windows.arrays.push(ArrayWindow {
                    path: path.into(),
                    original_path: original_path.into(),
                    offset,
                    total_items: total,
                    returned_items: returned,
                    complete: offset == 0 && end == total,
                    next_offset: (end < total).then_some(end),
                });
            }
            for (index, child) in values.iter_mut().enumerate() {
                window_fields(
                    child,
                    &format!("{path}/{index}"),
                    &format!("{original_path}/{}", start + index as u64),
                    options,
                    windows,
                    false,
                );
            }
        }
        Value::Object(values) => {
            let in_attributes = original_path.split('/').any(|component| {
                component == "attributes"
                    || component.ends_with("_attributes")
                    || component == "namespace_bindings"
            });
            let is_reference = !in_attributes
                && values.contains_key("file_hash")
                && values.contains_key("sheet_id")
                && values.contains_key("range");
            // Fixed model objects preserve their shape. Potentially unbounded maps
            // (XML attributes and arbitrary derived JSON values) have entry windows.
            let window_object = in_attributes
                || original_path.ends_with("/fields")
                || original_path.ends_with("/value")
                || original_path.contains("/value/");
            let total = values.len() as u64;
            if window_object && !is_reference && total > options.object_limit {
                let offset = options
                    .window_offsets
                    .get(original_path)
                    .copied()
                    .unwrap_or(options.object_offset)
                    .min(total);
                let returned = options.object_limit.min(total - offset);
                let mut index = 0;
                values.retain(|_, _| {
                    let keep = offset <= index && index < offset + returned;
                    index += 1;
                    keep
                });
                let end = offset + returned;
                windows.objects.push(ObjectWindow {
                    path: path.into(),
                    original_path: original_path.into(),
                    offset,
                    total_entries: total,
                    returned_entries: returned,
                    complete: offset == 0 && end == total,
                    next_offset: (end < total).then_some(end),
                });
            }
            for (key, child) in values {
                // Source identities, including embedded context citations, stay exact.
                let unsupported_storage =
                    key == "storage_type" && original_path.ends_with("/value/value");
                let structural = !in_attributes
                    && !unsupported_storage
                    && ((preserve_anchor && key == "anchor")
                        || key.ends_with("_id")
                        || matches!(
                            key.as_str(),
                            "sha256"
                                | "id"
                                | "sheet_id"
                                | "file_hash"
                                | "address"
                                | "range"
                                | "requested_range"
                                | "declared_bounds"
                                | "observed_bounds"
                                | "type"
                                | "state"
                                | "storage_type"
                                | "kind"
                                | "format"
                                | "number_format_origin"
                                | "freshness"
                                | "status"
                                | "visibility"
                                | "matched_fields"
                                | "node_path"
                                | "source_part"
                                | "drawing_part"
                                | "stream"
                                | "relationship_id"
                                | "part"
                                | "body"
                                | "table_range"
                                | "metadata_part"
                                | "relationship_source_part"
                                | "section"
                                | "content_kind"
                                | "axis"
                        ));
                if !structural {
                    let component = pointer_component(key);
                    window_fields(
                        child,
                        &format!("{path}/{component}"),
                        &format!("{original_path}/{component}"),
                        options,
                        windows,
                        false,
                    );
                }
            }
        }
        _ => {}
    }
}

struct PageItem {
    item: QueryItem,
    encoded_bytes: u64,
}

pub(super) struct Page<'a> {
    pub(super) read_scope: Option<ReadScope>,
    pub(super) coverage_details_operation: &'static str,
    pub(super) workbook: &'a Workbook,
    operation: &'a str,
    pub(super) options: &'a QueryOptions,
    pub(super) item_kinds: Option<&'a BTreeSet<&'a str>>,
    pub(super) request_hash: String,
    pub(super) start: u64,
    pub(super) count: u64,
    items: Vec<PageItem>,
    item_bytes: u64,
    stopped: bool,
    started: Instant,
    max_processing_millis: u64,
}

impl<'a> Page<'a> {
    pub(super) fn new<T: Serialize>(
        workbook: &'a Workbook,
        operation: &'a str,
        options: &'a QueryOptions,
        request: &T,
        limits: &Limits,
        selector: Option<SheetSelector<'_>>,
        default_hidden_rows: bool,
    ) -> Result<Self, QueryError> {
        validate_input_options(workbook, options, limits)?;
        let mut request_hash = workbook_request_hash(operation, request, selector, workbook)?;
        if default_hidden_rows {
            request_hash = bind_revision(&request_hash, b"ooxml_default_hidden_rows_v1:");
        }
        let start = decode_cursor(options, workbook, &request_hash)?;
        if (options.text_offset != 0
            || options.array_offset != 0
            || options.object_offset != 0
            || options.window_offsets.values().any(|offset| *offset != 0))
            && options.expected_file_hash.is_none()
        {
            return Err(QueryError::new(
                "missing_expected_hash",
                "text/collection offset recovery requires --expected-file-hash from the original response",
            ));
        }
        Ok(Self {
            workbook,
            operation,
            options,
            item_kinds: None,
            request_hash,
            read_scope: None,
            coverage_details_operation: "inspect",
            start,
            count: 0,
            items: Vec::new(),
            item_bytes: 0,
            stopped: false,
            started: Instant::now(),
            max_processing_millis: limits.max_processing_millis,
        })
    }

    pub(super) fn check_time(&self) -> Result<(), QueryError> {
        check_time(self.started, self.max_processing_millis)
    }

    pub(super) fn includes_kind(&self, kind: &str) -> bool {
        self.item_kinds.is_none_or(|kinds| kinds.contains(kind))
    }

    pub(super) fn add<T: Serialize>(
        &mut self,
        kind: &str,
        source: QueryCitation<'_>,
        data: &T,
    ) -> Result<(), QueryError> {
        self.add_lazy(kind, source, || {
            serde_json::to_value(data).map_err(serialization_error)
        })
    }

    /// Advance over complete records whose items cannot be emitted on this page.
    pub(super) fn skip_unrequested_records(
        &mut self,
        records: usize,
        items_per_record: u64,
    ) -> Result<usize, QueryError> {
        // The caller's record width includes every kind in the record.
        if self.item_kinds.is_some() {
            return Ok(0);
        }
        let skipped = if self.stopped || self.items.len() as u64 >= self.options.page_size {
            records as u64
        } else {
            (records as u64).min(self.start.saturating_sub(self.count) / items_per_record)
        };
        if skipped != 0 {
            self.check_time()?;
            self.count = skipped
                .checked_mul(items_per_record)
                .and_then(|items| self.count.checked_add(items))
                .ok_or_else(|| QueryError::new("invalid_offset", "item count overflow"))?;
        }
        Ok(skipped as usize)
    }

    pub(super) fn add_lazy<F>(
        &mut self,
        kind: &str,
        source: QueryCitation<'_>,
        build: F,
    ) -> Result<(), QueryError>
    where
        F: FnOnce() -> Result<Value, QueryError>,
    {
        self.check_time()?;
        if !self.includes_kind(kind) {
            return Ok(());
        }
        let index = self.count;
        self.count = self
            .count
            .checked_add(1)
            .ok_or_else(|| QueryError::new("invalid_offset", "item count overflow"))?;
        if index < self.start || self.stopped || self.items.len() as u64 >= self.options.page_size {
            return Ok(());
        }
        let mut data = build()?;
        let mut windows = ItemWindows::default();
        window_fields(
            &mut data,
            "",
            "",
            self.options,
            &mut windows,
            matches!(kind, "annotation_match" | "chart"),
        );
        let item = QueryItem {
            kind: kind.into(),
            source: source.into_owned(),
            data,
            text_windows: windows.text,
            array_windows: windows.arrays,
            object_windows: windows.objects,
        };
        let encoded_bytes = serde_json::to_vec(&item)
            .map_err(serialization_error)?
            .len() as u64;
        if self
            .item_bytes
            .checked_add(encoded_bytes)
            .is_none_or(|n| n > self.options.max_output_bytes)
        {
            self.stopped = true;
            return Ok(());
        }
        self.item_bytes += encoded_bytes;
        self.items.push(PageItem {
            item,
            encoded_bytes,
        });
        Ok(())
    }

    pub(super) fn finish(mut self) -> Result<QueryResponse, QueryError> {
        self.check_time()?;
        if self.start > self.count || (self.start == self.count && self.start != 0) {
            return Err(QueryError::new(
                "invalid_continuation",
                "continuation index is outside this request's results",
            ));
        }
        let mut response = QueryResponse {
            read_scope: self.read_scope,
            schema_version: QUERY_SCHEMA_VERSION.into(),
            operation: self.operation.into(),
            file_hash: self.workbook.source.sha256.clone(),
            extraction_status: self.workbook.extraction_status.clone(),
            coverage: CoverageOverview::from_workbook(
                self.workbook,
                self.coverage_details_operation,
            ),
            include_hidden: self.options.include_hidden,
            response_status: ResponseStatus::Complete,
            total_items: self.count,
            start_index: self.start,
            items: Vec::new(),
            continuation: None,
        };
        loop {
            check_time(self.started, self.max_processing_millis)?;
            let next = self
                .start
                .checked_add(self.items.len() as u64)
                .ok_or_else(|| QueryError::new("invalid_offset", "continuation index overflow"))?;
            response.continuation = if next < self.count {
                Some(encode_cursor(self.workbook, &self.request_hash, next)?)
            } else {
                None
            };
            response.response_status = if response.continuation.is_some()
                || self.items.iter().any(|PageItem { item, .. }| {
                    item.text_windows.iter().any(|window| !window.complete)
                        || item.array_windows.iter().any(|window| !window.complete)
                        || item.object_windows.iter().any(|window| !window.complete)
                }) {
                ResponseStatus::Truncated
            } else {
                ResponseStatus::Complete
            };
            // The empty items array already accounts for both brackets.
            let envelope_bytes = serde_json::to_vec(&response)
                .map_err(serialization_error)?
                .len() as u128;
            let commas = self.items.len().saturating_sub(1) as u128;
            let bytes = envelope_bytes + u128::from(self.item_bytes) + commas + 1;
            check_time(self.started, self.max_processing_millis)?;
            if bytes <= u128::from(self.options.max_output_bytes) {
                if self.items.is_empty() && self.start < self.count {
                    return Err(output_error());
                }
                response.items = self.items.into_iter().map(|entry| entry.item).collect();
                return Ok(response);
            }
            let Some(entry) = self.items.pop() else {
                return Err(output_error());
            };
            self.item_bytes -= entry.encoded_bytes;
        }
    }
}

fn output_error() -> QueryError {
    QueryError::new(
        "output_limit",
        "response cannot fit its exact JSON byte budget; lower --text-limit, --array-limit, --object-limit, or --context, or raise --max-output-bytes within the configured limit",
    )
}

pub(super) fn check_time(started: Instant, max_processing_millis: u64) -> Result<(), QueryError> {
    if max_processing_millis == 0
        || started.elapsed().as_millis() > u128::from(max_processing_millis)
    {
        return Err(QueryError::new(
            "processing_limit",
            "query exceeded the configured processing deadline",
        ));
    }
    Ok(())
}

/// Serialize either a query response or the canonical workbook with a strict
/// encoded-byte budget. Oversized canonical extraction fails without dropping fields.
pub fn bounded_json<T: Serialize>(value: &T, max_bytes: u64) -> Result<Vec<u8>, QueryError> {
    if max_bytes == 0 {
        return Err(output_error());
    }
    write_bounded_json(value, max_bytes, || Ok(())).map_err(|error| match error {
        BoundedJsonError::OutputLimit => QueryError::new(
            "output_limit",
            "canonical JSON exceeds the output budget; use inspect, find, and read to recover bounded evidence, or raise the configured output limit",
        ),
        BoundedJsonError::Limit(error) => QueryError::new("processing_limit", error.to_string()),
        BoundedJsonError::Serialization(error) => serialization_error(error),
    })
}

#[derive(Debug)]
pub(crate) enum BoundedJsonError {
    OutputLimit,
    Limit(LimitError),
    Serialization(serde_json::Error),
}

pub(crate) fn write_bounded_json<T: Serialize>(
    value: &T,
    max_bytes: u64,
    mut checkpoint: impl FnMut() -> Result<(), LimitError>,
) -> Result<Vec<u8>, BoundedJsonError> {
    const CHECKPOINT_BYTES: u64 = 16 * 1024;

    struct BoundedWriter<'a> {
        data: Vec<u8>,
        maximum: u64,
        next_checkpoint: u64,
        checkpoint: &'a mut dyn FnMut() -> Result<(), LimitError>,
        limit_error: Option<LimitError>,
    }
    impl std::io::Write for BoundedWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.write_all(bytes)?;
            Ok(bytes.len())
        }
        fn write_all(&mut self, bytes: &[u8]) -> std::io::Result<()> {
            if bytes.is_empty() {
                return Ok(());
            }
            let Some(end) = (self.data.len() as u64)
                .checked_add(bytes.len() as u64)
                .filter(|end| *end <= self.maximum)
            else {
                return Err(std::io::Error::other("encoded output byte limit exceeded"));
            };
            if end >= self.next_checkpoint {
                if let Err(error) = (self.checkpoint)() {
                    self.limit_error = Some(error);
                    return Err(std::io::Error::other("JSON serialization limit exceeded"));
                }
                self.next_checkpoint = end.saturating_add(CHECKPOINT_BYTES);
            }
            self.data.extend_from_slice(bytes);
            Ok(())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = BoundedWriter {
        data: Vec::new(),
        maximum: max_bytes
            .checked_sub(1)
            .ok_or(BoundedJsonError::OutputLimit)?,
        next_checkpoint: CHECKPOINT_BYTES,
        checkpoint: &mut checkpoint,
        limit_error: None,
    };
    serde_json::to_writer(&mut writer, value).map_err(|error| {
        if let Some(error) = writer.limit_error.take() {
            BoundedJsonError::Limit(error)
        } else if error.is_io() {
            BoundedJsonError::OutputLimit
        } else {
            BoundedJsonError::Serialization(error)
        }
    })?;
    (writer.checkpoint)().map_err(BoundedJsonError::Limit)?;
    writer.data.push(b'\n');
    Ok(writer.data)
}

#[cfg(test)]
mod bounded_json_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn checks_encoded_bytes_at_the_threshold_and_once_before_the_newline() {
        for (encoded_len, expected_checks) in [(16 * 1024 - 1, 1), (16 * 1024, 2)] {
            let value = "x".repeat(encoded_len - 2);
            let mut checks = 0;
            let bytes = write_bounded_json(&value, encoded_len as u64 + 1, || {
                checks += 1;
                Ok(())
            })
            .unwrap();
            assert_eq!(checks, expected_checks);
            assert_eq!(bytes, format!("\"{value}\"\n").as_bytes());
        }
    }

    #[test]
    fn processing_limit_interrupts_serialization_before_remaining_items() {
        struct Item<'a>(&'a Cell<usize>, &'a str);

        impl Serialize for Item<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                self.0.set(self.0.get() + 1);
                serializer.serialize_str(self.1)
            }
        }

        let visited = Cell::new(0);
        let text = "x".repeat(1024);
        let items: Vec<_> = (0..128).map(|_| Item(&visited, &text)).collect();
        let limit = LimitError::new("processing milliseconds", 1, 2);
        let error = write_bounded_json(&items, 1024 * 1024, || Err(limit.clone())).unwrap_err();
        assert!(matches!(error, BoundedJsonError::Limit(error) if error == limit));
        assert!((1..items.len()).contains(&visited.get()));
    }
}
