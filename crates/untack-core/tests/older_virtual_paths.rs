//! Authored Excel 2–4 installation-relative link and BIFF4W ownership cases.
use sha2::{Digest, Sha256};
use untack_core::{
    extract::extract_bytes,
    limits::Limits,
    model::{CellValue, ExternalPathBase},
    query::{InspectRequest, inspect},
};

fn record(id: u16, payload: &[u8]) -> Vec<u8> {
    [
        id.to_le_bytes().to_vec(),
        (payload.len() as u16).to_le_bytes().to_vec(),
        payload.to_vec(),
    ]
    .concat()
}
fn link(encoded: &[u8]) -> Vec<u8> {
    record(
        0x17,
        &[vec![encoded.len() as u8], encoded.to_vec()].concat(),
    )
}
fn external_name(version: u8, name: &[u8]) -> Vec<u8> {
    record(
        if version == 2 { 0x23 } else { 0x223 },
        &[
            if version == 2 { vec![] } else { vec![0, 0] },
            vec![name.len() as u8],
            name.to_vec(),
        ]
        .concat(),
    )
}
fn scoped(version: u8, sheet: u16, operand: &[u8]) -> Vec<u8> {
    [
        vec![0x1a],
        vec![0; if version == 2 { 4 } else { 6 }],
        sheet.to_le_bytes().to_vec(),
        vec![0; if version == 2 { 1 } else { 2 }],
        operand.to_vec(),
        vec![0x1b],
        vec![0; if version == 2 { 3 } else { 4 }],
    ]
    .concat()
}
fn name_operand(version: u8) -> Vec<u8> {
    [vec![0x43, 1, 0], vec![0; if version == 2 { 5 } else { 8 }]].concat()
}
fn defined_name(version: u8, tokens: &[u8]) -> Vec<u8> {
    record(
        if version == 2 { 0x18 } else { 0x218 },
        &[
            vec![0, 0, 0, 5],
            if version == 2 {
                vec![tokens.len() as u8]
            } else {
                (tokens.len() as u16).to_le_bytes().to_vec()
            },
            b"Local".to_vec(),
            tokens.to_vec(),
            if version == 2 {
                vec![tokens.len() as u8]
            } else {
                vec![]
            },
        ]
        .concat(),
    )
}
fn formula(version: u8, row: u16, tokens: &[u8]) -> Vec<u8> {
    record(
        match version {
            2 => 6,
            3 => 0x206,
            _ => 0x406,
        },
        &[
            row.to_le_bytes().to_vec(),
            vec![0; if version == 2 { 5 } else { 4 }],
            42.5f64.to_le_bytes().to_vec(),
            vec![0; if version == 2 { 1 } else { 2 }],
            if version == 2 {
                vec![tokens.len() as u8]
            } else {
                (tokens.len() as u16).to_le_bytes().to_vec()
            },
            tokens.to_vec(),
        ]
        .concat(),
    )
}
fn stream(version: u8, kind: u16, body: &[Vec<u8>]) -> Vec<u8> {
    [
        record(
            match version {
                2 => 9,
                3 => 0x209,
                _ => 0x409,
            },
            &[vec![0, 0], kind.to_le_bytes().to_vec()].concat(),
        ),
        record(0x42, &1252u16.to_le_bytes()),
        body.concat(),
        record(10, &[]),
    ]
    .concat()
}

#[test]
fn older_virtual_names_and_cells_use_final_reference_indices_without_inventing_a_directory() {
    for version in [2, 3, 4] {
        for (marker, base) in [
            (6, ExternalPathBase::Startup),
            (7, ExternalPathBase::AlternateStartup),
            (8, ExternalPathBase::Library),
        ] {
            let encoded = [vec![1, marker], b"Analyse\x03Addon's.xla".to_vec()].concat();
            let tokens = scoped(version, 4, &name_operand(version));
            let cell_tokens = scoped(version, 4, &[0x24, 0, 0, 0]);
            let bytes = stream(
                version,
                0x10,
                &[
                    link(b"\x02"),
                    link(b":"),
                    external_name(version, b"ADDIN"),
                    link(b"ordinary.xls"),
                    link(&encoded),
                    external_name(version, b"Rate"),
                    defined_name(version, &tokens),
                    formula(version, 0, &tokens),
                    formula(version, 1, &cell_tokens),
                ],
            );
            let book = extract_bytes(bytes.clone(), &Limits::default()).unwrap();
            assert_eq!(
                book.source.sha256.to_string(),
                hex::encode(Sha256::digest(&bytes))
            );
            // Global name and worksheet passes retain separate physical observations.
            assert_eq!(book.external_references.len(), 4);
            for index in [2, 4] {
                let r = &book.external_references[index - 1];
                assert_eq!(r.formula_index, Some(index));
                assert!(r.target.is_none());
                let path = r.virtual_path.as_ref().unwrap();
                assert_eq!(path.base, base);
                assert_eq!(path.relative_path, "Analyse\\Addon's.xla");
            }
            assert_eq!(
                book.defined_names[0].attributes["derived_expression"],
                "[2]!Rate"
            );
            for ((cell, expected), tokens) in book.sheets[0]
                .cells
                .iter()
                .zip(["[4]!Rate", "'[4]'!$A$1"])
                .zip([tokens, cell_tokens])
            {
                let f = cell.formula.as_ref().unwrap();
                assert_eq!(f.derived_expression_text(), Some(expected));
                assert_eq!(f.cache.value, Some(CellValue::Number(42.5)));
                assert_eq!(f.attributes["binary_tokens_hex"], hex::encode(tokens));
                let source = cell.binary_source.as_ref().unwrap();
                let raw = hex::decode(&source.raw_hex).unwrap();
                assert_eq!(
                    bytes[source.offset as usize..source.offset as usize + raw.len()],
                    raw
                );
            }
            let page = serde_json::to_value(
                inspect(&book, &InspectRequest::default(), &Limits::default()).unwrap(),
            )
            .unwrap();
            assert!(
                page["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["kind"] == "external_reference"
                        && item["data"]["formula_index"] == 4
                        && item["data"]["virtual_path"]["relative_path"] == "Analyse\\Addon's.xla")
            );
            for limits in [
                Limits {
                    max_decoded_text_bytes: 1,
                    ..Limits::default()
                },
                Limits {
                    max_metadata_items: 1,
                    ..Limits::default()
                },
            ] {
                assert!(extract_bytes(bytes.clone(), &limits).is_err());
            }
        }
    }
}

#[test]
fn virtual_links_keep_explicit_sheet_qualification_and_malformed_paths_unresolved() {
    let tokens = scoped(4, 1, &name_operand(4));
    for (encoded, expected) in [
        (
            b"\x01\x08Dir\x03[Book.xlw]O'Brien".as_slice(),
            Some("'[2]O''Brien'!Rate"),
        ),
        (b"\x01\x08".as_slice(), None),
        (b"\x01\x08\x03Book.xla".as_slice(), None),
        (b"\x01\x08Dir\x03\x03Book.xla".as_slice(), None),
        (b"\x01\x08Dir\x03".as_slice(), None),
        (b"\x01\x08Book.xla\0".as_slice(), None),
        (b"\x01\x08[Book.xlw]Bad:Sheet".as_slice(), None),
        (b"\x01\x08[Book.xlw]".as_slice(), None),
        (b"\x01\x08[Book.xlw".as_slice(), None),
        (b"\x01\x0aBook.xla".as_slice(), None),
    ] {
        let bytes = stream(
            4,
            0x10,
            &[
                link(encoded),
                external_name(4, b"Rate"),
                formula(4, 0, &tokens),
            ],
        );
        let book = extract_bytes(bytes, &Limits::default()).unwrap();
        let f = book.sheets[0].cells[0].formula.as_ref().unwrap();
        assert_eq!(f.derived_expression_text(), expected);
        assert_eq!(f.cache.value, Some(CellValue::Number(42.5)));
        assert_eq!(
            book.external_references.len(),
            if expected.is_some() { 2 } else { 0 }
        );
    }
}

fn chart(path: &[u8]) -> Vec<u8> {
    stream(
        4,
        0x20,
        &[
            link(path),
            record(0x1003, &[3, 0, 1, 0, 1, 0, 1, 0]),
            record(0x1033, &[]),
            record(0x1004, &[1, 3, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]),
            record(0x1034, &[]),
        ],
    )
}
fn workspace(children: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut bytes = record(0x409, &[0, 0, 0, 1]);
    let offset_at = bytes.len() + 4;
    bytes.extend(record(0x8e, &[0; 4]));
    let at = bytes.len() as u32;
    bytes[offset_at..offset_at + 4].copy_from_slice(&at.to_le_bytes());
    for (name, child) in children {
        bytes.extend(record(
            0x8f,
            &[
                (child.len() as u32).to_le_bytes().to_vec(),
                vec![name.len() as u8],
                name.as_bytes().to_vec(),
            ]
            .concat(),
        ));
        bytes.extend(child);
    }
    bytes.extend(record(10, &[]));
    bytes
}

#[test]
fn embedded_documents_keep_reference_namespace_when_chart_tables_are_skipped() {
    let tokens = scoped(4, 2, &name_operand(4));
    let child = |path: &[u8], chart_path: &[u8]| {
        stream(
            4,
            0x10,
            &[
                link(b"ordinary.xls"),
                link(path),
                external_name(4, b"Rate"),
                defined_name(4, &tokens),
                formula(4, 0, &tokens),
                chart(chart_path),
            ],
        )
    };
    let bytes = workspace(&[
        ("First", child(b"\x01\x08First.xla", b"\x01\x06Chart1.xla")),
        (
            "Second",
            child(b"\x01\x07Second.xla", b"\x01\x08Chart2.xla"),
        ),
    ]);
    let book = extract_bytes(bytes.clone(), &Limits::default()).unwrap();
    assert_eq!(book.external_references.len(), 8);
    for (i, r) in book.external_references.iter().enumerate() {
        if r.virtual_path.is_some() {
            assert_eq!(r.formula_index, Some(i + 1));
        }
    }
    for (i, (name, cell)) in [("[2]!Rate", "[4]!Rate"), ("[6]!Rate", "[8]!Rate")]
        .into_iter()
        .enumerate()
    {
        assert_eq!(book.defined_names[i].attributes["derived_expression"], name);
        assert_eq!(
            book.sheets[i].cells[0]
                .formula
                .as_ref()
                .unwrap()
                .derived_expression_text(),
            Some(cell)
        );
    }
    assert_eq!(
        book.source.sha256.to_string(),
        hex::encode(Sha256::digest(bytes))
    );
}

#[test]
fn external_workspace_retains_virtual_paths_without_opening_documents_or_creating_cells() {
    let book = extract_bytes(
        stream(3, 0x100, &[link(b"\x01\x08DIAS\x03DIA.XLA")]),
        &Limits::default(),
    )
    .unwrap();
    assert!(book.sheets.is_empty());
    assert_eq!(book.external_references.len(), 1);
    assert_eq!(book.external_references[0].formula_index, Some(1));
    assert_eq!(
        book.external_references[0]
            .virtual_path
            .as_ref()
            .unwrap()
            .relative_path,
        "DIAS\\DIA.XLA"
    );
}
