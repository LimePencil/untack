#![no_main]
use libfuzzer_sys::fuzz_target;
use untack_core::{
    content, export, extract,
    limits::Limits,
    query::{self, InspectRequest},
};
fuzz_target!(|data: &[u8]| {
    let limits = Limits {
        max_input_bytes: 1 << 20,
        max_expanded_bytes: 4 << 20,
        max_part_bytes: 2 << 20,
        max_xml_part_bytes: 2 << 20,
        max_xml_nodes: 20000,
        max_cells: 20000,
        max_binary_records: 20000,
        max_shared_strings: 10000,
        max_decoded_text_bytes: 4 << 20,
        max_output_bytes: 1 << 20,
        max_processing_millis: 200,
        ..Limits::default()
    };
    if data.len() > limits.max_input_bytes as usize {
        return;
    }
    if let Ok(workbook) = extract::extract_bytes(data.to_vec(), &limits) {
        let mut request = InspectRequest::default();
        request.options.max_output_bytes = limits.max_output_bytes;
        let _ = query::inspect(&workbook, &request, &limits);
        let _ = export::markdown(&workbook, None, &limits);
    }
    if let Ok(workbook) = content::extract_bytes(data.to_vec(), &limits) {
        let _ = export::markdown(workbook.workbook(), None, &limits);
    }
});
