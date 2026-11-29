//! Generated BIFF2 byte fixtures verify decoder dispatch, not original-file coverage.
use untack_core::{extract::extract_bytes, limits::Limits, model::CellValue};

fn record(id: u16, data: &[u8]) -> Vec<u8> {
    let mut out = id.to_le_bytes().to_vec();
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
    out
}

fn biff2(codepage: u16, text: &[u8]) -> Vec<u8> {
    let mut label = vec![0; 7];
    label.push(u8::try_from(text.len()).unwrap());
    label.extend_from_slice(text);
    [
        record(0x0009, &[0, 0, 0x10, 0]),
        record(0x0042, &codepage.to_le_bytes()),
        record(0x0004, &label),
        record(0x000a, &[]),
    ]
    .concat()
}

#[test]
fn oem_codepages_decode_label_bytes_and_keep_exact_record_evidence() {
    for (codepage, bytes, expected) in [
        (437, &[0x80, 0x82][..], "Çé"),
        (737, &[0x80], "Α"),
        (775, &[0x80], "Ć"),
        (850, &[0x80, 0x82], "Çé"),
        (852, &[0xa5], "ą"),
        (855, &[0x80], "ђ"),
        (857, &[0x8d], "ı"),
        (860, &[0x80], "Ç"),
        (861, &[0x80], "Ç"),
        (862, &[0x80], "א"),
        (863, &[0x80], "Ç"),
        (864, &[0x25], "٪"),
        (865, &[0x80], "Ç"),
        (866, &[0x8f, 0xe0, 0xa8, 0xa2, 0xa5, 0xe2], "Привет"),
        (869, &[0x86], "Ά"),
    ] {
        let source = biff2(codepage, bytes);
        let book = extract_bytes(source.clone(), &Limits::default()).unwrap();
        let cell = &book.sheets[0].cells[0];
        assert_eq!(
            cell.stored.value,
            Some(CellValue::String(expected.into())),
            "codepage {codepage}"
        );
        let evidence = cell.binary_source.as_ref().unwrap();
        assert_eq!(evidence.record_id, 0x0004);
        assert_eq!(
            hex::decode(&evidence.raw_hex).unwrap(),
            source[evidence.offset as usize..evidence.offset as usize + 12 + bytes.len()]
        );
    }
}

#[test]
fn macintosh_codepages_use_published_numeric_page_mappings() {
    for (codepage, bytes, expected) in [
        (10006, &[0x9c, 0xaf][..], "\u{ad}\u{387}"),
        (10010, &[0xae, 0xaf], "ĂȘ"),
        (10029, &[0x81], "Ā"),
        (10079, &[0xbd, 0xdb], "Ω¤"),
        (10081, &[0xde, 0xdf], "Şş"),
        (10082, &[0xae, 0xaf], "ŽØ"),
    ] {
        let book = extract_bytes(biff2(codepage, bytes), &Limits::default()).unwrap();
        assert_eq!(
            book.sheets[0].cells[0].stored.value,
            Some(CellValue::String(expected.into())),
            "codepage {codepage}"
        );
    }
}

#[test]
fn undefined_declared_bytes_fail_without_replacement_or_codepage_guessing() {
    for (codepage, byte) in [
        (857, 0xd5),
        (864, 0x9b),
        (869, 0x80),
        (10006, 0xff),
        (10079, 0xf0),
        (10081, 0xf5),
    ] {
        let error = extract_bytes(biff2(codepage, &[byte]), &Limits::default())
            .unwrap_err()
            .to_string();
        assert!(error.contains("undefined byte"), "{codepage}: {error}");
        assert!(!error.contains('�'));
    }
}
