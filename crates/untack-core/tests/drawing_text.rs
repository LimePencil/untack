use std::io::{Cursor, Read, Write};
use untack_core::{extract::extract_bytes, limits::Limits, model::CoverageStatus};

fn workbook_bytes(drawing_reference: &str, relationship: &str) -> Vec<u8> {
    let fixture = include_bytes!("../../../fixtures/synthetic/cell-semantics.cell");
    let mut archive = zip::ZipArchive::new(Cursor::new(fixture)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let name = part.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        part.read_to_end(&mut bytes).unwrap();
        if name == "xl/worksheets/sheet1.xml" {
            bytes = String::from_utf8(bytes)
                .unwrap()
                .replace("</worksheet>", &format!("{drawing_reference}</worksheet>"))
                .into_bytes();
        }
        output
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        output.write_all(&bytes).unwrap();
    }
    for (name, text) in [
        ("xl/worksheets/_rels/sheet1.xml.rels", format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{relationship}</Relationships>"#)),
        ("xl/drawings/drawing1.xml", r#"<x:wsDr xmlns:x="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><x:oneCellAnchor><x:from><x:col>1</x:col><x:row>2</x:row></x:from><x:sp macro="DoNotExecute"><x:txBody><a:p><a:r><a:t>실제 안내문</a:t></a:r></a:p></x:txBody></x:sp></x:oneCellAnchor></x:wsDr>"#.to_owned()),
    ] {
        output.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        output.write_all(text.as_bytes()).unwrap();
    }
    output.finish().unwrap().into_inner()
}

fn relation(kind: &str) -> String {
    format!(
        r#"<Relationship Id="draw" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="../drawings/drawing1.xml"/>"#
    )
}

#[test]
fn extracts_drawing_text_without_claiming_graphics_or_macro_support() {
    let book = extract_bytes(
        workbook_bytes(r#"<drawing r:id="draw"/>"#, &relation("drawing")),
        &Limits::default(),
    )
    .unwrap();
    let text = &book.sheets[0].drawing_text;
    assert_eq!(text.len(), 1);
    assert_eq!(text[0].paragraphs, ["실제 안내문"]);
    assert_eq!(text[0].anchor, Some("B3".parse().unwrap()));
    assert_eq!(text[0].source_part, "xl/drawings/drawing1.xml");
    assert_eq!(
        book.coverage
            .iter()
            .find(|c| c.feature == "drawing_text")
            .unwrap()
            .status,
        CoverageStatus::Extracted
    );
    assert_eq!(
        book.coverage
            .iter()
            .find(|c| c.feature == "drawings")
            .unwrap()
            .status,
        CoverageStatus::PresentButUnsupported
    );
    let content = untack_core::export::markdown(&book, None, &Limits::default()).unwrap();
    assert!(content.contains("실제 안내문"));
    assert!(!content.contains("drawing1.xml"));
    let view = untack_core::tables::export_table_html_document(
        &book,
        &book.sheets[0].id,
        "B3".parse().unwrap(),
        &untack_core::tables::MarkdownLimits::default(),
        untack_core::tables::FormulaView::SavedValues,
    )
    .unwrap();
    assert!(view.document.contains("실제 안내문"));
    assert!(view.document.contains("class=\"drawing-text\""));
}

#[test]
fn drawing_requires_a_real_internal_drawing_relationship() {
    for (reference, relationship, message) in [
        ("<drawing/>", relation("drawing"), "no relationship id"),
        (r#"<drawing r:id="missing"/>"#, relation("drawing"), "missing relationship"),
        (r#"<drawing r:id="draw"/>"#, relation("image"), "wrong relationship type"),
        (r#"<drawing r:id="draw"/>"#, r#"<Relationship Id="draw" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/drawing" Target="https://example.invalid/drawing.xml" TargetMode="External"/>"#.to_owned(), "external relationship"),
    ] {
        let error = extract_bytes(workbook_bytes(reference, &relationship), &Limits::default()).unwrap_err().to_string();
        assert!(error.contains(message), "{error}");
    }
}

#[test]
fn old_workbooks_omit_empty_drawing_text_and_remain_deserializable() {
    let book = extract_bytes(
        include_bytes!("../../../fixtures/synthetic/cell-semantics.cell").to_vec(),
        &Limits::default(),
    )
    .unwrap();
    let json = serde_json::to_value(&book).unwrap();
    assert!(json["sheets"][0].get("drawing_text").is_none());
    let decoded: untack_core::model::Workbook = serde_json::from_value(json).unwrap();
    assert!(decoded.sheets[0].drawing_text.is_empty());
}

fn replace_drawing(xml: &str) -> Vec<u8> {
    let bytes = workbook_bytes(r#"<drawing r:id="draw"/>"#, &relation("drawing"));
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut output = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let name = part.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        part.read_to_end(&mut bytes).unwrap();
        if name == "xl/drawings/drawing1.xml" {
            bytes = xml.as_bytes().to_vec();
        }
        output
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        output.write_all(&bytes).unwrap();
    }
    output.finish().unwrap().into_inner()
}

#[test]
fn chart_dependent_choices_use_fallback_text_without_claiming_chart_rendering() {
    for chart_ns in [
        "http://schemas.openxmlformats.org/drawingml/2006/chart",
        "http://purl.oclc.org/ooxml/drawingml/chart",
    ] {
        for fallback in [false, true] {
            let shape = |text| {
                format!(
                    r#"<x:oneCellAnchor><x:from><x:col>1</x:col><x:row>2</x:row></x:from><x:sp><x:txBody><a:p><a:r><a:t>{text}</a:t></a:r></a:p></x:txBody></x:sp></x:oneCellAnchor>"#
                )
            };
            let selected = if fallback {
                format!(
                    "<mc:Fallback>{}</mc:Fallback>",
                    shape("Saved fallback instructions")
                )
            } else {
                String::new()
            };
            let xml = format!(
                r#"<x:wsDr xmlns:x="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:c="{chart_ns}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:AlternateContent><mc:Choice Requires="c a">{}</mc:Choice>{selected}</mc:AlternateContent></x:wsDr>"#,
                shape("Requires chart support")
            );
            let book = extract_bytes(replace_drawing(&xml), &Limits::default()).unwrap();
            assert_eq!(book.sheets[0].drawing_text.len(), usize::from(fallback));
            if fallback {
                let text = &book.sheets[0].drawing_text[0];
                assert_eq!(text.paragraphs, ["Saved fallback instructions"]);
                assert_eq!(text.anchor, Some("B3".parse().unwrap()));
            }
            let markdown = untack_core::export::markdown(&book, None, &Limits::default()).unwrap();
            assert_eq!(markdown.contains("Saved fallback instructions"), fallback);
            assert!(!markdown.contains("Requires chart support"));
        }
    }
}

#[test]
fn hancell_binary_saves_keep_drawing_paragraphs_and_stored_picture() {
    let mut exported = Vec::new();
    for input in [
        &include_bytes!("../../../fixtures/hancell/drawings-native.cell")[..],
        &include_bytes!("../../../fixtures/hancell/drawings-biff8.xls")[..],
    ] {
        let book = extract_bytes(input.to_vec(), &Limits::default()).unwrap();
        let sheet = &book.sheets[0];
        assert_eq!(
            sheet
                .drawing_text
                .iter()
                .map(|drawing| drawing.paragraphs.as_slice())
                .collect::<Vec<_>>(),
            [
                &["Review note".to_owned(), "한글 🚀".to_owned()][..],
                &["Approved".to_owned(), "Second line".to_owned()][..],
                &["Hidden drawing content".to_owned()][..],
            ]
        );
        for (drawing, (name, anchor, hidden)) in sheet.drawing_text.iter().zip([
            ("Summary Box", "D3:E5", None),
            ("Budget Box", "F8:G10", None),
            ("Hidden Box", "D14:E16", Some(true)),
        ]) {
            assert_eq!(drawing.source_part, "Workbook");
            assert_eq!(drawing.name.as_deref(), Some(name));
            assert_eq!(drawing.anchor, Some(anchor.parse().unwrap()));
            assert_eq!(drawing.hidden, hidden);
        }
        let visible = untack_core::chunks::jsonl(
            &book,
            Some(&sheet.id),
            None,
            false,
            512,
            &Limits::default(),
        )
        .unwrap();
        let visible = String::from_utf8(visible).unwrap();
        assert!(visible.contains("Review note"));
        assert!(!visible.contains("Hidden drawing content"));
        assert_eq!(
            sheet
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.code == "legacy_drawing_text_source")
                .count(),
            3
        );
        assert_eq!(sheet.images.len(), 1);
        assert_eq!(sheet.images[0].anchor, Some("C20:C21".parse().unwrap()));
        assert_eq!(sheet.images[0].width_px, Some(17));
        assert_eq!(sheet.images[0].height_px, Some(13));
        assert!(book.coverage.iter().any(|coverage| {
            coverage.feature == "drawing_text" && coverage.status == CoverageStatus::Extracted
        }));
        exported.push(untack_core::export::markdown(&book, None, &Limits::default()).unwrap());
    }
    assert_eq!(exported[0], exported[1]);
    assert!(exported[0].contains("한글 🚀"));
}

#[test]
fn biff8_saved_drawing_paragraphs_count_toward_the_metadata_limit() {
    let input = include_bytes!("../../../fixtures/hancell/drawings-biff8.xls");
    let mut limits = Limits {
        max_metadata_items: 44,
        ..Limits::default()
    };
    let book = extract_bytes(input.to_vec(), &limits).unwrap();
    assert_eq!(
        book.sheets[0]
            .drawing_text
            .iter()
            .map(|drawing| drawing.paragraphs.len())
            .sum::<usize>(),
        5
    );
    limits.max_metadata_items -= 1;
    let error = extract_bytes(input.to_vec(), &limits).unwrap_err();
    assert!(error.to_string().contains("metadata items"));
}

#[test]
fn hancell_biff8_long_drawing_and_cell_note_keep_separate_text() {
    let book = extract_bytes(
        include_bytes!("../../../fixtures/hancell/drawings-long-biff8.xls").to_vec(),
        &Limits::default(),
    )
    .unwrap();
    let sheet = &book.sheets[0];
    let long = sheet
        .drawing_text
        .iter()
        .find(|drawing| drawing.name.as_deref() == Some("Long Box"))
        .unwrap();
    assert_eq!(long.anchor, Some("D24:E26".parse().unwrap()));
    assert_eq!(
        long.paragraphs,
        [
            format!("Start long{}", "한🚀x".repeat(2300)),
            "End long".into()
        ]
    );
    let note_cell = sheet
        .cells
        .iter()
        .find(|cell| cell.address.to_string() == "B2")
        .unwrap();
    assert_eq!(note_cell.comments.len(), 1);
    assert!(
        note_cell.comments[0]
            .text
            .ends_with("Cell note separate from drawings\n한글")
    );
    assert_eq!(sheet.drawing_text.len(), 6);
    assert_eq!(sheet.images.len(), 1);
}
