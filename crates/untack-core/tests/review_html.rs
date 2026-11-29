//! Independent check of the HTML table layout, using parsed DOM spans.

use quick_xml::{Reader, events::Event};
use untack_core::{
    address::{CellAddress, CellRange},
    model::{
        Cell, CellValue, CoverageStatus, DetectedFormat, ExtractorInfo, FeatureCoverage, FileHash,
        MergedRange, RawValue, Sheet, SourceFile, StoredCell, Workbook,
    },
    tables::{MarkdownLimits, read_table_html},
};

#[test]
fn mixed_spans_reconstruct_every_coordinate_in_an_offset_range() {
    let requested: CellRange = "C2:G6".parse().unwrap();
    let mut workbook = Workbook::new(
        SourceFile {
            sha256: FileHash::parse(&"cd".repeat(32)).unwrap(),
            size_bytes: 1,
            file_name: None,
        },
        DetectedFormat::OoxmlSpreadsheet,
        ExtractorInfo {
            name: "independent-html-layout-test".into(),
            version: "test".into(),
            backend: "author-known".into(),
            backend_version: "test".into(),
        },
    );
    let mut sheet = Sheet::new(
        "sheet:1",
        "Offset mixed spans",
        0,
        "xl/worksheets/sheet1.xml",
    );
    for row in requested.start().row()..=requested.end().row() {
        for column in requested.start().column()..=requested.end().column() {
            let address = CellAddress::new(row, column).unwrap();
            sheet.cells.push(Cell::new(
                address,
                StoredCell {
                    raw_value: RawValue::Text(address.to_string()),
                    value: Some(CellValue::String(address.to_string())),
                    ..StoredCell::default()
                },
            ));
        }
    }
    sheet.merges = ["C2:D3", "F2:G2", "G4:G6", "D5:E6"]
        .map(|text| MergedRange::new(text.parse().unwrap()))
        .into();
    let mut coverage = FeatureCoverage::new("cells", CoverageStatus::Extracted);
    coverage.sheet_ids.push(sheet.id.clone());
    workbook.coverage.push(coverage);
    workbook.sheets.push(sheet);

    let result =
        read_table_html(&workbook, "sheet:1", requested, &MarkdownLimits::default()).unwrap();
    let body = result.html.split_once("<tbody>").unwrap().1;
    let body = body.split_once("</tbody>").unwrap().0;
    let mut reader = Reader::from_str(body);
    // Include the row-heading column in the browser's physical table grid.
    let mut occupied =
        vec![vec![None; requested.width() as usize + 1]; requested.height() as usize];
    let mut current_row = 0;
    let mut current_column = 0;
    let mut row_count = 0;
    loop {
        match reader.read_event().unwrap() {
            Event::Start(element) if element.name().as_ref() == "tr" => {
                current_row = row_count;
                current_column = 0;
                row_count += 1;
            }
            Event::Start(element) if element.name().as_ref() == "th" => {
                assert_eq!(current_column, 0, "row heading must precede the data cells");
                assert!(
                    occupied[current_row][0]
                        .replace("row heading".into())
                        .is_none()
                );
                current_column = 1;
            }
            Event::Start(element) if element.name().as_ref() == "td" => {
                // HTML places a cell into the next free slot in the current
                // row, skipping slots occupied by a previous row's rowspan.
                while occupied[current_row][current_column].is_some() {
                    current_column += 1;
                }
                let mut address = None;
                let mut rowspan = 1;
                let mut colspan = 1;
                for attribute in element.attributes() {
                    let attribute = attribute.unwrap();
                    let value = attribute.value.as_ref();
                    match attribute.key.as_ref() {
                        "data-address" => address = Some(value.to_owned()),
                        "rowspan" => rowspan = value.parse::<usize>().unwrap(),
                        "colspan" => colspan = value.parse::<usize>().unwrap(),
                        _ => {}
                    }
                }
                let address = address.expect("every table cell must cite its coordinate");
                let expected_address = CellAddress::new(
                    requested.start().row() + current_row as u32,
                    requested.start().column() + current_column as u32 - 1,
                )
                .unwrap();
                assert_eq!(address, expected_address.to_string());
                for row in occupied.iter_mut().skip(current_row).take(rowspan) {
                    for slot in row.iter_mut().skip(current_column).take(colspan) {
                        assert!(
                            slot.replace(address.clone()).is_none(),
                            "overlapping DOM cells"
                        );
                    }
                }
                assert!(current_row + rowspan <= requested.height() as usize);
                assert!(current_column + colspan <= requested.width() as usize + 1);
                current_column += colspan;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    assert_eq!(row_count, requested.height() as usize);
    assert_eq!(result.cell_sources.len(), requested.cell_count() as usize);
    let sheet = &workbook.sheets[0];
    let mut covered_count = 0;
    for (row_offset, row) in occupied.iter().enumerate() {
        assert_eq!(row[0].as_deref(), Some("row heading"));
        for (column_offset, owner) in row.iter().skip(1).enumerate() {
            let address = CellAddress::new(
                requested.start().row() + row_offset as u32,
                requested.start().column() + column_offset as u32,
            )
            .unwrap();
            let anchor = sheet
                .merges
                .iter()
                .find(|merge| merge.range.contains(address))
                .map_or(address, |merge| merge.anchor);
            assert_eq!(owner.as_deref(), Some(anchor.to_string().as_str()));
            if address != anchor {
                covered_count += 1;
                let preserved = result
                    .covered_cells
                    .iter()
                    .find(|covered| covered.source.range.start() == address)
                    .expect("a covered original record must remain available");
                assert_eq!(&preserved.cell, sheet.cell(address).unwrap());
                assert_eq!(preserved.anchor.range.start(), anchor);
            }
        }
    }
    assert_eq!(result.covered_cells.len(), covered_count);
}
