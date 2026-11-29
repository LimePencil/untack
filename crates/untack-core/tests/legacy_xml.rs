use untack_core::{
    content, extract,
    limits::Limits,
    model::{
        CellStorageType, CellValue, CoverageStatus, DetectedFormat, ExtractionStatus, FormulaKind,
        RawValue, SheetVisibility,
    },
};

const NS: &str = "urn:schemas-microsoft-com:office:spreadsheet";

fn xml(body: &str) -> Vec<u8> {
    format!(r#"<?xml version="1.0"?><ss:Workbook xmlns:ss="{NS}" xmlns:x="urn:schemas-microsoft-com:office:excel" xmlns:h="http://www.w3.org/TR/REC-html40" xmlns:f="urn:foreign">{body}</ss:Workbook>"#).into_bytes()
}

fn read(body: &str) -> untack_core::model::Workbook {
    extract::extract_bytes(xml(body), &Limits::default()).unwrap()
}

#[test]
fn sparse_positions_shifted_table_and_merge_never_create_filler_cells() {
    let book = read(
        r#"<ss:Worksheet ss:Name="Sparse"><ss:Table TopCell="10" LeftCell="4" ss:ExpandedRowCount="50" ss:ExpandedColumnCount="20">
      <ss:Column ss:Index="2" ss:Span="2" ss:Width="72.50" ss:Hidden="1"/><ss:Column ss:Width="40"/>
      <ss:Row ss:Index="2" ss:Height="18.25"><ss:Cell ss:Index="2" ss:MergeAcross="2" ss:MergeDown="1"><ss:Data ss:Type="String">anchor</ss:Data></ss:Cell><ss:Cell><ss:Data ss:Type="Number"> 001.50 </ss:Data></ss:Cell></ss:Row>
      <ss:Row ss:Index="4"><ss:Cell ss:Index="8"/></ss:Row>
    </ss:Table><x:WorksheetOptions><x:Visible>SheetVeryHidden</x:Visible></x:WorksheetOptions></ss:Worksheet>"#,
    );
    assert_eq!(book.format, DetectedFormat::XmlSpreadsheet2003);
    let sheet = &book.sheets[0];
    assert_eq!(sheet.visibility, SheetVisibility::VeryHidden);
    assert_eq!(
        sheet
            .cells
            .iter()
            .map(|cell| cell.address.to_string())
            .collect::<Vec<_>>(),
        ["E11", "H11", "K13"]
    );
    assert_eq!(sheet.merges[0].range.to_string(), "E11:G12");
    assert!(sheet.cell("F11".parse().unwrap()).is_none());
    assert_eq!(sheet.observed_bounds.unwrap().to_string(), "E11:K13");
    assert_eq!(
        (
            sheet.columns[0].first,
            sheet.columns[0].last,
            sheet.columns[1].first
        ),
        (5, 7, 8)
    );
    assert!(sheet.columns[0].hidden);
    assert_eq!(
        sheet.cells[1].stored.raw_value,
        RawValue::Text(" 001.50 ".into())
    );
    assert_eq!(sheet.cells[1].stored.value, Some(CellValue::Number(1.5)));
    assert_eq!(sheet.cells[2].stored.raw_value, RawValue::Missing);
    assert_eq!(sheet.cells[2].stored.value, Some(CellValue::Blank));
    assert_eq!(book.extension_content.len(), 1);
    assert_eq!(
        book.extension_content[0].element.name.local_name,
        "Workbook"
    );
    assert_eq!(book.extraction_status, ExtractionStatus::Partial);
}

#[test]
fn original_r1c1_formulas_and_missing_empty_zero_caches_remain_distinct() {
    let book = read(
        r#"<ss:Worksheet ss:Name="Formulas"><ss:Table><ss:Row>
      <ss:Cell ss:Formula="=SUM(R[-1]C,R1C1)"><ss:Data ss:Type="Number"> 0 </ss:Data></ss:Cell>
      <ss:Cell ss:Formula="=&quot;&quot;"><ss:Data ss:Type="String"/></ss:Cell>
      <ss:Cell ss:Formula="=Other!R1C1"/>
      <ss:Cell ss:Formula="=SUM(R1C1:R2C2)" ss:ArrayRange="RC:R[1]C[1]"><ss:Data ss:Type="Number">4</ss:Data></ss:Cell>
    </ss:Row></ss:Table></ss:Worksheet>"#,
    );
    let cells = &book.sheets[0].cells;
    let formula = cells[0].formula.as_ref().unwrap();
    assert_eq!(formula.text, "=SUM(R[-1]C,R1C1)");
    assert_eq!(formula.cache.raw, RawValue::Text(" 0 ".into()));
    assert_eq!(formula.cache.value, Some(CellValue::Number(0.0)));
    assert!(formula.derived_expression.is_none());
    assert_eq!(
        cells[1].formula.as_ref().unwrap().cache.raw,
        RawValue::Empty
    );
    assert_eq!(
        cells[1].formula.as_ref().unwrap().cache.value,
        Some(CellValue::String("".into()))
    );
    assert_eq!(
        cells[2].formula.as_ref().unwrap().cache.raw,
        RawValue::Missing
    );
    assert_eq!(cells[2].formula.as_ref().unwrap().cache.value, None);
    let array = cells[3].formula.as_ref().unwrap();
    assert_eq!(array.kind, FormulaKind::Array);
    assert_eq!(array.reference.as_deref(), Some("RC:R[1]C[1]"));
    assert!(array.range.is_none());
    assert_eq!(cells.len(), 4);
}

#[test]
fn latin1_and_utf16_preserve_original_text_without_spreadsheet_escape_decoding() {
    let mut latin = br#"<?xml version="1.0" encoding="iso-8859-1"?><Workbook xmlns="urn:schemas-microsoft-com:office:spreadsheet" xmlns:ss="urn:schemas-microsoft-com:office:spreadsheet"><Worksheet ss:Name="Caf"# .to_vec();
    latin.push(0xe9);
    latin.extend_from_slice(br#""><Table><Row><Cell><Data ss:Type="String">Caf"#);
    latin.push(0xe9);
    latin.extend_from_slice(br#"_x0041_</Data></Cell></Row></Table></Worksheet></Workbook>"#);
    let book = extract::extract_bytes(latin.clone(), &Limits::default()).unwrap();
    assert_eq!(book.source.size_bytes, latin.len() as u64);
    assert_eq!(book.sheets[0].name, "Café");
    assert_eq!(
        book.sheets[0].cells[0].stored.value,
        Some(CellValue::String("Café_x0041_".into()))
    );
    let text = String::from_utf8(xml(r#"<ss:Worksheet ss:Name="한😀"><ss:Table><ss:Row><ss:Cell><ss:Data ss:Type="String">한😀</ss:Data></ss:Cell></ss:Row></ss:Table></ss:Worksheet>"#)).unwrap().replace("version=\"1.0\"", "version=\"1.0\" encoding=\"UTF-16\"");
    let mut utf16 = vec![0xff, 0xfe];
    utf16.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    let book = extract::extract_bytes(utf16, &Limits::default()).unwrap();
    assert_eq!(book.sheets[0].name, "한😀");
    assert_eq!(
        book.sheets[0].cells[0].stored.value,
        Some(CellValue::String("한😀".into()))
    );
}

#[test]
fn xml2003_omits_decoration_without_losing_text_formats_or_foreign_metadata() {
    let bytes = xml(
        r##"<ss:Styles><ss:Style ss:ID="money">before<ss:Font ss:FontName="discard-font"/>between<ss:Interior ss:Color="discard-fill"/><ss:Borders><ss:Border ss:Color="discard-border"/></ss:Borders><ss:Alignment ss:Horizontal="discard-align"/><ss:NumberFormat ss:Format="0.00"/>after<f:Font f:Color="foreign-color"/></ss:Style></ss:Styles><ss:Worksheet ss:Name="Data"><ss:Table><ss:Row><ss:Cell ss:StyleID="money"><ss:Data ss:Type="String">a<h:Font h:Color="discard-inline" Face="discard-face" style="discard-css" f:Color="keep-foreign">한<h:B>😀</h:B></h:Font>z</ss:Data><ss:Comment><ss:Data><h:Font Size="discard-size">note</h:Font></ss:Data></ss:Comment></ss:Cell><ss:Cell ss:StyleID="money" ss:Formula="=1+1"><ss:Data ss:Type="Number">2</ss:Data></ss:Cell></ss:Row></ss:Table></ss:Worksheet>"##,
    );
    let book = extract::extract_bytes(bytes.clone(), &Limits::default()).unwrap();
    use sha2::{Digest, Sha256};
    assert_eq!(
        book.source.sha256.as_str(),
        hex::encode(Sha256::digest(&bytes))
    );
    let cells = &book.sheets[0].cells;
    assert_eq!(
        cells[0].stored.value,
        Some(CellValue::String("a한😀z".into()))
    );
    assert_eq!(cells[0].comments[0].text, "note");
    assert_eq!(cells[1].formula.as_ref().unwrap().text, "=1+1");
    assert_eq!(
        cells[1].formula.as_ref().unwrap().cache.value,
        Some(CellValue::Number(2.))
    );
    assert_eq!(
        cells[1]
            .style
            .as_ref()
            .unwrap()
            .number_format_code
            .as_deref(),
        Some("0.00")
    );
    let json = serde_json::to_string(&book).unwrap();
    assert!(!json.contains("discard-"), "{json}");
    assert!(json.contains("foreign-color") && json.contains("keep-foreign"));
    let style = &book.extension_content[0].element.children[0].children[0];
    assert_eq!(style.children.len(), 2);
    assert_eq!(style.children[0].name.local_name, "NumberFormat");
    assert_eq!(
        style.children[1].name.namespace.as_deref(),
        Some("urn:foreign")
    );
    assert_eq!(
        style
            .text_segments
            .iter()
            .map(|text| (text.before_child, text.text.as_str()))
            .collect::<Vec<_>>(),
        [(0, "before"), (0, "between"), (1, "after")]
    );
}

#[test]
fn rich_text_styles_names_comments_and_links_retain_saved_evidence() {
    let book = read(
        r#"<ss:Styles>
      <ss:Style ss:ID="Default"><ss:NumberFormat ss:Format="General"/></ss:Style>
      <ss:Style ss:ID="money"><ss:NumberFormat ss:Format="0.00"/><ss:Font ss:Bold="1"/></ss:Style>
      <ss:Style ss:ID="child" ss:Parent="money"/>
    </ss:Styles><ss:Names><ss:NamedRange ss:Name="N" ss:RefersTo="=Data!R1C1" ss:Hidden="1"/></ss:Names>
    <ss:Worksheet ss:Name="Data"><ss:Names><ss:NamedRange ss:Name="Local" ss:RefersTo="=R1C1"/></ss:Names><ss:Table>
      <ss:Column ss:StyleID="child"/><ss:Row>
        <ss:Cell ss:HRef="https://example.invalid/?x=1&amp;y=2" x:HRefScreenTip="saved tip"><ss:Data ss:Type="String">pre<h:B>bold<h:I>😀</h:I></h:B>post_x0041_</ss:Data><ss:Comment ss:Author="Ada"><ss:Data>A<h:B>B</h:B>C</ss:Data></ss:Comment></ss:Cell>
        <ss:Cell ss:StyleID="missing"><ss:Data ss:Type="Number">2</ss:Data></ss:Cell>
      </ss:Row></ss:Table></ss:Worksheet>"#,
    );
    let sheet = &book.sheets[0];
    assert_eq!(
        sheet.cells[0].stored.source_text.as_deref(),
        Some("prebold😀post_x0041_")
    );
    let style = sheet.cells[0].style.as_ref().unwrap();
    assert_eq!(style.number_format_code.as_deref(), Some("0.00"));
    assert_eq!(
        style.effective_number_format.as_ref().unwrap().source,
        "column"
    );
    assert_eq!(sheet.cells[0].comments[0].text, "ABC");
    assert_eq!(sheet.cells[0].comments[0].author.as_deref(), Some("Ada"));
    assert_eq!(
        sheet.hyperlinks[0].target.as_deref(),
        Some("https://example.invalid/?x=1&y=2")
    );
    assert_eq!(sheet.hyperlinks[0].tooltip.as_deref(), Some("saved tip"));
    assert!(sheet.cells[1].style.is_none());
    assert!(
        book.diagnostics
            .iter()
            .any(|entry| entry.code == "xml2003_unknown_style")
    );
    assert_eq!(book.defined_names.len(), 2);
    assert_eq!(book.defined_names[0].definition, "=Data!R1C1");
    assert!(book.defined_names[0].hidden);
    assert!(
        book.defined_names
            .iter()
            .all(|name| name.resolved_ranges.is_empty())
    );
    let root = &book.extension_content[0].element;
    assert_eq!(root.name.namespace.as_deref(), Some(NS));
    assert!(
        root.children
            .iter()
            .any(|child| child.name.local_name == "Styles")
    );
}

#[test]
fn types_unknown_content_and_foreign_lookalikes_are_not_coerced() {
    let book = read(
        r#"<f:Worksheet ss:Name="wrong"/><ss:Worksheet ss:Name="Types"><ss:Table><ss:Row>
      <f:Cell><ss:Data ss:Type="Number">999</ss:Data></f:Cell>
      <ss:Cell><ss:Data ss:Type="Boolean">0</ss:Data></ss:Cell>
      <ss:Cell><ss:Data ss:Type="DateTime">2004-02-29T23:45:00</ss:Data></ss:Cell>
      <ss:Cell><ss:Data ss:Type="Error">#DIV/0!</ss:Data></ss:Cell>
      <ss:Cell><ss:Data ss:Type="Number">NaN</ss:Data></ss:Cell>
      <ss:Cell><ss:Data ss:Type="FutureType">001</ss:Data></ss:Cell>
      <ss:Cell><f:Data ss:Type="Number">999</f:Data></ss:Cell>
      <ss:Cell><ss:Data ss:Type="Number"><f:value>7</f:value></ss:Data></ss:Cell>
    </ss:Row></ss:Table><f:Data ss:Index="123">unknown</f:Data></ss:Worksheet>"#,
    );
    assert_eq!(book.sheets.len(), 1);
    let cells = &book.sheets[0].cells;
    assert_eq!(cells.len(), 7);
    assert_eq!(cells[0].stored.value, Some(CellValue::Boolean(false)));
    assert_eq!(
        cells[1].stored.value,
        Some(CellValue::Date("2004-02-29T23:45:00".into()))
    );
    assert_eq!(
        cells[2].stored.value,
        Some(CellValue::Error("#DIV/0!".into()))
    );
    assert!(matches!(
        cells[3].stored.value,
        Some(CellValue::Unsupported { .. })
    ));
    assert_eq!(cells[4].stored.storage_type, CellStorageType::Unknown);
    assert_eq!(cells[5].stored.raw_value, RawValue::Missing);
    assert!(matches!(
        cells[6].stored.value,
        Some(CellValue::Unsupported { .. })
    ));
    assert!(
        book.coverage
            .iter()
            .any(|item| item.feature == "xml2003_uninterpreted_metadata"
                && item.status == CoverageStatus::PresentButUnsupported)
    );
    serde_json::to_vec(&book).unwrap();
}

#[test]
fn row_spans_and_explicit_empty_number_formats_do_not_duplicate_cells_or_inherit_codes() {
    let book = read(
        r#"<ss:Styles>
      <ss:Style ss:ID="Default"><ss:NumberFormat ss:Format="0.00"/></ss:Style>
      <ss:Style ss:ID="Reset" ss:Parent="Default"><ss:NumberFormat/></ss:Style>
    </ss:Styles><x:ExcelWorkbook><x:Date1904>
     </x:Date1904></x:ExcelWorkbook>
    <ss:Worksheet ss:Name="Spans"><ss:Table><ss:Row ss:Span="2" ss:Hidden="1"><ss:Cell ss:StyleID="Reset"><ss:Data ss:Type="Number">1</ss:Data></ss:Cell></ss:Row><ss:Row><ss:Cell><ss:Data ss:Type="Number">2</ss:Data></ss:Cell></ss:Row></ss:Table></ss:Worksheet>"#,
    );
    let sheet = &book.sheets[0];
    assert_eq!(
        sheet
            .cells
            .iter()
            .map(|cell| cell.address.to_string())
            .collect::<Vec<_>>(),
        ["A1", "A4"]
    );
    assert_eq!(sheet.rows.len(), 2);
    assert_eq!(
        sheet.cells[0].style.as_ref().unwrap().number_format_code,
        None
    );
    assert_eq!(
        sheet.cells[1]
            .style
            .as_ref()
            .unwrap()
            .number_format_code
            .as_deref(),
        Some("0.00")
    );
    assert_eq!(book.date_system, untack_core::model::DateSystem::Excel1904);
    assert!(
        book.coverage
            .iter()
            .any(|item| item.feature == "row_column_metadata"
                && item.status == CoverageStatus::PresentButUnsupported)
    );
    assert!(
        book.coverage
            .iter()
            .any(|item| item.feature == "formulas" && item.status == CoverageStatus::NotPresent)
    );
}

#[test]
fn legacy_xml_merge_extent_keeps_unsigned_attribute_rules() {
    let body = r#"<ss:Worksheet ss:Name="Sheet"><ss:Table><ss:Row><ss:Cell ss:MergeAcross="-0"/></ss:Row></ss:Table></ss:Worksheet>"#;
    let error = extract::extract_bytes(xml(body), &Limits::default()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "malformed package: invalid MergeAcross: -0"
    );
}

#[test]
fn malformed_coordinates_duplicate_records_and_xml_features_fail_boundedly() {
    for table in [
        r#"<ss:Row ss:Index="0"/>"#,
        r#"<ss:Row><ss:Cell ss:Index="0"/></ss:Row>"#,
        r#"<ss:Row><ss:Cell ss:MergeAcross="2"/><ss:Cell ss:Index="2"/></ss:Row>"#,
        r#"<ss:Row><ss:Cell ss:MergeDown="1"/></ss:Row><ss:Row><ss:Cell/></ss:Row>"#,
        r#"<ss:Column ss:Span="2"/><ss:Column ss:Index="2"/>"#,
        r#"<ss:Row ss:Index="1048577"/>"#,
        r#"<ss:Row><ss:Cell><ss:Data ss:Type="String"/><ss:Data ss:Type="Number">1</ss:Data></ss:Cell></ss:Row>"#,
    ] {
        let body =
            format!(r#"<ss:Worksheet ss:Name="bad"><ss:Table>{table}</ss:Table></ss:Worksheet>"#);
        assert!(
            extract::extract_bytes(xml(&body), &Limits::default()).is_err(),
            "{table}"
        );
    }
    let dtd = format!(r#"<!DOCTYPE Workbook [<!ENTITY x "expanded">]><Workbook xmlns="{NS}"/>"#);
    assert!(extract::extract_bytes(dtd.into_bytes(), &Limits::default()).is_err());
    let fake = format!(r#"<Workbook xmlns="urn:foreign" xmlns:ss="{NS}"/>"#);
    assert!(extract::extract_bytes(fake.into_bytes(), &Limits::default()).is_err());
}

#[test]
fn limits_cover_source_tree_cells_sheets_strings_and_content_backend() {
    let bytes = xml(
        r#"<ss:Worksheet ss:Name="One"><ss:Table><ss:Row><ss:Cell><ss:Data ss:Type="String">saved</ss:Data></ss:Cell></ss:Row></ss:Table></ss:Worksheet>"#,
    );
    for limits in [
        Limits {
            max_cells: 0,
            ..Limits::default()
        },
        Limits {
            max_metadata_items: 0,
            ..Limits::default()
        },
        Limits {
            max_sheets: 0,
            ..Limits::default()
        },
        Limits {
            max_xml_nodes: 2,
            ..Limits::default()
        },
        Limits {
            max_xml_depth: 2,
            ..Limits::default()
        },
        Limits {
            max_string_bytes: 1,
            ..Limits::default()
        },
        Limits {
            max_decoded_text_bytes: 1,
            ..Limits::default()
        },
        Limits {
            max_processing_millis: 0,
            ..Limits::default()
        },
    ] {
        assert!(
            extract::extract_bytes(bytes.clone(), &limits).is_err(),
            "{limits:?}"
        );
    }
    let content = content::extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(content.workbook().sheets[0].cells.len(), 1);
    assert_eq!(
        content.workbook().sheets[0].cells[0].stored.value,
        Some(CellValue::String("saved".into()))
    );
    assert_eq!(content.report().backend, "sparse-spreadsheetml-2003");
}

#[test]
#[ignore = "requires pinned original corpus fixture"]
fn original_libreoffice_latin1_xml_is_accepted_despite_xls_suffix() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/older-extensions-20261019/corpus/additional/LibreOffice_core/sc/qa/unit/data/xls/tdf158483.xls");
    let book = extract::extract_path(&path, &Limits::default()).unwrap();
    assert_eq!(book.sheets.len(), 1);
    assert_eq!(book.sheets[0].name, "Id");
    assert_eq!(
        book.sheets[0].cells[1].stored.value,
        Some(CellValue::String("Código".into()))
    );
    assert_eq!(book.sheets[0].merges[0].range.to_string(), "A1:E1");
    assert_eq!(book.styles.cell_formats.len(), 13);
    assert!(!book.extension_content.is_empty());
}

#[test]
fn display_sizes_are_omitted_from_xml2003_models_and_source_trees() {
    let book = read(
        r#"<ss:Styles><ss:Style ss:ID="date"><ss:NumberFormat ss:Format="yyyy-mm-dd"/></ss:Style></ss:Styles><ss:Worksheet ss:Name="Sizes"><ss:Table ss:DefaultRowHeight="invalid" ss:DefaultColumnWidth="invalid" f:DefaultRowHeight="foreign-default"><ss:Column ss:Index="2" ss:Width="NaN" ss:AutoFitWidth="bad" ss:Hidden="1" ss:StyleID="date" f:Width="foreign-width"/><ss:Row ss:Index="4" ss:Height="negative" ss:AutoFitHeight="bad" ss:Hidden="1" ss:StyleID="date" f:Height="foreign-height"><ss:Cell ss:Index="2"><ss:Data ss:Type="Number">12</ss:Data></ss:Cell></ss:Row></ss:Table></ss:Worksheet>"#,
    );
    let sheet = &book.sheets[0];
    assert!(sheet.rows[0].hidden && sheet.columns[0].hidden);
    assert_eq!(sheet.cells[0].address.to_string(), "B4");
    assert_eq!(sheet.cells[0].stored.value, Some(CellValue::Number(12.0)));
    assert_eq!(
        sheet.cells[0]
            .style
            .as_ref()
            .unwrap()
            .number_format_code
            .as_deref(),
        Some("yyyy-mm-dd")
    );
    let value = serde_json::to_value(&book).unwrap();
    assert!(value["sheets"][0]["rows"][0].get("height").is_none());
    assert!(value["sheets"][0]["columns"][0].get("width").is_none());
    let json = serde_json::to_string(&book).unwrap();
    for omitted in [
        "invalid",
        "negative",
        "NaN",
        "AutoFitWidth",
        "AutoFitHeight",
    ] {
        assert!(!json.contains(omitted), "{omitted}");
    }
    for preserved in [
        "foreign-default",
        "foreign-width",
        "foreign-height",
        "yyyy-mm-dd",
    ] {
        assert!(json.contains(preserved), "{preserved}");
    }
}
