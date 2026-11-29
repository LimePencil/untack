#![cfg(all(target_arch = "wasm32", target_os = "wasi", target_env = "p1"))]

use std::{cell::RefCell, ptr};
use untack_core::{content, export, limits::Limits, model::ExtractionStatus};

struct Buffers {
    input: Option<Vec<u8>>,
    output: String,
}

thread_local! {
    static BUFFERS: RefCell<Buffers> = const {
        RefCell::new(Buffers { input: None, output: String::new() })
    };
}

#[repr(u32)]
enum Status {
    Complete = 0,
    Error = 1,
    Partial = 2,
}

// The host fills the returned slice of WASM memory before calling export_markdown.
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
            buffers.output = error.to_string();
            return ptr::null_mut();
        }

        let mut input = Vec::new();
        let len = len as usize;
        if let Err(error) = input.try_reserve_exact(len) {
            buffers.output = format!("could not allocate workbook input: {error}");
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
    let input = BUFFERS.with_borrow_mut(|buffers| buffers.input.take());
    let Some(input) = input else {
        BUFFERS.with_borrow_mut(|buffers| buffers.output = "missing workbook input".into());
        return Status::Error as u32;
    };
    let (status, output) = match render(input, &Limits::default()) {
        Ok(result) => result,
        Err(error) => (Status::Error, error),
    };
    BUFFERS.with_borrow_mut(|buffers| buffers.output = output);
    status as u32
}

fn render(input: Vec<u8>, limits: &Limits) -> Result<(Status, String), String> {
    let content =
        content::extract_saved_values_bytes(input, limits).map_err(|error| error.to_string())?;
    let workbook = content.workbook();
    let status = match workbook.extraction_status {
        ExtractionStatus::CompleteForSupportedScope => Status::Complete,
        ExtractionStatus::Partial => Status::Partial,
        ExtractionStatus::Unsupported => return Err("unsupported workbook".into()),
        ExtractionStatus::Failed => return Err("workbook extraction failed".into()),
    };
    let markdown = export::markdown(workbook, None, limits).map_err(|error| error.to_string())?;
    Ok((status, markdown))
}

// Output remains valid until the next input_buffer or export_markdown call.
#[unsafe(no_mangle)]
pub extern "C" fn output_ptr() -> *const u8 {
    BUFFERS.with_borrow(|buffers| buffers.output.as_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn output_len() -> usize {
    BUFFERS.with_borrow(|buffers| buffers.output.len())
}
