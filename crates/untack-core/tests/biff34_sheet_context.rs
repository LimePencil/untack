//! Authored cases from the Excel 4 SDK's BIFF3/4 context and link-table layouts.
use sha2::{Digest, Sha256};
use untack_core::{extract::extract_bytes, limits::Limits, model::CellValue};

fn record(id: u16, data: &[u8]) -> Vec<u8> {
    [
        id.to_le_bytes().to_vec(),
        (data.len() as u16).to_le_bytes().to_vec(),
        data.to_vec(),
    ]
    .concat()
}
fn scoped(index: u16, operand: &[u8]) -> Vec<u8> {
    [
        vec![0x1a, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc],
        index.to_le_bytes().to_vec(),
        vec![0, 0],
        operand.to_vec(),
        vec![0x1b, 0, 0, 0, 0],
    ]
    .concat()
}
fn name_token(index: u16) -> Vec<u8> {
    [vec![0x43], index.to_le_bytes().to_vec(), vec![0; 8]].concat()
}
fn link(name: &[u8]) -> Vec<u8> {
    record(0x17, &[vec![name.len() as u8], name.to_vec()].concat())
}
fn external_name(name: &[u8]) -> Vec<u8> {
    record(
        0x223,
        &[vec![0, 0, name.len() as u8], name.to_vec()].concat(),
    )
}
fn external_definition(name: &[u8], flags: u16, tokens: &[u8]) -> Vec<u8> {
    record(
        0x223,
        &[
            flags.to_le_bytes().to_vec(),
            vec![name.len() as u8],
            name.to_vec(),
            (tokens.len() as u16).to_le_bytes().to_vec(),
            tokens.to_vec(),
        ]
        .concat(),
    )
}
fn hidden_definition(name: &[u8], tokens: &[u8]) -> Vec<u8> {
    let mut record = defined_name(name, tokens);
    record[4] = 1;
    record
}
fn defined_name(name: &[u8], tokens: &[u8]) -> Vec<u8> {
    record(
        0x218,
        &[
            vec![0, 0, 0, name.len() as u8],
            (tokens.len() as u16).to_le_bytes().to_vec(),
            name.to_vec(),
            tokens.to_vec(),
        ]
        .concat(),
    )
}
fn formula(version: u8, row: u16, tokens: &[u8]) -> Vec<u8> {
    record(
        if version == 3 { 0x206 } else { 0x406 },
        &[
            row.to_le_bytes().to_vec(),
            vec![0; 4],
            123.5f64.to_le_bytes().to_vec(),
            vec![0; 2],
            (tokens.len() as u16).to_le_bytes().to_vec(),
            tokens.to_vec(),
        ]
        .concat(),
    )
}
fn workbook(version: u8, body: &[Vec<u8>]) -> Vec<u8> {
    [
        record(if version == 3 { 0x209 } else { 0x409 }, &[0, 0, 0x10, 0]),
        record(0x42, &1252u16.to_le_bytes()),
        body.concat(),
        record(10, &[]),
    ]
    .concat()
}

#[test]
fn biff34_external_and_self_contexts_preserve_source_tokens_and_caches() {
    for version in [3, 4] {
        let name = scoped(1, &name_token(1));
        let cell = scoped(1, &[0x24, 0, 0, 0]);
        let source = workbook(
            version,
            &[
                link(b"Book.xls"),
                external_name(b"Rate"),
                link(b"\x02"),
                defined_name(b"Collision", &[0x1e, 9, 0]),
                defined_name(b"ExternalCell", &cell),
                defined_name(b"SelfCell", &scoped(2, &[0x24, 0, 0, 0])),
                formula(version, 0, &name),
                formula(version, 1, &cell),
            ],
        );
        let book = extract_bytes(source.clone(), &Limits::default()).unwrap();
        assert_eq!(
            book.source.sha256.to_string(),
            hex::encode(Sha256::digest(&source))
        );
        for (stored, tokens, expected) in [
            (&book.sheets[0].cells[0], &name, "'Book.xls'!Rate"),
            (&book.sheets[0].cells[1], &cell, "'Book.xls'!$A$1"),
        ] {
            let f = stored.formula.as_ref().unwrap();
            assert_eq!(f.derived_expression_text(), Some(expected));
            assert_eq!(f.cache.value, Some(CellValue::Number(123.5)));
            assert_eq!(f.attributes["binary_tokens_hex"], hex::encode(tokens));
            let evidence = stored.binary_source.as_ref().unwrap();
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
            book.defined_names[2].attributes["derived_expression"],
            "'Sheet 1'!$A$1"
        );
    }
}

#[test]
fn biff4_bound_document_encoding_is_version_specific_and_quotes_saved_names() {
    for version in [3, 4] {
        let source = workbook(
            version,
            &[
                link(b"\x01\x09O'Brien"),
                external_name(b"Rate"),
                formula(version, 0, &scoped(1, &name_token(1))),
            ],
        );
        let book = extract_bytes(source, &Limits::default()).unwrap();
        assert_eq!(
            book.sheets[0].cells[0]
                .formula
                .as_ref()
                .unwrap()
                .derived_expression_text(),
            if version == 4 {
                Some("'O''Brien'!Rate")
            } else {
                None
            }
        );
        assert!(book.external_references.is_empty());
    }
}

#[test]
fn biff34_dde_and_invalid_scopes_preserve_saved_values_without_local_name_fallback() {
    for version in [3, 4] {
        let dde = scoped(1, &name_token(1));
        let missing = scoped(2, &name_token(1));
        let mut unclosed = scoped(1, &name_token(1));
        unclosed.truncate(unclosed.len() - 5);
        let source = workbook(
            version,
            &[
                link(b"excel\x03X:\\PATH\\BOOK.XLS"),
                external_name(b"R1C1:R2C2"),
                link(b"Other.xls"),
                defined_name(b"Collision", &[0x1e, 9, 0]),
                formula(version, 0, &dde),
                formula(version, 1, &missing),
                formula(version, 2, &unclosed),
            ],
        );
        let book = extract_bytes(source.clone(), &Limits::default()).unwrap();
        for (stored, tokens, expected) in [
            (
                &book.sheets[0].cells[0],
                &dde,
                Some("'excel'|'X:\\PATH\\BOOK.XLS'!'R1C1:R2C2'"),
            ),
            (&book.sheets[0].cells[1], &missing, None),
            (&book.sheets[0].cells[2], &unclosed, None),
        ] {
            let f = stored.formula.as_ref().unwrap();
            assert_eq!(f.derived_expression_text(), expected);
            assert_eq!(f.cache.value, Some(CellValue::Number(123.5)));
            assert_eq!(f.attributes["binary_tokens_hex"], hex::encode(tokens));
        }
        let limits = Limits {
            max_decoded_text_bytes: 1,
            ..Limits::default()
        };
        assert!(extract_bytes(source, &limits).is_err());
    }
}

#[test]
fn hidden_absolute_names_select_physical_local_external_and_explicit_self_tables() {
    for version in [3, 4] {
        let inputs = [
            name_token(1),
            name_token(2),
            scoped(1, &name_token(1)),
            scoped(1, &name_token(2)),
            scoped(2, &name_token(1)),
            scoped(2, &name_token(2)),
            scoped(2, &name_token(3)),
            scoped(3, &name_token(1)),
            scoped(4, &name_token(1)),
        ];
        let mut body = vec![
            link(b"\x02"),
            link(b"O'Brien.xls"),
            external_definition(b"\x01ALsaved", 0, &[0x2c, 6, 0, 2]),
            external_definition(b"\x01AMsaved", 0, &[0x2d, 2, 0, 5, 0, 0, 1]),
            external_definition(&[6], 1, &[0x2d, 0, 0, 0xff, 0x3f, 4, 4]),
            link(b"\x02"),
            external_name(b"ExternalOrder"),
            link(b"Missing.xls"),
            defined_name(b"LocalRate", &[0x1e, 9, 0]),
            hidden_definition(b"\x01ALlocal", &[0x2c, 8, 0, 3]),
        ];
        body.extend(
            inputs
                .iter()
                .enumerate()
                .map(|(i, t)| formula(version, i as u16, t)),
        );
        let source = workbook(version, &body);
        let book = extract_bytes(source.clone(), &Limits::default()).unwrap();
        let expected = [
            Some("LocalRate"),
            Some("$D$9"),
            Some("'Sheet 1'!LocalRate"),
            Some("'Sheet 1'!$D$9"),
            Some("'O''Brien.xls'!$C$7"),
            Some("'O''Brien.xls'!$A$3:$B$6"),
            Some("'O''Brien.xls'!$E$1:$E$16384"),
            Some("'Sheet 1'!ExternalOrder"),
            None,
        ];
        for ((cell, tokens), expected) in book.sheets[0].cells.iter().zip(inputs).zip(expected) {
            let f = cell.formula.as_ref().unwrap();
            assert_eq!(f.derived_expression_text(), expected, "{}", cell.address);
            assert_eq!(f.attributes["binary_tokens_hex"], hex::encode(tokens));
            assert_eq!(f.cache.value, Some(CellValue::Number(123.5)));
        }
        assert_eq!(
            book.source.sha256.to_string(),
            hex::encode(Sha256::digest(source))
        );
        assert_eq!(book.defined_names[1].name, "\u{1}ALlocal");
    }
}

#[test]
fn unsupported_name_definitions_keep_indices_and_do_not_use_caller_or_cached_values() {
    for version in [3, 4] {
        let mut short = external_definition(b"\x01ALshort", 0, &[0x2c, 3, 0, 1]);
        short.pop();
        let size = (short.len() - 4) as u16;
        short[2..4].copy_from_slice(&size.to_le_bytes());
        let mut trailing = external_definition(b"\x01ALextra", 0, &[0x2c, 3, 0, 1]);
        trailing.push(0);
        let size = (trailing.len() - 4) as u16;
        trailing[2..4].copy_from_slice(&size.to_le_bytes());
        let mut body = vec![
            link(b"Book.xls"),
            external_definition(b"\x01ALrelative", 0, &[0x2c, 3, 0xc0, 1]),
            external_definition(b"\x01ALexpression", 0, &[0x1e, 7, 0]),
            short,
            trailing,
            external_definition(b"\x01ALflags", 2, &[0x2c, 3, 0, 1]),
            external_definition(b"\x01ALvalid", 0, &[0x2c, 3, 0, 1]),
            link(b"excel\x03Topic"),
            external_definition(b"\x01ALdde", 0, &[0x2c, 3, 0, 1]),
            link(b"\x02"),
            hidden_definition(b"\x01ALrelative", &[0x2c, 3, 0xc0, 1]),
        ];
        let mut tokens: Vec<_> = (1..=7).map(|i| scoped(1, &name_token(i))).collect();
        tokens.extend([
            scoped(2, &name_token(1)),
            scoped(3, &name_token(1)),
            name_token(1),
        ]);
        body.extend(
            tokens
                .iter()
                .enumerate()
                .map(|(i, t)| formula(version, i as u16, t)),
        );
        let book = extract_bytes(workbook(version, &body), &Limits::default()).unwrap();
        for (index, cell) in book.sheets[0].cells.iter().enumerate() {
            let f = cell.formula.as_ref().unwrap();
            assert_eq!(
                f.derived_expression_text(),
                (index == 5).then_some("'Book.xls'!$B$4")
            );
            assert_eq!(f.cache.value, Some(CellValue::Number(123.5)));
            assert_eq!(
                f.attributes["binary_tokens_hex"],
                hex::encode(&tokens[index])
            );
        }
    }
}

#[test]
fn deleted_name_references_remain_errors_and_hidden_references_cannot_be_called_as_udfs() {
    for version in [3, 4] {
        let call = [scoped(1, &name_token(1)), vec![0x22, 1, 0xff, 0]].concat();
        let source = workbook(
            version,
            &[
                link(b"Book.xls"),
                external_definition(b"\x01ALdeleted", 0, &[0x2a, 0xff, 0xff, 0xff]),
                external_definition(b"\x01ALarea", 0, &[0x2b, 0, 0, 0, 0, 0, 0]),
                formula(version, 0, &scoped(1, &name_token(1))),
                formula(version, 1, &scoped(1, &name_token(2))),
                formula(version, 2, &call),
            ],
        );
        let book = extract_bytes(source, &Limits::default()).unwrap();
        for (cell, expected) in book.sheets[0].cells.iter().zip([
            Some("'Book.xls'!#REF!"),
            Some("'Book.xls'!#REF!"),
            None,
        ]) {
            assert_eq!(
                cell.formula.as_ref().unwrap().derived_expression_text(),
                expected
            );
        }
    }
}
