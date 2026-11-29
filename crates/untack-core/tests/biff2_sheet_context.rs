//! Authored BIFF2 cases derived from Microsoft's 18-Feb-1988 format document.
//! They establish decoder behavior, not coverage of original BIFF3/4 files.
use sha2::{Digest, Sha256};
use untack_core::{extract::extract_bytes, limits::Limits, model::CellValue};

fn record(id: u16, payload: &[u8]) -> Vec<u8> {
    [
        id.to_le_bytes().to_vec(),
        (payload.len() as u16).to_le_bytes().to_vec(),
        payload.to_vec(),
    ]
    .concat()
}

fn formula(row: u16, tokens: &[u8]) -> Vec<u8> {
    let mut payload = row.to_le_bytes().to_vec();
    payload.extend([0; 5]); // Column and three-byte BIFF2 cell attributes.
    payload.extend(123.5f64.to_le_bytes());
    payload.extend([0, tokens.len() as u8]);
    payload.extend(tokens);
    record(6, &payload)
}

fn defined_name(name: &[u8], tokens: &[u8]) -> Vec<u8> {
    let mut payload = vec![0, 0, 0, name.len() as u8, tokens.len() as u8];
    payload.extend(name);
    payload.extend(tokens);
    payload.push(tokens.len() as u8);
    record(0x18, &payload)
}

fn scoped(index: u16, operand: &[u8]) -> Vec<u8> {
    let mut tokens = vec![0x1a, 0, 0, 0, 0];
    tokens.extend(index.to_le_bytes());
    tokens.push(0);
    tokens.extend(operand);
    tokens.extend([0x1b, 0, 0, 0]);
    tokens
}

fn workbook(body: &[Vec<u8>]) -> Vec<u8> {
    [
        record(9, &[0, 0, 0x10, 0]),
        record(0x42, &1252u16.to_le_bytes()),
        body.concat(),
        record(10, &[]),
    ]
    .concat()
}

#[test]
fn biff2_name_definitions_use_one_byte_lengths_and_keep_local_and_external_indices() {
    let mut hidden = defined_name(b"\x01ALlocal", &[0x2c, 8, 0, 3]);
    hidden[4] = 1;
    let local = [0x43, 1, 0, 0, 0, 0, 0, 0];
    let hidden_token = [0x43, 2, 0, 0, 0, 0, 0, 0];
    let source = workbook(&[
        record(0x17, b"\x08Book.xls"),
        record(0x23, b"\x08\x01ALsaved\x04\x2c\x06\x00\x02"),
        // A two-byte length is not the BIFF2 formula framing.
        record(0x23, b"\x08\x01ALwrong\x04\x00\x2c\x06\x00\x02"),
        record(0x17, b"\x01\x02"),
        defined_name(b"LocalRate", &[0x1e, 9, 0]),
        hidden,
        formula(0, &local),
        formula(1, &scoped(1, &local)),
        formula(2, &scoped(1, &hidden_token)),
        formula(3, &scoped(2, &hidden_token)),
    ]);
    let book = extract_bytes(source, &Limits::default()).unwrap();
    let name = &book.defined_names[0];
    assert_eq!(name.attributes["binary_extra_hex"], "03");
    assert_eq!(name.attributes["derived_expression"], "9");
    assert_eq!(name.attributes["binary_formula_extra_bytes_used"], "0");
    for (cell, expected) in book.sheets[0].cells.iter().zip([
        Some("LocalRate"),
        Some("'Book.xls'!$C$7"),
        None,
        Some("'Sheet 1'!$D$9"),
    ]) {
        let f = cell.formula.as_ref().unwrap();
        assert_eq!(f.derived_expression_text(), expected);
        assert_eq!(f.cache.value, Some(CellValue::Number(123.5)));
    }
}

#[test]
fn biff2_names_require_the_duplicate_formula_size() {
    let name = defined_name(b"Rate", &[0x1e, 9, 0]);
    let mut missing = name.clone();
    missing.pop();
    let payload_len = (missing.len() - 4) as u16;
    missing[2..4].copy_from_slice(&payload_len.to_le_bytes());
    let mut mismatched = name;
    *mismatched.last_mut().unwrap() = 4;

    for (name, message) in [
        (missing, "missing BIFF2 NAME duplicate formula size"),
        (mismatched, "BIFF2 NAME duplicate formula size mismatch"),
    ] {
        let error = extract_bytes(workbook(&[name]), &Limits::default()).unwrap_err();
        assert!(error.to_string().contains(message), "{error}");
    }
}

#[test]
fn external_names_and_cells_decode_without_changing_saved_evidence() {
    let external_name = scoped(1, &[0x43, 1, 0, 0, 0, 0, 0, 0]);
    let external_cell = scoped(1, &[0x24, 0, 0, 0]);
    let source = workbook(&[
        record(0x17, b"\x08Book.xls"),
        record(0x23, b"\x04Rate"),
        record(0x17, b"\x01\x02"),
        defined_name(b"LocalCollision", &[0x1e, 9, 0]),
        defined_name(b"ExternalCell", &external_cell),
        defined_name(b"SelfCell", &scoped(2, &[0x24, 0, 0, 0])),
        formula(0, &external_name),
        formula(1, &external_cell),
    ]);
    let book = extract_bytes(source.clone(), &Limits::default()).unwrap();
    assert_eq!(
        book.source.sha256.to_string(),
        hex::encode(Sha256::digest(&source))
    );
    for (cell, tokens, expected) in [
        (&book.sheets[0].cells[0], &external_name, "'Book.xls'!Rate"),
        (&book.sheets[0].cells[1], &external_cell, "'Book.xls'!$A$1"),
    ] {
        let f = cell.formula.as_ref().unwrap();
        assert_eq!(f.derived_expression_text(), Some(expected));
        assert!(f.text.is_empty());
        assert_eq!(f.cache.value, Some(CellValue::Number(123.5)));
        assert_eq!(f.attributes["binary_tokens_hex"], hex::encode(tokens));
        let evidence = cell.binary_source.as_ref().unwrap();
        let bytes = hex::decode(&evidence.raw_hex).unwrap();
        assert_eq!(
            bytes,
            source[evidence.offset as usize..evidence.offset as usize + bytes.len()]
        );
    }
    assert_eq!(
        book.defined_names[1].attributes["derived_expression"],
        "'Book.xls'!$A$1"
    );
    assert_eq!(
        book.defined_names[1].attributes["binary_tokens_hex"],
        hex::encode(external_cell)
    );
    assert_eq!(
        book.defined_names[2].attributes["derived_expression"],
        "'Sheet 1'!$A$1"
    );
}

#[test]
fn unresolved_and_unclosed_scopes_keep_caches_and_tokens_without_local_name_fallback() {
    let missing_name = scoped(1, &[0x43, 1, 0, 0, 0, 0, 0, 0]);
    let mut unclosed = scoped(1, &[0x24, 0, 0, 0]);
    unclosed.truncate(unclosed.len() - 4);
    let source = workbook(&[
        record(0x17, b"\x08Book.xls"),
        defined_name(b"LocalCollision", &[0x1e, 9, 0]),
        formula(0, &missing_name),
        formula(1, &unclosed),
    ]);
    let book = extract_bytes(source, &Limits::default()).unwrap();
    for (cell, tokens) in book.sheets[0].cells.iter().zip([missing_name, unclosed]) {
        let f = cell.formula.as_ref().unwrap();
        assert!(f.derived_expression.is_none());
        assert_eq!(f.cache.value, Some(CellValue::Number(123.5)));
        assert_eq!(f.attributes["binary_tokens_hex"], hex::encode(tokens));
    }
}

#[test]
fn biff2_dde_topics_keep_literal_dos_punctuation_and_quote_item_text() {
    let tokens = scoped(1, &[0x43, 1, 0, 0, 0, 0, 0, 0]);
    for (identity, expected) in [
        (
            "excel\u{3}X:\\PATH\\BOOK.XLS",
            Some("'excel'|'X:\\PATH\\BOOK.XLS'!'R1C1:R2C2'"),
        ),
        (
            "excel\u{3}O'Brien.xls",
            Some("'excel'|'O''Brien.xls'!'R1C1:R2C2'"),
        ),
        ("\u{1}PATH\u{3}BOOK.XLS", None),
        ("excel\u{3}topic\u{3}extra", None),
        ("\u{3}topic", None),
        ("excel\u{3}", None),
    ] {
        let mut link = vec![identity.len() as u8];
        link.extend(identity.as_bytes());
        let source = workbook(&[
            record(0x17, &link),
            record(0x23, b"\x09R1C1:R2C2"),
            formula(0, &tokens),
        ]);
        let book = extract_bytes(source, &Limits::default()).unwrap();
        let f = book.sheets[0].cells[0].formula.as_ref().unwrap();
        // An encoded workbook path cannot turn a colon-containing name into DDE.
        assert_eq!(f.derived_expression_text(), expected, "{identity:?}");
        assert_eq!(f.cache.value, Some(CellValue::Number(123.5)));
    }
}
