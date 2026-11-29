//! Original security fixtures are not ordinary workbook acceptance cases.
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use untack_core::{extract::extract_bytes, limits::Limits, package::PackageError, xml::XmlError};

#[test]
#[ignore = "requires separately acquired, hash-pinned Apache POI DTD fixtures"]
fn original_expansion_fixtures_are_rejected_without_poisoning_later_reads() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("docs/DTD_FIXTURE_AUDIT.json")).unwrap())
            .unwrap();
    let files = report["files"].as_array().unwrap();
    assert_eq!(files.len(), 4);
    for file in files {
        let path = root.join(file["path"].as_str().unwrap());
        let bytes = std::fs::read(&path).unwrap();
        let hash = hex::encode(Sha256::digest(&bytes));
        assert_eq!(hash, file["sha256"].as_str().unwrap());
        let error = extract_bytes(bytes, &Limits::default()).unwrap_err();
        assert!(
            matches!(error, PackageError::Xml(XmlError::Unsupported(ref reason))
                if reason == "DTDs and entity declarations are prohibited"),
            "{}: {error}",
            path.display()
        );
        assert_eq!(
            hex::encode(Sha256::digest(std::fs::read(path).unwrap())),
            hash
        );
    }
    let ordinary = std::fs::read(root.join("fixtures/synthetic/cell-semantics.cell")).unwrap();
    let workbook = extract_bytes(ordinary, &Limits::default()).unwrap();
    assert!(!workbook.sheets.is_empty());
    assert!(workbook.sheets.iter().any(|sheet| !sheet.cells.is_empty()));
}
