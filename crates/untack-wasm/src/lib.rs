#![cfg(all(target_arch = "wasm32", target_os = "wasi", target_env = "p1"))]

use std::{cell::RefCell, num::NonZeroU64, ptr};
use untack_core::{
    address::{AddressError, CellAddress, CellRange, MAX_COLUMNS, MAX_ROWS},
    chunks::{ChunkError, ChunkOptions, ChunkPageError},
    content, export,
    extract::{self, ExtractOptions},
    limits::Limits,
    model::ExtractionStatus,
    package::{PackageError, PackageFormat},
    query, spreadsheet,
    xml::XmlError,
};

const MAX_WORKBOOK_OUTPUT_BYTES: u32 = 64 * 1024 * 1024;

#[derive(Default)]
enum StagedSheets {
    #[default]
    All,
    Selected(Vec<u32>),
    Invalid,
}

struct Buffers {
    input: Option<Vec<u8>>,
    sheets: StagedSheets,
    output: Vec<u8>,
}

thread_local! {
    static BUFFERS: RefCell<Buffers> = const {
        RefCell::new(Buffers { input: None, sheets: StagedSheets::All, output: Vec::new() })
    };
    static SPREADSHEET: RefCell<Option<spreadsheet::Spreadsheet>> = const { RefCell::new(None) };
}

#[repr(u32)]
enum Status {
    Complete = 0,
    Error = 1,
    Partial = 2,
    OutputLimit = 3,
    ResourceLimit = 4,
    Encrypted = 5,
    Unsupported = 6,
    InvalidSelection = 7,
}

fn spreadsheet_limits(input_profile: u32) -> Option<Limits> {
    match input_profile {
        0 => Some(Limits::default()),
        1 => Some(Limits {
            // ZIP containers can be larger than their content due to framing.
            max_input_bytes: 128 * 1024 * 1024,
            max_part_bytes: 100 * 1024 * 1024,
            max_xml_part_bytes: 100 * 1024 * 1024,
            max_xml_nodes: 8_000_000,
            max_processing_millis: 90_000,
            ..Limits::default()
        }),
        _ => None,
    }
}

// The host fills the returned slice of WASM memory before calling an export function.
#[unsafe(no_mangle)]
pub extern "C" fn input_buffer(len: u32) -> *mut u8 {
    allocate_input(len, Limits::default().max_input_bytes)
}

#[unsafe(no_mangle)]
pub extern "C" fn spreadsheet_input_buffer(len: u32, input_profile: u32) -> *mut u8 {
    let Some(limits) = spreadsheet_limits(input_profile) else {
        BUFFERS.with_borrow_mut(|buffers| {
            buffers.input = None;
            buffers.sheets = StagedSheets::All;
        });
        spreadsheet_error(Status::InvalidSelection, "Unknown input profile");
        return ptr::null_mut();
    };
    allocate_input(len, limits.max_input_bytes)
}

fn allocate_input(len: u32, max_bytes: u64) -> *mut u8 {
    BUFFERS.with_borrow_mut(|buffers| {
        buffers.input = None;
        buffers.sheets = StagedSheets::All;
        buffers.output = Vec::new();
        if let Err(error) = Limits::check("input bytes", u64::from(len), max_bytes) {
            buffers.output = error.to_string().into_bytes();
            return ptr::null_mut();
        }

        let mut input = Vec::new();
        let len = len as usize;
        if let Err(error) = input.try_reserve_exact(len) {
            buffers.output = format!("could not allocate workbook input: {error}").into_bytes();
            return ptr::null_mut();
        }
        input.resize(len, 0);
        let pointer = input.as_mut_ptr();
        buffers.input = Some(input);
        pointer
    })
}

// After allocating the workbook, the host fills this slice with little-endian u32 indices.
// Zero indices stage an explicit catalog-only selection.
#[unsafe(no_mangle)]
pub extern "C" fn alloc_spreadsheet_sheets(count: u32) -> *mut u32 {
    BUFFERS.with_borrow_mut(|buffers| {
        // Failed staging must never turn a restricted selection into all sheets.
        buffers.sheets = StagedSheets::Invalid;
        buffers.output = Vec::new();
        if buffers.input.is_none() {
            buffers.output = b"missing workbook input".to_vec();
            return ptr::null_mut();
        }
        if let Err(error) = Limits::check(
            "spreadsheet sheet indices",
            u64::from(count),
            Limits::default().max_sheets,
        ) {
            buffers.output = error.to_string().into_bytes();
            return ptr::null_mut();
        }

        let mut indices = Vec::new();
        let count = count as usize;
        if let Err(error) = indices.try_reserve_exact(count) {
            buffers.output =
                format!("could not allocate spreadsheet sheet indices: {error}").into_bytes();
            return ptr::null_mut();
        }
        indices.resize(count, 0);
        let pointer = indices.as_mut_ptr();
        buffers.sheets = StagedSheets::Selected(indices);
        pointer
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn export_markdown() -> u32 {
    render_markdown(Limits::default().max_output_bytes, Status::Error)
}

#[unsafe(no_mangle)]
pub extern "C" fn export_markdown_with_limit(max_output_bytes: u32) -> u32 {
    if !(1..=MAX_WORKBOOK_OUTPUT_BYTES).contains(&max_output_bytes) {
        return export_input_with_status(|_| {
            Err((
                Status::Error,
                format!("max_output_bytes must be between 1 and {MAX_WORKBOOK_OUTPUT_BYTES}"),
            ))
        });
    }
    render_markdown(u64::from(max_output_bytes), Status::OutputLimit)
}

fn render_markdown(max_output_bytes: u64, output_limit_status: Status) -> u32 {
    export_input_with_status(|input| {
        let mut limits = Limits::default();
        let content = content::extract_saved_values_bytes(input, &limits)
            .map_err(|error| (Status::Error, error.to_string()))?;
        let workbook = content.workbook();
        let status = extraction_status(&workbook.extraction_status)
            .map_err(|error| (Status::Error, error))?;
        limits.max_output_bytes = max_output_bytes;
        let markdown = export::markdown(workbook, None, &limits).map_err(|error| {
            let status = if error.is_output_limit() {
                output_limit_status
            } else {
                Status::Error
            };
            (status, error.to_string())
        })?;
        Ok((status, markdown.into_bytes()))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn export_workbook(include_charts: u32, max_output_bytes: u32) -> u32 {
    render_workbook(include_charts, max_output_bytes, Status::Error)
}

#[unsafe(no_mangle)]
pub extern "C" fn export_workbook_with_limit_status(
    include_charts: u32,
    max_output_bytes: u32,
) -> u32 {
    render_workbook(include_charts, max_output_bytes, Status::OutputLimit)
}

fn render_workbook(include_charts: u32, max_output_bytes: u32, output_limit_status: Status) -> u32 {
    export_input_with_status(|input| {
        let include_charts = match include_charts {
            0 => false,
            1 => true,
            _ => return Err((Status::Error, "include_charts must be 0 or 1".into())),
        };
        if !(1..=MAX_WORKBOOK_OUTPUT_BYTES).contains(&max_output_bytes) {
            return Err((
                Status::Error,
                format!("max_output_bytes must be between 1 and {MAX_WORKBOOK_OUTPUT_BYTES}"),
            ));
        }

        let workbook = extract::extract_bytes_with_options(
            input,
            &Limits::default(),
            ExtractOptions { include_charts },
        )
        .map_err(|error| (Status::Error, error.to_string()))?;
        let status = extraction_status(&workbook.extraction_status)
            .map_err(|error| (Status::Error, error))?;
        let json =
            query::bounded_json(&workbook, u64::from(max_output_bytes)).map_err(|error| {
                let status = if error.code == "output_limit" {
                    output_limit_status
                } else {
                    Status::Error
                };
                (status, error.message)
            })?;
        Ok((status, json))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn open_spreadsheet(include_charts: u32) -> u32 {
    open_spreadsheet_with_options(include_charts, 0, 0, 0)
}

#[unsafe(no_mangle)]
pub extern "C" fn open_spreadsheet_with_options(
    include_charts: u32,
    recover_sheets: u32,
    sheet_limit: u32,
    input_profile: u32,
) -> u32 {
    open_staged_spreadsheet(
        include_charts,
        recover_sheets,
        sheet_limit,
        input_profile,
        SpreadsheetInput::Workbook,
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn open_spreadsheet_with_selection(
    include_charts: u32,
    recover_sheets: u32,
    sheet_limit: u32,
    input_profile: u32,
) -> u32 {
    open_staged_spreadsheet(
        include_charts,
        recover_sheets,
        sheet_limit,
        input_profile,
        SpreadsheetInput::SelectedWorkbook,
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn open_delimited_spreadsheet(separator: u32, input_profile: u32) -> u32 {
    open_staged_spreadsheet(
        0,
        0,
        0,
        input_profile,
        SpreadsheetInput::Delimited(separator),
    )
}

#[derive(Clone, Copy)]
enum SpreadsheetInput {
    Workbook,
    SelectedWorkbook,
    Delimited(u32),
}

fn open_staged_spreadsheet(
    include_charts: u32,
    recover_sheets: u32,
    sheet_limit: u32,
    input_profile: u32,
    source: SpreadsheetInput,
) -> u32 {
    SPREADSHEET.with_borrow_mut(|snapshot| *snapshot = None);
    let (input, staged_indices) = take_staged_workbook();
    let Some(input) = input else {
        return spreadsheet_error(Status::Error, "missing workbook input");
    };
    let sheet_indices = match (source, staged_indices) {
        (SpreadsheetInput::Workbook, _) | (SpreadsheetInput::Delimited(_), StagedSheets::All) => {
            None
        }
        (_, StagedSheets::Selected(indices)) => Some(indices),
        _ => {
            return spreadsheet_error(
                Status::InvalidSelection,
                "missing spreadsheet sheet indices",
            );
        }
    };
    let include_charts = match include_charts {
        0 => false,
        1 => true,
        _ => return spreadsheet_error(Status::InvalidSelection, "charts must be 0 or 1"),
    };
    let recover_sheets = match recover_sheets {
        0 => false,
        1 => true,
        _ => return spreadsheet_error(Status::InvalidSelection, "recoverSheets must be 0 or 1"),
    };
    let Some(limits) = spreadsheet_limits(input_profile) else {
        return spreadsheet_error(Status::InvalidSelection, "Unknown input profile");
    };
    let options = spreadsheet::OpenOptions {
        include_charts,
        recover_sheets,
        sheet_limit: std::num::NonZeroU32::new(sheet_limit),
        sheet_indices,
    };
    let extracted = match source {
        SpreadsheetInput::Delimited(separator) => {
            let format = match u8::try_from(separator) {
                Ok(b',') => extract::DelimitedFormat::Csv,
                Ok(b'\t') => extract::DelimitedFormat::Tsv,
                _ => return spreadsheet_error(Status::InvalidSelection, "expected a comma or tab"),
            };
            spreadsheet::extract_delimited_bytes_with_options(input, &limits, format, options)
        }
        _ => spreadsheet::extract_bytes_with_options(input, &limits, options),
    };
    let snapshot = match extracted {
        Ok(snapshot) => snapshot,
        Err(error) => {
            let status = match error {
                PackageError::Limit(_) | PackageError::Xml(XmlError::Limit(_)) => {
                    Status::ResourceLimit
                }
                PackageError::UnsupportedFormat {
                    format: PackageFormat::Encrypted,
                    ..
                } => Status::Encrypted,
                PackageError::UnsupportedFormat { .. } => Status::Unsupported,
                _ => Status::Error,
            };
            return spreadsheet_error(status, error);
        }
    };
    let status = match extraction_status(&snapshot.extraction_status()) {
        Ok(status) => status,
        Err(error) => {
            let status = match snapshot.extraction_status() {
                ExtractionStatus::Unsupported => Status::Unsupported,
                _ => Status::Error,
            };
            return spreadsheet_error(status, error);
        }
    };
    SPREADSHEET.with_borrow_mut(|spreadsheet| *spreadsheet = Some(snapshot));
    write_output(status, Vec::new())
}

#[unsafe(no_mangle)]
pub extern "C" fn read_spreadsheet_file_hash() -> u32 {
    SPREADSHEET.with_borrow(|spreadsheet| {
        let Some(snapshot) = spreadsheet.as_ref() else {
            return spreadsheet_error(Status::Error, "spreadsheet snapshot is closed");
        };
        write_output(
            spreadsheet_read_status(snapshot),
            snapshot.file_hash().as_str().as_bytes().to_vec(),
        )
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn read_spreadsheet(
    sheet_index: u32,
    start_row: u32,
    end_row: u32,
    mode: u32,
    max_output_bytes: u32,
) -> u32 {
    read_spreadsheet_selection(
        sheet_index,
        start_row,
        end_row,
        mode,
        None,
        max_output_bytes,
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn read_spreadsheet_columns(
    sheet_index: u32,
    start_row: u32,
    end_row: u32,
    start_column: u32,
    end_column: u32,
    max_output_bytes: u32,
) -> u32 {
    let start = if start_column == 0 { 1 } else { start_column };
    let end = if end_column == 0 {
        MAX_COLUMNS
    } else {
        end_column
    };
    read_spreadsheet_selection(
        sheet_index,
        start_row,
        end_row,
        2,
        Some(start..=end),
        max_output_bytes,
    )
}

fn read_spreadsheet_selection(
    sheet_index: u32,
    start_row: u32,
    end_row: u32,
    mode: u32,
    columns: Option<std::ops::RangeInclusive<u32>>,
    max_output_bytes: u32,
) -> u32 {
    use spreadsheet::{ProjectionError, ProjectionMode, Selection};

    let mode = match mode {
        0 => ProjectionMode::All,
        1 => ProjectionMode::Metadata,
        2 => ProjectionMode::Cells,
        3 => ProjectionMode::Catalog,
        _ => return spreadsheet_error(Status::InvalidSelection, "invalid projection mode"),
    };
    let selection = Selection {
        sheet_index: (sheet_index != u32::MAX).then_some(sheet_index as usize),
        start_row: (start_row != 0).then_some(start_row),
        end_row: (end_row != 0).then_some(end_row),
        mode,
    };
    read_snapshot(max_output_bytes, |snapshot, limits| {
        let result = match columns {
            Some(columns) => snapshot.bounded_json_in_columns(selection, columns, limits),
            None => snapshot.bounded_json(selection, limits),
        };
        result.map_err(|error| {
            let status = match error {
                ProjectionError::OutputLimit => Status::OutputLimit,
                ProjectionError::Limit(_) => Status::ResourceLimit,
                ProjectionError::SheetIndex(_)
                | ProjectionError::MissingSheet
                | ProjectionError::ColumnSelection
                | ProjectionError::ColumnBounds
                | ProjectionError::RowBounds => Status::InvalidSelection,
                ProjectionError::Serialization(_) => Status::Error,
            };
            (status, error)
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn read_spreadsheet_chunks(
    sheet_index: u32,
    start_row: u32,
    end_row: u32,
    start_column: u32,
    end_column: u32,
    exclude_hidden: u32,
    include_pictures: u32,
    with_context: u32,
    chunk_bytes: u32,
    max_output_bytes: u32,
) -> u32 {
    read_chunks(
        sheet_index,
        [start_row, end_row, start_column, end_column],
        [exclude_hidden, include_pictures, with_context],
        chunk_bytes,
        max_output_bytes,
        None,
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn start_spreadsheet_chunks(
    sheet_index: u32,
    start_row: u32,
    end_row: u32,
    start_column: u32,
    end_column: u32,
    exclude_hidden: u32,
    include_pictures: u32,
    with_context: u32,
    chunk_bytes: u32,
    max_output_bytes: u32,
    page_size: u32,
) -> u32 {
    cancel_spreadsheet_chunks();
    let Some(size) = NonZeroU64::new(page_size.into()) else {
        return spreadsheet_error(Status::InvalidSelection, "page_size must be positive");
    };
    read_chunks(
        sheet_index,
        [start_row, end_row, start_column, end_column],
        [exclude_hidden, include_pictures, with_context],
        chunk_bytes,
        max_output_bytes,
        Some(size),
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn next_spreadsheet_chunks() -> u32 {
    with_snapshot(|snapshot| {
        snapshot
            .next_chunk_page()
            .map_err(chunk_page_error)?
            .map(|page| page.bytes)
            .ok_or((
                Status::InvalidSelection,
                ChunkPageError::InvalidContinuation("no active chunk stream"),
            ))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cancel_spreadsheet_chunks() {
    release_output();
    SPREADSHEET.with_borrow_mut(|spreadsheet| {
        if let Some(snapshot) = spreadsheet {
            snapshot.cancel_chunk_pages();
        }
    });
}

fn read_chunks(
    sheet_index: u32,
    [start_row, end_row, start_column, end_column]: [u32; 4],
    [exclude_hidden, include_pictures, with_context]: [u32; 3],
    chunk_bytes: u32,
    max_output_bytes: u32,
    page_size: Option<NonZeroU64>,
) -> u32 {
    if exclude_hidden > 1 || include_pictures > 1 || with_context > 1 {
        return spreadsheet_error(Status::InvalidSelection, "chunk flags must be 0 or 1");
    }
    let range = match chunk_range(start_row, end_row, start_column, end_column) {
        Ok(range) => range,
        Err(error) => return spreadsheet_error(Status::InvalidSelection, error),
    };
    let request = spreadsheet::ChunkRequest {
        sheet_index: (sheet_index != u32::MAX).then_some(sheet_index as usize),
        range,
        include_hidden: exclude_hidden == 0,
        chunk_bytes: chunk_bytes.into(),
        options: ChunkOptions {
            include_pictures: include_pictures != 0,
            with_context: with_context != 0,
        },
    };
    read_snapshot(max_output_bytes, |snapshot, limits| {
        match page_size {
            Some(size) => snapshot
                .start_chunk_pages(request, size, limits)
                .map(|page| page.bytes),
            None => snapshot
                .chunks_jsonl(request, limits)
                .map_err(ChunkPageError::from),
        }
        .map_err(chunk_page_error)
    })
}

fn chunk_page_error(error: ChunkPageError) -> (Status, ChunkPageError) {
    let status = match &error {
        ChunkPageError::Chunk(error) if error.is_output_limit() => Status::OutputLimit,
        ChunkPageError::OutputLimit(_) => Status::OutputLimit,
        ChunkPageError::Chunk(ChunkError::Limit(_)) => Status::ResourceLimit,
        ChunkPageError::Chunk(ChunkError::Serialize(_)) | ChunkPageError::IndexOverflow => {
            Status::Error
        }
        _ => Status::InvalidSelection,
    };
    (status, error)
}

fn chunk_range(
    start_row: u32,
    end_row: u32,
    start_column: u32,
    end_column: u32,
) -> Result<Option<CellRange>, AddressError> {
    if [start_row, end_row, start_column, end_column] == [0; 4] {
        return Ok(None);
    }
    let start = CellAddress::new(start_row.max(1), start_column.max(1))?;
    let end = CellAddress::new(
        if end_row == 0 { MAX_ROWS } else { end_row },
        if end_column == 0 {
            MAX_COLUMNS
        } else {
            end_column
        },
    )?;
    CellRange::new(start, end).map(Some)
}

fn read_snapshot<E: std::fmt::Display>(
    max_output_bytes: u32,
    read: impl FnOnce(&mut spreadsheet::Spreadsheet, &Limits) -> Result<Vec<u8>, (Status, E)>,
) -> u32 {
    if !(1..=MAX_WORKBOOK_OUTPUT_BYTES).contains(&max_output_bytes) {
        return spreadsheet_error(
            Status::InvalidSelection,
            format!("max_output_bytes must be between 1 and {MAX_WORKBOOK_OUTPUT_BYTES}"),
        );
    }
    let limits = Limits {
        max_output_bytes: u64::from(max_output_bytes),
        ..Limits::default()
    };
    with_snapshot(|snapshot| read(snapshot, &limits))
}

fn with_snapshot<E: std::fmt::Display>(
    read: impl FnOnce(&mut spreadsheet::Spreadsheet) -> Result<Vec<u8>, (Status, E)>,
) -> u32 {
    release_output();
    SPREADSHEET.with_borrow_mut(|spreadsheet| {
        let Some(snapshot) = spreadsheet else {
            return spreadsheet_error(Status::Error, "spreadsheet snapshot is closed");
        };
        match read(snapshot) {
            Ok(bytes) => write_output(spreadsheet_read_status(snapshot), bytes),
            Err((status, error)) => spreadsheet_error(status, error),
        }
    })
}

fn spreadsheet_read_status(snapshot: &spreadsheet::Spreadsheet) -> Status {
    if snapshot.extraction_status() == ExtractionStatus::Partial {
        Status::Partial
    } else {
        Status::Complete
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn close_spreadsheet() {
    SPREADSHEET.with_borrow_mut(|snapshot| *snapshot = None);
    release_output();
}

fn release_output() {
    BUFFERS.with_borrow_mut(|buffers| buffers.output = Vec::new());
}

fn spreadsheet_error(status: Status, error: impl std::fmt::Display) -> u32 {
    write_output(status, error.to_string().into_bytes())
}

fn export_input_with_status(
    export: impl FnOnce(Vec<u8>) -> Result<(Status, Vec<u8>), (Status, String)>,
) -> u32 {
    let (input, _) = take_staged_workbook();
    let result = input
        .ok_or_else(|| (Status::Error, "missing workbook input".into()))
        .and_then(export);
    let (status, output) = match result {
        Ok(result) => result,
        Err((status, error)) => (status, error.into_bytes()),
    };
    write_output(status, output)
}

fn take_staged_workbook() -> (Option<Vec<u8>>, StagedSheets) {
    BUFFERS.with_borrow_mut(|buffers| {
        buffers.output = Vec::new();
        (buffers.input.take(), std::mem::take(&mut buffers.sheets))
    })
}

fn write_output(status: Status, output: Vec<u8>) -> u32 {
    BUFFERS.with_borrow_mut(|buffers| buffers.output = output);
    status as u32
}

fn extraction_status(status: &ExtractionStatus) -> Result<Status, String> {
    match status {
        ExtractionStatus::CompleteForSupportedScope => Ok(Status::Complete),
        ExtractionStatus::Partial => Ok(Status::Partial),
        ExtractionStatus::Unsupported => Err("unsupported workbook".into()),
        ExtractionStatus::Failed => Err("workbook extraction failed".into()),
    }
}

// Output remains valid until the next allocation or export call.
#[unsafe(no_mangle)]
pub extern "C" fn output_ptr() -> *const u8 {
    BUFFERS.with_borrow(|buffers| buffers.output.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn output_len() -> usize {
    BUFFERS.with_borrow(|buffers| buffers.output.len())
}
