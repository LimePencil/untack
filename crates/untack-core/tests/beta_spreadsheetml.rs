use std::io::{Cursor, Write};
use untack_core::{
    extract::extract_bytes,
    limits::Limits,
    model::{CellValue, CoverageStatus, ExtensionContentKind},
    xml::{BETA2_SPREADSHEET_NS, BETA2_TR_SPREADSHEET_NS},
};

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const BETA_DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/3/spreadsheetDrawing";

fn package(namespace: &str, drawing_namespace: &str, drawing_root: &str) -> Vec<u8> {
    let files = [
        ("[Content_Types].xml", r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#.into()),
        ("_rels/.rels", format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="b" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#)),
        ("xl/workbook.xml", format!(r#"<workbook xmlns="{namespace}" xmlns:r="{REL}"><sheets><sheet name="Original" sheetId="1" r:id="s"/></sheets></workbook>"#)),
        ("xl/_rels/workbook.xml.rels", format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="s" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="t" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#)),
        ("xl/sharedStrings.xml", format!(r#"<sst xmlns="{namespace}"><si><r><rPr><b/></rPr><t>saved text</t></r></si></sst>"#)),
        ("xl/worksheets/sheet1.xml", format!(r#"<worksheet xmlns="{namespace}" xmlns:r="{REL}"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1"><f>6*7</f><v>42</v></c></row></sheetData><drawing r:id="d"/></worksheet>"#)),
        ("xl/worksheets/_rels/sheet1.xml.rels", format!(r#"<Relationships xmlns="{PACKAGE_REL}"><Relationship Id="d" Type="{REL}/drawing" Target="../drawings/drawing1.xml"/></Relationships>"#)),
        ("xl/drawings/drawing1.xml", format!(r#"<x:{drawing_root} xmlns:x="{drawing_namespace}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/3/main"><x:twoCellAnchor saved="yes"><x:sp><x:spPr><a:solidFill marker="discard-shape-color"/></x:spPr><x:txBody><a:p><a:r><a:rPr marker="discard-font"/><a:t>original drawing text</a:t></a:r></a:p></x:txBody></x:sp></x:twoCellAnchor></x:{drawing_root}>"#)),
    ];
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in files {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(text.as_bytes()).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn verified_beta_cells_and_full_drawing_source_survive_without_invented_layout() {
    for namespace in [BETA2_SPREADSHEET_NS, BETA2_TR_SPREADSHEET_NS] {
        let book =
            extract_bytes(package(namespace, BETA_DRAWING, "wsDr"), &Limits::default()).unwrap();
        let sheet = &book.sheets[0];
        assert_eq!(sheet.cells.len(), 2);
        assert_eq!(
            sheet.cells[0].stored.value,
            Some(CellValue::String("saved text".into()))
        );
        assert_eq!(
            sheet.cells[1].formula.as_ref().unwrap().cache.value,
            Some(CellValue::Number(42.))
        );
        assert_eq!(sheet.cells[1].formula.as_ref().unwrap().text, "6*7");
        assert!(sheet.drawing_text.is_empty());
        assert!(
            sheet
                .diagnostics
                .iter()
                .any(|entry| entry.code == "pre_release_drawingml")
        );
        let entry = book
            .extension_content
            .iter()
            .find(|entry| entry.source_part == "xl/drawings/drawing1.xml")
            .unwrap();
        assert_eq!(entry.source_element_index, 1);
        assert_eq!(entry.kind, ExtensionContentKind::Element);
        assert_eq!(entry.element.name.namespace.as_deref(), Some(BETA_DRAWING));
        let shape = &entry.element.children[0].children[0];
        let text = &shape.children[0].children[0].children[0].children[0];
        assert_eq!(text.text_segments[0].text, "original drawing text");
        assert!(
            !serde_json::to_string(&book.extension_content)
                .unwrap()
                .contains("discard-")
        );
        for feature in ["drawings", "extensions"] {
            assert_eq!(
                book.coverage
                    .iter()
                    .find(|entry| entry.feature == feature)
                    .unwrap()
                    .status,
                CoverageStatus::PresentButUnsupported
            );
        }
        for feature in ["drawing_metadata", "drawing_text"] {
            assert_ne!(
                book.coverage
                    .iter()
                    .find(|entry| entry.feature == feature)
                    .map(|entry| entry.status),
                Some(CoverageStatus::Extracted)
            );
        }
    }
}

#[test]
fn beta_drawing_fallback_does_not_admit_namespace_or_root_lookalikes() {
    for (namespace, root) in [
        (
            "http://schemas.openxmlformats.org/drawingml/2006/4/spreadsheetDrawing",
            "wsDr",
        ),
        (
            "http://schemas.openxmlformats.org/drawingml/2006/3/spreadsheetDrawing/extra",
            "wsDr",
        ),
        (BETA_DRAWING, "notWsDr"),
    ] {
        let error = extract_bytes(
            package(BETA2_SPREADSHEET_NS, namespace, root),
            &Limits::default(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("invalid worksheet drawing root"), "{error}");
    }
}
