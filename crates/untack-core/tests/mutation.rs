//! Deterministic malformed-input smoke checks, inspired by AnyDoc's mutation
//! testing strategy. Independently implemented; no upstream source copied.
use untack_core::{extract::extract_bytes, limits::Limits};

#[test]
fn mutated_synthetic_packages_return_results_without_panicking() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/synthetic");
    let mut paths: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .map(|p| p.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "cell"))
        .collect();
    paths.sort();
    let limits = Limits {
        max_processing_millis: 2000,
        max_cells: 10_000,
        max_expanded_bytes: 4 * 1024 * 1024,
        max_xml_nodes: 50_000,
        ..Limits::default()
    };
    for path in paths {
        let original = std::fs::read(&path).unwrap();
        for step in 0..16 {
            let mut bytes = original.clone();
            let index = step * bytes.len() / 16;
            bytes[index] ^= 0xA5;
            if step % 3 == 0 {
                bytes.truncate(index);
            }
            // Typed failures are expected; panics fail the test automatically.
            let _ = extract_bytes(bytes, &limits);
        }
    }
}
