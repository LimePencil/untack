use sha2::{Digest, Sha256};
use std::{
    io::{Cursor, Read, Write},
    path::PathBuf,
    sync::OnceLock,
};
use untack_core::{
    encryption, extract,
    limits::Limits,
    package::{PackageError, PackageFormat},
    password,
};

const TEST_PASSWORD: &str = "synthetic-test-password";

fn plain() -> Vec<u8> {
    std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/synthetic/cell-semantics.cell"),
    )
    .unwrap()
}

fn agile() -> &'static Vec<u8> {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES.get_or_init(|| msoffice_crypto::encrypt_ooxml(&plain(), TEST_PASSWORD).unwrap())
}

fn rewrite_stream(bytes: &[u8], name: &str, transform: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut compound = cfb::CompoundFile::open(Cursor::new(bytes.to_vec())).unwrap();
    let mut data = Vec::new();
    compound
        .open_stream(name)
        .unwrap()
        .read_to_end(&mut data)
        .unwrap();
    transform(&mut data);
    let mut output = compound.create_stream(name).unwrap();
    output.write_all(&data).unwrap();
    drop(output);
    compound.into_inner().into_inner()
}

#[test]
fn agile_and_standard_extract_with_original_identity_and_saved_formula_caches() {
    let mut encrypted = vec![agile().clone()];
    encrypted.push(msoffice_crypto::encrypt_ooxml_standard(&plain(), TEST_PASSWORD).unwrap());
    let expected = untack_core::extract::extract_bytes(plain(), &Limits::default()).unwrap();
    for bytes in encrypted {
        assert_eq!(
            encryption::decrypt_bytes(&bytes, TEST_PASSWORD, &Limits::default()).unwrap(),
            plain()
        );
        let hash = hex::encode(Sha256::digest(&bytes));
        let workbook =
            password::extract_bytes(bytes.clone(), TEST_PASSWORD, &Limits::default()).unwrap();
        assert_eq!(workbook.source.sha256.as_str(), hash);
        assert_eq!(workbook.source.size_bytes, bytes.len() as u64);
        let mut actual_sheets = serde_json::to_value(&workbook.sheets).unwrap();
        let mut expected_sheets = serde_json::to_value(&expected.sheets).unwrap();
        clear_source_hashes(&mut actual_sheets);
        clear_source_hashes(&mut expected_sheets);
        assert_eq!(actual_sheets, expected_sheets);
        assert!(
            workbook
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "decrypted_input")
        );
        let json = serde_json::to_value(&workbook).unwrap();
        assert!(!json.to_string().contains(TEST_PASSWORD));
        assert_source_hashes(&json, &hash);
        let saved =
            password::extract_saved_values_bytes(bytes.clone(), TEST_PASSWORD, &Limits::default())
                .unwrap();
        assert_eq!(saved.source, workbook.source);
        assert_eq!(saved.diagnostics, workbook.diagnostics);
        assert!(saved.extractor.backend.ends_with("-saved-values"));
        assert_source_hashes(&serde_json::to_value(&saved).unwrap(), &hash);
        assert_eq!(
            untack_core::export::markdown(&saved, None, &Limits::default()).unwrap(),
            untack_core::export::markdown(&workbook, None, &Limits::default()).unwrap()
        );
        assert!(
            password::extract_saved_values_bytes(
                bytes.clone(),
                "incorrect-synthetic-password",
                &Limits::default(),
            )
            .is_err()
        );
        let error =
            password::extract_bytes(bytes, "incorrect-synthetic-password", &Limits::default())
                .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("supplied password does not match")
        );
    }
}

fn assert_source_hashes(value: &serde_json::Value, hash: &str) {
    match value {
        serde_json::Value::Object(object) => {
            if let Some(actual) = object.get("file_hash") {
                assert_eq!(actual.as_str(), Some(hash));
            }
            for nested in object.values() {
                assert_source_hashes(nested, hash);
            }
        }
        serde_json::Value::Array(array) => {
            for nested in array {
                assert_source_hashes(nested, hash);
            }
        }
        _ => {}
    }
}

fn clear_source_hashes(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(object) => {
            if let Some(hash) = object.get_mut("file_hash") {
                *hash = serde_json::Value::Null;
            }
            for nested in object.values_mut() {
                clear_source_hashes(nested);
            }
        }
        serde_json::Value::Array(array) => {
            for nested in array {
                clear_source_hashes(nested);
            }
        }
        _ => {}
    }
}

#[test]
fn certificate_key_cannot_hide_the_password_iteration_count() {
    let modified = rewrite_stream(agile(), "/EncryptionInfo", |bytes| {
        let xml = std::str::from_utf8(&bytes[8..]).unwrap();
        let position = xml.find("</keyEncryptors>").unwrap();
        let certificate = r#"<keyEncryptor uri="http://schemas.microsoft.com/office/2006/keyEncryptor/certificate"><c:encryptedKey xmlns:c="http://schemas.microsoft.com/office/2006/keyEncryptor/certificate" spinCount="0" X509Certificate="AA=="/></keyEncryptor>"#;
        let mut xml = xml.to_owned();
        xml.insert_str(position, certificate);
        bytes.truncate(8);
        bytes.extend_from_slice(xml.as_bytes());
    });
    let limits = Limits {
        max_encryption_iterations: 1,
        ..Limits::default()
    };
    let error = encryption::decrypt_bytes(&modified, TEST_PASSWORD, &limits).unwrap_err();
    assert!(
        matches!(error, PackageError::Limit(ref error) if error.resource == "encryption iterations")
    );
}

#[test]
fn rejects_iteration_time_input_and_expansion_limits_before_password_checks() {
    let iterations = Limits {
        max_encryption_iterations: 99_999,
        ..Limits::default()
    };
    let error = encryption::decrypt_bytes(agile(), "incorrect-synthetic-password", &iterations)
        .unwrap_err();
    assert!(
        matches!(error, PackageError::Limit(ref error) if error.resource == "encryption iterations")
    );
    for limits in [
        Limits {
            max_input_bytes: 1,
            ..Limits::default()
        },
        Limits {
            max_expanded_bytes: 1,
            ..Limits::default()
        },
        Limits {
            max_processing_millis: 0,
            ..Limits::default()
        },
    ] {
        assert!(matches!(
            encryption::decrypt_bytes(agile(), TEST_PASSWORD, &limits),
            Err(PackageError::Limit(_))
        ));
    }
}

#[test]
fn rejects_encrypted_payload_tampering_and_missing_integrity() {
    let tampered = rewrite_stream(agile(), "/EncryptedPackage", |bytes| bytes[32] ^= 1);
    let error =
        encryption::decrypt_bytes(&tampered, TEST_PASSWORD, &Limits::default()).unwrap_err();
    assert!(error.to_string().contains("integrity"));
    let missing = rewrite_stream(agile(), "/EncryptionInfo", |bytes| {
        let text = std::str::from_utf8(&bytes[8..]).unwrap();
        let start = text.find("<dataIntegrity").unwrap();
        let end = start + text[start..].find("/>").unwrap() + 2;
        let mut xml = text.to_owned();
        xml.replace_range(start..end, "");
        bytes.truncate(8);
        bytes.extend_from_slice(xml.as_bytes());
    });
    assert!(encryption::decrypt_bytes(&missing, TEST_PASSWORD, &Limits::default()).is_err());
}

#[test]
fn rejects_declared_plaintext_size_before_key_derivation() {
    let too_large = rewrite_stream(agile(), "/EncryptedPackage", |bytes| {
        bytes[..8].copy_from_slice(&u64::MAX.to_le_bytes())
    });
    let error = encryption::decrypt_bytes(
        &too_large,
        "incorrect-synthetic-password",
        &Limits::default(),
    )
    .unwrap_err();
    assert!(
        matches!(error, PackageError::Limit(ref error) if error.resource == "decrypted input bytes")
    );
}

#[test]
fn explicit_password_does_not_classify_clear_input_as_decrypted() {
    let error = encryption::decrypt_bytes(&plain(), TEST_PASSWORD, &Limits::default()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("does not declare workbook encryption")
    );
}

#[test]
fn zero_length_writeprotect_before_filepass_keeps_rc4_offsets_and_original_header() {
    // Independent msoffcrypto-tool 6.0.0 DocumentRC4 vector: salt 00..0f,
    // verifier 10..1f, explicit synthetic password. Every clear record header,
    // BOF body and BOUNDSHEET offset was restored after encrypting the stream.
    let cipher = hex::decode("0908100000060500bb0dcc070000000006000000860000002f003600010001000100000102030405060708090a0b0c0d0e0fbcabb147bb71c9e13e3d3fd4917310a4cbde030f33bc06c03133261995bdc1618500090063000000e911c96d4a0a0000000908100000061000bb0dcc07000000000600000003020e00f886605c74bc3431f980db61abbb06001d001bb1288f5b5548e8cb2392dcb83d7063a840717b6765885085072f29100a000000").unwrap();
    let wrap = |stream: &[u8]| {
        let mut container = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        container
            .create_stream("/Workbook")
            .unwrap()
            .write_all(stream)
            .unwrap();
        container.into_inner().into_inner()
    };
    let input = wrap(&cipher);
    let decrypted = encryption::decrypt_bytes(&input, "testpass", &Limits::default()).unwrap();
    let mut container = cfb::CompoundFile::open(Cursor::new(&decrypted)).unwrap();
    let mut plain = Vec::new();
    container
        .open_stream("/Workbook")
        .unwrap()
        .read_to_end(&mut plain)
        .unwrap();
    assert_eq!(
        hex::encode(Sha256::digest(&plain)),
        "48b48f914ec5957303dd8cd7ad51f8d8f6a2e9dc413aa6aa6887b5ea791601a7"
    );
    assert_eq!(&plain[20..24], &[0x86, 0, 0, 0]);
    let source_hash = hex::encode(Sha256::digest(&input));
    let workbook = password::extract_bytes(input, "testpass", &Limits::default()).unwrap();
    let expression = workbook.sheets[0].cells[1]
        .formula
        .as_ref()
        .unwrap()
        .derived_expression
        .as_ref()
        .unwrap();
    assert!(!expression.provenance.sources.is_empty());
    assert_source_hashes(&serde_json::to_value(&workbook).unwrap(), &source_hash);
    assert_eq!(
        workbook.sheets[0].cells[0].stored.value,
        Some(untack_core::model::CellValue::Number(42.5))
    );
    let mut nonempty = cipher;
    nonempty[22..24].copy_from_slice(&1u16.to_le_bytes());
    nonempty.insert(24, 0);
    let error =
        encryption::decrypt_bytes(&wrap(&nonempty), "testpass", &Limits::default()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("WRITEPROTECT before FILEPASS has a nonempty body")
    );
}

/// Original files and their passwords are acquired separately and never embedded.
/// The JSON manifest is [{"path":...,"password_env":...,"plain_workbook_sha256":...}].
/// Its expected Workbook/Book-stream digest must come from an independent decryptor.
#[test]
#[ignore = "requires separately acquired original encrypted files and environment credentials"]
fn original_encrypted_workbooks_match_independent_plaintext_and_preserve_provenance() {
    let manifest = std::env::var("UNTACK_ENCRYPTED_FIXTURES").unwrap();
    let fixtures: serde_json::Value =
        serde_json::from_slice(&std::fs::read(manifest).unwrap()).unwrap();
    for fixture in fixtures.as_array().unwrap() {
        let path = fixture["path"].as_str().unwrap();
        let secret = std::env::var(fixture["password_env"].as_str().unwrap()).unwrap();
        let bytes = std::fs::read(path).unwrap();
        let decrypted = encryption::decrypt_bytes(&bytes, &secret, &Limits::default()).unwrap();
        let digest = if decrypted.starts_with(b"PK") {
            hex::encode(Sha256::digest(&decrypted))
        } else {
            let mut cfb = cfb::CompoundFile::open(Cursor::new(&decrypted)).unwrap();
            let name = if cfb.exists("/Workbook") {
                "/Workbook"
            } else {
                "/Book"
            };
            let mut stream = Vec::new();
            cfb.open_stream(name)
                .unwrap()
                .read_to_end(&mut stream)
                .unwrap();
            hex::encode(Sha256::digest(&stream))
        };
        assert_eq!(
            digest,
            fixture["plain_workbook_sha256"].as_str().unwrap(),
            "{path}"
        );
        let workbook = password::extract_bytes(bytes.clone(), &secret, &Limits::default()).unwrap();
        let original_hash = hex::encode(Sha256::digest(&bytes));
        assert_eq!(workbook.source.sha256.as_str(), original_hash);
        assert_eq!(workbook.source.size_bytes, bytes.len() as u64);
        assert_source_hashes(&serde_json::to_value(&workbook).unwrap(), &original_hash);
        assert!(!workbook.sheets.is_empty());
        assert!(
            password::extract_bytes(bytes, "incorrect-synthetic-password", &Limits::default())
                .is_err()
        );
    }
}

#[test]
fn hancell_native_password_save_reports_its_unsupported_encryption() {
    let input = include_bytes!("../../../fixtures/hancell/protected-native.cell");
    let limits = Limits::default();
    for result in [
        extract::extract_bytes(input.to_vec(), &limits).map(|_| ()),
        encryption::decrypt_bytes(input, "caller argument", &limits).map(|_| ()),
    ] {
        assert!(
            matches!(&result, Err(PackageError::UnsupportedFormat {
                format: PackageFormat::Encrypted, reason,
            }) if reason.contains("HCellCrypto")),
            "{result:?}"
        );
    }
    let unrelated = rewrite_stream(input, "/HCellCrypto", |marker| marker[0] = 0);
    assert!(matches!(
        extract::extract_bytes(unrelated, &limits),
        Err(PackageError::UnsupportedFormat {
            format: PackageFormat::OleCompound,
            ..
        })
    ));
}
