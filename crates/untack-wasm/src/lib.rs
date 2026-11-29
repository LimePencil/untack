#![cfg(all(target_arch = "wasm32", target_os = "wasi", target_env = "p1"))]

use std::{cell::RefCell, ptr};
use untack_core::{
    content, export,
    extract::{self, ExtractOptions},
    limits::Limits,
    model::ExtractionStatus,
    query,
};

const MAX_WORKBOOK_OUTPUT_BYTES: u32 = 64 * 1024 * 1024;

struct Buffers {
    input: Option<Vec<u8>>,
    output: Vec<u8>,
}

thread_local! {
    static BUFFERS: RefCell<Buffers> = const {
        RefCell::new(Buffers { input: None, output: Vec::new() })
    };
}

#[repr(u32)]
enum Status {
    Complete = 0,
    Error = 1,
    Partial = 2,
}

// The host fills the returned slice of WASM memory before calling an export function.
#[unsafe(no_mangle)]
pub extern "C" fn input_buffer(len: u32) -> *mut u8 {
    BUFFERS.with_borrow_mut(|buffers| {
        buffers.input = None;
        buffers.output.clear();
        if let Err(error) = Limits::check(
            "input bytes",
            u64::from(len),
            Limits::default().max_input_bytes,
        ) {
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

#[unsafe(no_mangle)]
pub extern "C" fn export_markdown() -> u32 {
    export_input(|input| {
        let limits = Limits::default();
        let content = content::extract_saved_values_bytes(input, &limits)
            .map_err(|error| error.to_string())?;
        let workbook = content.workbook();
        let status = extraction_status(&workbook.extraction_status)?;
        let markdown =
            export::markdown(workbook, None, &limits).map_err(|error| error.to_string())?;
        Ok((status, markdown.into_bytes()))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn export_workbook(include_charts: u32, max_output_bytes: u32) -> u32 {
    export_input(|input| {
        let include_charts = match include_charts {
            0 => false,
            1 => true,
            _ => return Err("include_charts must be 0 or 1".into()),
        };
        if !(1..=MAX_WORKBOOK_OUTPUT_BYTES).contains(&max_output_bytes) {
            return Err(format!(
                "max_output_bytes must be between 1 and {MAX_WORKBOOK_OUTPUT_BYTES}"
            ));
        }

        let workbook = extract::extract_bytes_with_options(
            input,
            &Limits::default(),
            ExtractOptions { include_charts },
        )
        .map_err(|error| error.to_string())?;
        let status = extraction_status(&workbook.extraction_status)?;
        let json = query::bounded_json(&workbook, u64::from(max_output_bytes))
            .map_err(|error| error.message)?;
        Ok((status, json))
    })
}

fn export_input(export: impl FnOnce(Vec<u8>) -> Result<(Status, Vec<u8>), String>) -> u32 {
    let input = BUFFERS.with_borrow_mut(|buffers| buffers.input.take());
    let result = input
        .ok_or_else(|| "missing workbook input".into())
        .and_then(export);
    let (status, output) = match result {
        Ok(result) => result,
        Err(error) => (Status::Error, error.into_bytes()),
    };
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

// Output remains valid until the next input_buffer or export call.
#[unsafe(no_mangle)]
pub extern "C" fn output_ptr() -> *const u8 {
    BUFFERS.with_borrow(|buffers| buffers.output.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn output_len() -> usize {
    BUFFERS.with_borrow(|buffers| buffers.output.len())
}
