//! A bounded JSON-lines transport over one immutable, hash-identified workbook.
use crate::{
    args::{DEFAULT_CHUNK_BYTES, FormulaCacheStateArg, SessionArgs, SheetArgs},
    cache::Cache,
    commands::{chunk_page_error, chunk_sheet_error},
    input::{check_expected_file_hash, check_output_limit},
};
use clap::ValueEnum;
use serde::{Deserialize, Deserializer, de};
use serde_json::json;
use std::{
    io::{self, BufRead, Read, Write},
    num::NonZeroU64,
    path::Path,
};
use untack_core::{
    address::CellRange,
    chunks::{ChunkOptions, ChunkPageRequest, ChunkPager, ChunkSelection},
    extract::{
        DelimitedFormat, ExtractOptions, SheetInventory, extract_delimited_path,
        extract_path_with_options,
    },
    limits::Limits,
    model::{ExtractionStatus, FileHash, Workbook},
    query::{
        self, FindPager, FindRequest, FormulaCachePager, InspectRequest, QueryOptions, RangeReader,
        ReadRequest, ResponseStatus, SheetInventoryPageRequest,
    },
};

type Error = (String, String);

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Sheets {
        #[serde(default = "yes")]
        include_hidden: bool,
        name_contains: Option<String>,
        expected_file_hash: Option<FileHash>,
        #[serde(default = "inventory_budget")]
        max_output_bytes: u64,
        page_size: Option<NonZeroU64>,
        continuation: Option<String>,
    },
    Chunks {
        page_size: NonZeroU64,
        continuation: Option<String>,
        expected_file_hash: Option<FileHash>,
        sheet_id: Option<String>,
        #[serde(default, deserialize_with = "deserialize_optional_selection")]
        range: Option<CellRange>,
        #[serde(default = "yes")]
        include_hidden: bool,
        #[serde(default)]
        include_pictures: bool,
        #[serde(default)]
        with_context: bool,
        #[serde(default = "default_chunk_bytes")]
        chunk_bytes: u64,
        max_output_bytes: Option<u64>,
    },
    Inspect {
        #[serde(default)]
        options: QueryOptions,
        #[serde(default = "preview")]
        preview_cells: u64,
        sheet: Option<String>,
        sheet_id: Option<String>,
        #[serde(default)]
        kinds: Vec<String>,
    },
    Charts {
        sheet: Option<String>,
        sheet_id: Option<String>,
        #[serde(default)]
        options: QueryOptions,
    },
    Links {
        query: Option<String>,
        sheet: Option<String>,
        sheet_id: Option<String>,
        #[serde(default)]
        options: QueryOptions,
    },
    Find {
        query: String,
        #[serde(default)]
        sheet: Option<String>,
        #[serde(default)]
        sheet_id: Option<String>,
        range: Option<CellRange>,
        #[serde(default)]
        options: QueryOptions,
        #[serde(default = "yes")]
        case_sensitive: bool,
        #[serde(default)]
        normalize_nfc: bool,
        #[serde(default)]
        calendar_dates: bool,
        #[serde(default)]
        include_formulas: bool,
        #[serde(default)]
        include_annotations: bool,
        #[serde(default = "radius")]
        context_radius: u32,
    },
    Read {
        #[serde(default)]
        sheet: Option<String>,
        #[serde(default)]
        sheet_id: Option<String>,
        #[serde(default, deserialize_with = "deserialize_optional_selection")]
        range: Option<CellRange>,
        defined_name: Option<String>,
        #[serde(default)]
        options: QueryOptions,
        #[serde(default)]
        cells_only: bool,
    },
    #[serde(rename = "formula-caches")]
    FormulaCaches {
        sheet: Option<String>,
        sheet_id: Option<String>,
        state: Option<String>,
        #[serde(default)]
        options: QueryOptions,
    },
}

fn deserialize_optional_selection<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<CellRange>, D::Error> {
    Option::<String>::deserialize(deserializer)?
        .as_deref()
        .map(CellRange::parse_selection)
        .transpose()
        .map_err(de::Error::custom)
}

fn yes() -> bool {
    true
}
fn inventory_budget() -> u64 {
    65536
}
fn default_chunk_bytes() -> u64 {
    DEFAULT_CHUNK_BYTES
}
fn preview() -> u64 {
    5
}
fn radius() -> u32 {
    1
}

fn sheet_args(sheet: Option<String>, sheet_id: Option<String>) -> Result<SheetArgs, Error> {
    if sheet.is_some() && sheet_id.is_some() {
        return Err((
            "invalid_request".into(),
            "sheet and sheet_id are mutually exclusive".into(),
        ));
    }
    Ok(SheetArgs { sheet, sheet_id })
}

struct SessionReaders<'a> {
    range_reader: RangeReader<'a>,
    find_pager: FindPager<'a>,
    chunk_pager: ChunkPager<'a>,
    formula_cache_pager: FormulaCachePager<'a>,
}

fn response(
    workbook: &Workbook,
    readers: &mut SessionReaders<'_>,
    limits: &Limits,
    include_charts: bool,
    line: &[u8],
) -> Result<(Vec<u8>, bool), Error> {
    let SessionReaders {
        range_reader,
        find_pager,
        chunk_pager,
        formula_cache_pager,
    } = readers;
    let request: Request = serde_json::from_slice(line)
        .map_err(|error| ("invalid_request".into(), error.to_string()))?;
    let result = match request {
        Request::Sheets {
            include_hidden,
            name_contains,
            expected_file_hash,
            max_output_bytes,
            page_size,
            continuation,
        } => {
            if max_output_bytes == 0 || max_output_bytes > limits.max_output_bytes {
                return Err((
                    "invalid_limit".into(),
                    "inventory output budget exceeds configured ceiling".into(),
                ));
            }
            if page_size.is_none() && continuation.is_some() {
                return Err((
                    "invalid_request".into(),
                    "sheets continuation requires page_size".into(),
                ));
            }
            let page = page_size.map(|page_size| SheetInventoryPageRequest {
                page_size,
                continuation: continuation.as_deref(),
            });
            if let Some(page) = &page {
                Limits::check(
                    "response items",
                    page.page_size.get(),
                    limits.max_response_items,
                )
                .map_err(|error| ("invalid_limit".into(), error.to_string()))?;
            }
            check_expected_file_hash(&workbook.source.sha256, expected_file_hash.as_ref())?;
            return query::sheet_inventory_json_with_name(
                SheetInventory::from(workbook),
                include_hidden,
                max_output_bytes,
                page,
                name_contains.as_deref(),
            )
            .map(|(bytes, status)| (bytes, status == ResponseStatus::Truncated))
            .map_err(|e| (e.code, e.message));
        }
        Request::Chunks {
            page_size,
            continuation,
            expected_file_hash,
            sheet_id,
            range,
            include_hidden,
            include_pictures,
            with_context,
            chunk_bytes,
            max_output_bytes,
        } => {
            let max_output_bytes = max_output_bytes.unwrap_or(limits.max_output_bytes);
            check_output_limit(max_output_bytes, limits)?;
            check_expected_file_hash(&workbook.source.sha256, expected_file_hash.as_ref())?;
            let request = ChunkPageRequest {
                page_size,
                continuation: continuation.as_deref(),
            };
            if let Some(id) = sheet_id.as_deref()
                && workbook.sheet_by_id(id).is_none()
            {
                return Err(chunk_sheet_error(
                    workbook,
                    limits,
                    Some(request),
                    (
                        "unknown_sheet".into(),
                        format!("no sheet has exact ID {id:?}"),
                    ),
                ));
            }
            let page = chunk_pager
                .page_with_options(
                    ChunkSelection {
                        sheet_id: sheet_id.as_deref(),
                        range,
                        include_hidden,
                        chunk_bytes,
                    },
                    request,
                    &Limits {
                        max_output_bytes,
                        ..limits.clone()
                    },
                    ChunkOptions {
                        include_pictures,
                        with_context,
                    },
                )
                .map_err(chunk_page_error)?;
            return Ok((
                page.bytes,
                page.response_status == ResponseStatus::Truncated,
            ));
        }
        Request::Inspect {
            options,
            preview_cells,
            sheet,
            sheet_id,
            kinds,
        } => {
            let sheet = sheet_args(sheet, sheet_id)?;
            query::inspect_selected(
                workbook,
                &InspectRequest {
                    options,
                    preview_cells,
                },
                sheet.selector(),
                limits,
                include_charts,
                kinds.iter().map(String::as_str),
            )
        }
        Request::Charts {
            sheet,
            sheet_id,
            options,
        } => {
            if !include_charts {
                return Err((
                    "charts_not_enabled".into(),
                    "start a new session with --charts to request saved charts".into(),
                ));
            }
            query::charts(
                workbook,
                &options,
                sheet_args(sheet, sheet_id)?.selector(),
                limits,
            )
        }
        Request::Links {
            query,
            sheet,
            sheet_id,
            options,
        } => {
            let sheet = sheet_args(sheet, sheet_id)?;
            check_output_limit(options.max_output_bytes, limits)?;
            query::links(
                workbook,
                &options,
                sheet.selector(),
                query.as_deref(),
                limits,
            )
        }
        Request::Find {
            query,
            sheet,
            sheet_id,
            range,
            options,
            case_sensitive,
            normalize_nfc,
            calendar_dates,
            include_formulas,
            include_annotations,
            context_radius,
        } => {
            let (sheet, exact_id) = sheet_args(sheet, sheet_id)?.into_query_parts();
            let request = FindRequest {
                options,
                query,
                sheet,
                case_sensitive,
                include_formulas,
                context_radius,
            };
            let selector = request.sheet.as_deref().map(|name| {
                if exact_id {
                    query::SheetSelector::Id(name)
                } else {
                    query::SheetSelector::NameOrId(name)
                }
            });
            if let Some(range) = range {
                let selector = selector.ok_or_else(|| {
                    (
                        "invalid_request".into(),
                        "find range requires sheet or sheet_id".into(),
                    )
                })?;
                find_pager.find_in_range_with_options(
                    &request,
                    limits,
                    selector,
                    range,
                    query::FindRangeOptions {
                        include_annotations,
                        normalize_nfc,
                        calendar_dates,
                    },
                )
            } else if calendar_dates {
                find_pager.find_with_calendar_dates(
                    &request,
                    limits,
                    selector,
                    include_annotations,
                    normalize_nfc,
                )
            } else if normalize_nfc {
                find_pager.find_with_nfc(&request, limits, selector, include_annotations)
            } else if include_annotations {
                find_pager.find_with_annotations(&request, limits, selector)
            } else if exact_id {
                find_pager.find_by_sheet_id(&request, limits)
            } else {
                find_pager.find(&request, limits)
            }
        }
        Request::Read {
            sheet,
            sheet_id,
            range,
            defined_name,
            options,
            cells_only,
        } => {
            let (sheet, exact_id) = sheet_args(sheet, sheet_id)?.into_query_parts();
            let sheet = sheet.ok_or_else(|| {
                (
                    "invalid_request".to_owned(),
                    "read requires sheet or sheet_id".to_owned(),
                )
            })?;
            let range = match (range, defined_name.as_deref()) {
                (Some(range), None) => range,
                (None, Some(name)) => {
                    query::validate_query_input(workbook, &options, limits)
                        .map_err(|error| (error.code, error.message))?;
                    let selector = if exact_id {
                        query::SheetSelector::Id(&sheet)
                    } else {
                        query::SheetSelector::NameOrId(&sheet)
                    };
                    let (_, range) = query::resolve_defined_name_range(
                        workbook,
                        selector,
                        name,
                        options.include_hidden,
                    )
                    .map_err(|error| (error.code, error.message))?;
                    range
                }
                _ => {
                    return Err((
                        "invalid_request".into(),
                        "read requires exactly one of range or defined_name".into(),
                    ));
                }
            };
            let request = ReadRequest {
                options,
                sheet,
                range,
                cells_only,
            };
            if exact_id {
                range_reader.read_by_sheet_id(&request, limits)
            } else {
                range_reader.read(&request, limits)
            }
        }
        Request::FormulaCaches {
            sheet,
            sheet_id,
            state,
            options,
        } => {
            let state = state
                .as_deref()
                .map(|value| FormulaCacheStateArg::from_str(value, false))
                .transpose()
                .map_err(|message| ("invalid_request".to_owned(), message))?;
            let sheet = sheet_args(sheet, sheet_id)?;
            check_output_limit(options.max_output_bytes, limits)?;
            formula_cache_pager.page(&options, sheet.selector(), state.map(Into::into), limits)
        }
    }
    .map_err(|e| (e.code, e.message))?;
    let truncated = result.response_status == ResponseStatus::Truncated;
    // Query encoding already obeys its request budget. The configured ceiling
    // also applies here; the output is the ordinary query response, unwrapped.
    query::bounded_json(&result, limits.max_output_bytes)
        .map(|bytes| (bytes, truncated))
        .map_err(|e| (e.code, e.message))
}

pub fn run(
    args: SessionArgs,
    password_path: Option<&Path>,
    input_format: Option<DelimitedFormat>,
) -> Result<u8, Error> {
    let SessionArgs {
        file,
        charts,
        cache_dir,
        max_cache_bytes,
        limits,
        max_requests,
        max_request_bytes,
    } = args;
    if !(1..=1000).contains(&max_requests) || !(1..=65536).contains(&max_request_bytes) {
        return Err((
            "invalid_limit".into(),
            "session allows 1..1000 requests of 1..65536 bytes each".into(),
        ));
    }
    let limits = crate::input::load_limits(limits.as_ref())?;
    if !(1024..=8 * 1024 * 1024 * 1024).contains(&max_cache_bytes) {
        return Err((
            "invalid_limit".into(),
            "cache entry limit must be between 1024 bytes and 8 GiB".into(),
        ));
    }
    let options = ExtractOptions {
        include_charts: charts,
    };
    let cache = if password_path.is_none() {
        cache_dir
            .as_deref()
            .map(|directory| {
                Cache::prepare(
                    directory,
                    &file,
                    &limits,
                    options,
                    input_format,
                    max_cache_bytes,
                )
            })
            .transpose()
            .map_err(|error| ("cache_io".into(), error.to_string()))?
    } else {
        None
    };
    let workbook = if let Some(workbook) = cache.as_ref().and_then(Cache::load) {
        workbook
    } else {
        let workbook = if let Some(path) = password_path {
            let password = crate::input::read_password(path)?;
            untack_core::password::extract_path_with_options(&file, &password, &limits, options)
        } else {
            let remaining = cache.as_ref().map(|cache| cache.remaining_limits(&limits));
            let limits = remaining.as_ref().unwrap_or(&limits);
            match input_format {
                Some(format) => extract_delimited_path(&file, limits, format),
                None => extract_path_with_options(&file, limits, options),
            }
        }
        .map_err(|e| ("extraction_failed".into(), e.to_string()))?;
        if let Some(cache) = &cache {
            // Cache writes are optional. A full disk or an entry-size limit
            // must not discard a successfully extracted snapshot.
            let _ = cache.save(&workbook);
        }
        workbook
    };
    let mut status = match workbook.extraction_status {
        ExtractionStatus::CompleteForSupportedScope => 0,
        ExtractionStatus::Partial => 2,
        ExtractionStatus::Unsupported | ExtractionStatus::Failed => 1,
    };
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut count = 0;
    let mut line = Vec::new();
    let mut readers = SessionReaders {
        range_reader: RangeReader::new_with_options(&workbook, options),
        find_pager: FindPager::new_with_options(&workbook, options),
        chunk_pager: ChunkPager::new_with_options(&workbook, options),
        formula_cache_pager: FormulaCachePager::new(&workbook),
    };
    loop {
        line.clear();
        // Take bounds allocation even when an input line has no newline.
        input
            .by_ref()
            .take(max_request_bytes + 1)
            .read_until(b'\n', &mut line)
            .map_err(|e| ("stdin_io".into(), e.to_string()))?;
        if line.is_empty() {
            break;
        }
        if line.len() as u64 > max_request_bytes || count == max_requests {
            return Err((
                "session_limit".into(),
                "request byte/count limit exceeded; session stopped".into(),
            ));
        }
        count += 1;
        let bytes = match response(
            &workbook,
            &mut readers,
            &limits,
            options.include_charts,
            &line,
        ) {
            Ok((bytes, truncated)) => {
                if truncated && status == 0 {
                    status = 2;
                }
                bytes
            }
            Err((code, message)) => {
                status = 1;
                let encode = |message: &str| {
                    query::bounded_json(
                        &json!({"error": {"code": code, "message": message}}),
                        limits.max_output_bytes,
                    )
                };
                encode(&message)
                    .or_else(|e| match e.code.as_str() {
                        "output_limit" => encode("error details exceed the output budget"),
                        _ => Err(e),
                    })
                    .map_err(|e| (e.code, e.message))?
            }
        };
        output
            .write_all(&bytes)
            .and_then(|()| output.flush())
            .map_err(|e| ("stdout_io".into(), e.to_string()))?;
    }
    Ok(status)
}
