use std::io::{Cursor, Write};
use untack_core::{extract::extract_bytes, limits::Limits, model::*};
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
fn package(body: &str, extra: Option<&str>) -> Vec<u8> {
    package_part(body, extra.map(|xml| ("xl/vendor.xml", xml)))
}
fn package_part(body: &str, extra: Option<(&str, &str)>) -> Vec<u8> {
    let mut files = vec![
        (
            "[Content_Types].xml",
            format!(
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#
            ),
        ),
        (
            "_rels/.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="book" Type="{REL}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/workbook.xml",
            format!(
                r#"<workbook xmlns="{NS}" xmlns:r="{REL}"><sheets><sheet name="Saved" sheetId="1" r:id="s"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="s" Type="{REL}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!(
                r#"<worksheet xmlns="{NS}" xmlns:mc="{MC}" xmlns:u="urn:future" xmlns:s="{NS}" mc:Ignorable="u">{body}</worksheet>"#
            ),
        ),
    ];
    if let Some((path, xml)) = extra {
        files.push((path, xml.into()));
    }
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (n, v) in files {
        z.start_file(n, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(v.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}
fn nodes<'a>(node: &'a ExtensionElement, out: &mut Vec<&'a ExtensionElement>) {
    out.push(node);
    for child in &node.children {
        nodes(child, out)
    }
}

#[test]
fn drawing_identifiers_remain_literal_without_false_text_escape_warnings() {
    let xml = r##"<xml xmlns:v="urn:schemas-microsoft-com:vml"
        xmlns:o="urn:schemas-microsoft-com:office:office"
        xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main">
        <v:shapetype id="_x0000_t202"/>
        <v:shape id="_x0041_" o:spid="_x0000_s1" type="#_x0000_t202"/>
        <a14:compatExt spid="_x0000_s1025"/>
        <a14:cameraTool spid="_x0000_s1026"/>
    </xml>"##;
    for part in ["xl/drawings/comments.vml", "xl/drawings/saved.xml"] {
        let book = extract_bytes(
            package_part("<sheetData/>", Some((part, xml))),
            &Limits::default(),
        )
        .unwrap();
        let coverage = book
            .coverage
            .iter()
            .find(|c| c.feature == "ooxml_text_escapes")
            .unwrap();
        assert_eq!(coverage.status, CoverageStatus::NotPresent);
        assert!(coverage.parts.is_empty());
        assert!(
            !book
                .diagnostics
                .iter()
                .any(|d| d.code == "unsupported_ooxml_text_escapes")
        );
        let mut all = Vec::new();
        for entry in &book.extension_content {
            if entry.source_part == part {
                nodes(&entry.element, &mut all);
            }
        }
        let values: Vec<_> = all
            .iter()
            .flat_map(|node| node.attributes.iter().map(|a| a.value.as_str()))
            .collect();
        for value in ["_x0041_", "_x0000_s1", "#_x0000_t202", "_x0000_s1025"] {
            assert!(values.contains(&value), "{part}: {value}");
        }
    }
}

#[test]
fn drawing_text_and_unknown_identifier_fields_keep_escape_warnings() {
    for body in [
        r#"<v:textbox>_x0000_</v:textbox>"#,
        r#"<v:shape title="_x0041_"/>"#,
        r#"<v:shape u:spid="_x0000_s1"/>"#,
        r#"<u:shape id="_x0000_s1"/>"#,
        r#"<v:unknown id="_x0000_s1"/>"#,
        r#"<v:fill type="_x0041_"/>"#,
        r#"<a14:compatExt u:spid="_x0000_s1025"/>"#,
        r#"<a14:cameraTool cellRange="_x0041_"/>"#,
        r#"<u:compatExt spid="_x0000_s1025"/>"#,
    ] {
        let xml = format!(
            r#"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:u="urn:unknown"
                xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main">{body}</xml>"#
        );
        let book = extract_bytes(
            package_part("<sheetData/>", Some(("xl/drawings/comments.vml", &xml))),
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(
            book.coverage
                .iter()
                .find(|c| c.feature == "ooxml_text_escapes")
                .unwrap()
                .status,
            CoverageStatus::PresentButUnsupported,
            "{body}"
        );
    }
}

#[test]
fn coverage_retains_escapes_formed_by_joining_compatibility_text() {
    for (fragment, expected) in [
        ("41", CoverageStatus::PresentButUnsupported),
        ("g1", CoverageStatus::NotPresent),
    ] {
        let worksheet = format!(
            r#"<sheetData/><extLst><ext uri="e"><u:mixed>_x00<mc:AlternateContent><mc:Choice Requires="s">{fragment}</mc:Choice><mc:Fallback>00</mc:Fallback></mc:AlternateContent>_</u:mixed></ext></extLst>"#
        );
        let book = extract_bytes(package(&worksheet, None), &Limits::default()).unwrap();
        let coverage = book
            .coverage
            .iter()
            .find(|feature| feature.feature == "ooxml_text_escapes")
            .unwrap();
        assert_eq!(coverage.status, expected);
        if expected == CoverageStatus::PresentButUnsupported {
            assert_eq!(coverage.parts, ["xl/worksheets/sheet1.xml"]);
        }
    }
}

#[test]
fn raw_extensions_survive_streaming_and_all_nested_compatibility_branches() {
    let bytes = package(
        r#"<sheetData><row r="1" u:dy="12.50"><c r="A1"><v>7</v><extLst><ext uri="saved"><u:mixed xml:space="preserve">a&amp;<u:child/>😀_x0041_b<mc:AlternateContent><mc:Choice Requires="s"><u:chosen id="yes"/></mc:Choice><mc:Fallback><u:discarded id="still saved"/></mc:Fallback></mc:AlternateContent>tail</u:mixed></ext></extLst></c></row></sheetData>"#,
        None,
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    assert_eq!(book.sheets[0].cells.len(), 1);
    assert_eq!(
        book.sheets[0].cells[0].stored.value,
        Some(CellValue::Number(7.))
    );
    let entries = &book.extension_content;
    assert_eq!(entries.len(), 3); // root MC attribute, row attribute, cell subtree
    assert!(
        entries
            .windows(2)
            .all(|w| w[0].source_element_index < w[1].source_element_index)
    );
    let attrs = entries
        .iter()
        .find(|e| e.element.name.local_name == "row")
        .unwrap();
    assert_eq!(attrs.kind, ExtensionContentKind::Attributes);
    assert!(attrs.element.children.is_empty());
    assert_eq!(attrs.element.attributes[0].value, "12.50");
    assert_eq!(attrs.namespace_bindings["u"], "urn:future");
    let subtree = entries
        .iter()
        .find(|e| e.kind == ExtensionContentKind::Element)
        .unwrap();
    assert_eq!(subtree.element.name.local_name, "extLst");
    assert_eq!(subtree.ancestors.last().unwrap().local_name, "c");
    let mut all = Vec::new();
    nodes(&subtree.element, &mut all);
    assert!(all.iter().any(|n| n.name.local_name == "chosen"));
    assert!(all.iter().any(|n| n.name.local_name == "discarded"));
    let mixed = all.iter().find(|n| n.name.local_name == "mixed").unwrap();
    assert_eq!(
        mixed
            .text_segments
            .iter()
            .map(|s| (s.before_child, s.text.as_str()))
            .collect::<Vec<_>>(),
        vec![(0, "a&"), (1, "😀_x0041_b"), (2, "tail")]
    );
    assert_eq!(
        book.coverage
            .iter()
            .find(|c| c.feature == "extension_content")
            .unwrap()
            .status,
        CoverageStatus::Extracted
    );
    assert_eq!(
        book.coverage
            .iter()
            .find(|c| c.feature == "extensions")
            .unwrap()
            .status,
        CoverageStatus::PresentButUnsupported
    );
}
#[test]
fn worksheet_extension_entries_keep_bindings_of_their_own_streamed_rows() {
    // Worksheet observations are captured during row extraction; each entry
    // must still see the attributes of its own open ancestors.
    let bytes = package(
        r#"<sheetData><row r="1" xmlns:w="urn:one"><c r="A1" w:x="1"><v>1</v></c></row><row r="2" xmlns:w="urn:two"><c r="A2" w:x="2"><v>2</v></c><c r="B2" w:x="3"/></row></sheetData><extLst><ext uri="tail"><u:last/></ext></extLst>"#,
        None,
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let cells = book
        .extension_content
        .iter()
        .filter(|e| e.element.name.local_name == "c")
        .map(|e| {
            (
                e.element.attributes[0].value.as_str(),
                e.namespace_bindings["w"].as_str(),
                e.ancestors
                    .iter()
                    .map(|a| a.local_name.as_str())
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        cells,
        vec![
            ("1", "urn:one", vec!["worksheet", "sheetData", "row"]),
            ("2", "urn:two", vec!["worksheet", "sheetData", "row"]),
            ("3", "urn:two", vec!["worksheet", "sheetData", "row"]),
        ]
    );
    let tail = book
        .extension_content
        .iter()
        .find(|e| e.element.name.local_name == "extLst")
        .unwrap();
    assert_eq!(tail.ancestors.len(), 1);
    assert!(!tail.namespace_bindings.contains_key("w"));
    assert!(
        book.extension_content
            .windows(2)
            .all(|w| w[0].source_element_index < w[1].source_element_index)
    );
    assert_eq!(book.sheets[0].cells.len(), 3);
}
#[test]
fn vendor_parts_preserve_empty_values_namespaces_and_mixed_content() {
    let bytes = package(
        "<sheetData/>",
        Some(
            r#"<v:root xmlns:v="urn:vendor" v:empty=""><v:x/>one<v:x xmlns:v="urn:other"/>two</v:root>"#,
        ),
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let entry = book
        .extension_content
        .iter()
        .find(|e| e.source_part == "xl/vendor.xml")
        .unwrap();
    assert_eq!(entry.source_element_index, 1);
    assert!(entry.ancestors.is_empty());
    assert_eq!(
        entry.element.children[0].name.namespace.as_deref(),
        Some("urn:vendor")
    );
    assert_eq!(
        entry.element.children[1].name.namespace.as_deref(),
        Some("urn:other")
    );
    assert!(
        entry
            .element
            .attributes
            .iter()
            .any(|a| a.name.local_name == "empty" && a.value.is_empty())
    );
    assert_eq!(
        entry
            .element
            .text_segments
            .iter()
            .map(|s| (s.before_child, s.text.as_str()))
            .collect::<Vec<_>>(),
        vec![(1, "one"), (2, "two")]
    );
}
#[test]
fn extension_metadata_uses_shared_budgets_and_keeps_xml_rejections() {
    let bytes = package(
        "<sheetData/><extLst><ext uri=\"u\"><u:a/><u:b/></ext></extLst>",
        None,
    );
    let limits = Limits {
        max_metadata_items: 2,
        ..Limits::default()
    };
    let e = extract_bytes(bytes, &limits).unwrap_err().to_string();
    assert!(e.contains("metadata items"), "{e}");
    let invalid = package(
        "<sheetData/>",
        Some("<!DOCTYPE a [<!ENTITY e 'text'>]><a>&e;</a>"),
    );
    assert!(
        extract_bytes(invalid, &Limits::default())
            .unwrap_err()
            .to_string()
            .contains("DTD")
    );
    let malformed = package("<sheetData/>", Some("<u:a xmlns:u=\"urn:u\"><u:b></u:a>"));
    assert!(extract_bytes(malformed, &Limits::default()).is_err());
}
#[test]
fn vml_decoration_is_omitted_without_losing_text_links_or_mixed_content() {
    let bytes = package_part(
        "<sheetData/>",
        Some((
            "xl/drawings/comments.vml",
            r##"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:h="http://www.w3.org/1999/xhtml" xmlns:u="urn:foreign"><v:shape id="note" style="discard-css" fillcolor="discard-fill" strokecolor="discard-stroke" u:style="foreign-style" href="https://example.invalid/" title="saved title">before<v:fill color="discard-child"/>middle<v:textpath string="saved path text" on="t" style="discard-font"/><v:stroke color="discard-outline"/><v:shadow color="discard-shadow"/><v:textbox><div style="discard-div"><font face="discard-face" color="discard-color">한😀</font></div><h:span style="discard-xhtml">more text</h:span><u:div style="foreign-css"/></v:textbox>after</v:shape><div style="outside-vml"/></xml>"##,
        )),
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let json = serde_json::to_string(&book.extension_content).unwrap();
    assert!(!json.contains("discard-"), "{json}");
    for kept in [
        "saved path text",
        "saved title",
        "https://example.invalid/",
        "한😀",
        "more text",
        "foreign-style",
        "foreign-css",
        "outside-vml",
    ] {
        assert!(json.contains(kept), "{kept}");
    }
    let shape = &book.extension_content[0].element.children[0];
    assert_eq!(shape.children.len(), 2);
    assert_eq!(shape.children[0].name.local_name, "textpath");
    assert_eq!(shape.children[1].name.local_name, "textbox");
    assert_eq!(
        shape
            .text_segments
            .iter()
            .map(|text| (text.before_child, text.text.as_str()))
            .collect::<Vec<_>>(),
        [(0, "before"), (0, "middle"), (2, "after")]
    );
    assert!(book.sheets[0].cells.is_empty());
}

#[test]
fn vml_parts_preserve_saved_shapes_and_comment_anchors() {
    let bytes = package_part(
        "<sheetData/>",
        Some((
            "xl/drawings/comments.vml",
            r#"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:x="urn:schemas-microsoft-com:office:excel"><v:shape id="saved" style="position:absolute"><x:ClientData ObjectType="Note"><x:Anchor>1, 15, 0, 2, 3, 20, 4, 8</x:Anchor><x:Row>0</x:Row><x:Column>1</x:Column></x:ClientData></v:shape></xml>"#,
        )),
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let entry = book
        .extension_content
        .iter()
        .find(|e| e.source_part.ends_with(".vml"))
        .unwrap();
    assert_eq!(entry.kind, ExtensionContentKind::Element);
    assert_eq!(entry.element.name.local_name, "xml");
    assert!(
        !entry.element.children[0]
            .attributes
            .iter()
            .any(|attribute| attribute.name.local_name == "style")
    );
    let mut all = Vec::new();
    nodes(&entry.element, &mut all);
    let anchor = all.iter().find(|n| n.name.local_name == "Anchor").unwrap();
    assert_eq!(anchor.text_segments[0].text, "1, 15, 0, 2, 3, 20, 4, 8");
    assert_eq!(
        anchor.name.namespace.as_deref(),
        Some("urn:schemas-microsoft-com:office:excel")
    );
}

#[test]
fn legacy_vml_html_is_retained_exactly_without_relaxing_xml_or_limits() {
    let vml =
        r#"<xml xmlns:v="urn:schemas-microsoft-com:vml"><v:shape/><v:shape><br></v:shape></xml>"#;
    let bytes = package_part("<sheetData/>", Some(("xl/drawings/comments.vml", vml)));
    let book = extract_bytes(bytes.clone(), &Limits::default()).unwrap();
    assert!(
        !book
            .extension_content
            .iter()
            .any(|e| e.source_part.ends_with(".vml"))
    );
    let opaque = &book.opaque_extensions[0];
    assert_eq!(hex::decode(&opaque.raw_hex).unwrap(), vml.as_bytes());
    assert!(!opaque.reason.is_empty());
    assert_eq!(
        book.coverage
            .iter()
            .find(|c| c.feature == "extensions")
            .unwrap()
            .status,
        CoverageStatus::PresentButUnsupported
    );
    let limited = Limits {
        max_string_bytes: 128,
        ..Limits::default()
    };
    assert!(extract_bytes(bytes, &limited).is_err());
    let dtd = package_part(
        "<sheetData/>",
        Some((
            "xl/drawings/comments.vml",
            "<!DOCTYPE xml [<!ENTITY e 'x'>]><xml>&e;</xml>",
        )),
    );
    assert!(
        extract_bytes(dtd, &Limits::default())
            .unwrap_err()
            .to_string()
            .contains("DTD")
    );
    let ordinary = package_part("<sheetData/>", Some(("xl/vendor.xml", vml)));
    assert!(extract_bytes(ordinary, &Limits::default()).is_err());
}

#[test]
fn phonetic_extensions_keep_language_type_and_foreign_attributes_without_fonts() {
    let bytes = package(
        r#"<sheetData/><u:content><s:phoneticPr fontId="42" alignment="center" type="Hiragana" u:fontId="foreign-font-id"/></u:content>"#,
        None,
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let content = book
        .extension_content
        .iter()
        .find(|entry| entry.element.name.local_name == "content")
        .unwrap();
    let attributes = &content.element.children[0].attributes;
    assert_eq!(attributes.len(), 2);
    assert_eq!(attributes[0].name.local_name, "type");
    assert_eq!(attributes[0].value, "Hiragana");
    assert_eq!(attributes[1].name.namespace.as_deref(), Some("urn:future"));
    assert_eq!(attributes[1].value, "foreign-font-id");
}

#[test]
fn decoration_is_omitted_from_extensions_without_corrupting_mixed_text_positions() {
    let bytes = package(
        r#"<sheetData/><u:content>before<s:conditionalFormatting><u:secret>discard</u:secret></s:conditionalFormatting>middle<u:data>keep</u:data>after</u:content>"#,
        None,
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let element = &book
        .extension_content
        .iter()
        .find(|entry| entry.element.name.local_name == "content")
        .unwrap()
        .element;
    assert_eq!(element.children.len(), 1);
    assert_eq!(element.children[0].name.local_name, "data");
    assert_eq!(
        element
            .text_segments
            .iter()
            .map(|text| (text.before_child, text.text.as_str()))
            .collect::<Vec<_>>(),
        [(0, "before"), (0, "middle"), (1, "after")]
    );
    assert!(
        !serde_json::to_string(&book.extension_content)
            .unwrap()
            .contains("discard")
    );
}

#[test]
fn worksheet_extensions_inside_decoration_are_omitted_in_the_single_pass() {
    // Worksheets are inventoried while their rows are extracted, separately
    // from other parts; decoration must be skipped on that path as well.
    let bytes = package(
        r#"<sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData><conditionalFormatting sqref="A1" u:hint="drop"><cfRule type="expression" priority="1"><formula>A1&gt;0</formula></cfRule><extLst><ext uri="{B025F937-C7B1-47D3-B67F-A62EFF666E3E}"><u:id>discard</u:id></ext></extLst></conditionalFormatting><extLst><ext uri="kept"><u:kept/></ext></extLst>"#,
        None,
    );
    let book = extract_bytes(bytes, &Limits::default()).unwrap();
    let json = serde_json::to_string(&book.extension_content).unwrap();
    assert!(!json.contains("discard"), "{json}");
    assert!(!json.contains("hint"), "{json}");
    assert!(book.extension_content.iter().all(|entry| {
        entry
            .ancestors
            .iter()
            .all(|a| a.local_name != "conditionalFormatting")
    }));
    assert!(json.contains("kept"), "{json}");
    assert_eq!(book.sheets[0].cells.len(), 1);
}

#[test]
fn chart_and_theme_parts_are_inventory_only_without_cached_cells_or_style_content() {
    for part in ["xl/charts/chart1.xml", "xl/theme/theme1.xml"] {
        let book = extract_bytes(package_part("<sheetData/>", Some((part, r#"<u:presentation xmlns:u="urn:future">unneeded chart or color content</u:presentation>"#))), &Limits::default()).unwrap();
        assert!(book.sheets[0].cells.is_empty());
        assert!(book.package_parts.iter().any(|p| p.path == part));
        assert!(
            !book
                .extension_content
                .iter()
                .any(|entry| entry.source_part == part)
        );
        let json = serde_json::to_value(&book.sheets[0]).unwrap();
        for omitted in [
            "charts",
            "legacy_charts",
            "drawings",
            "sparkline_groups",
            "conditional_formattings",
        ] {
            assert!(json.get(omitted).is_none());
        }
    }
}

#[test]
fn generic_xf_evidence_omits_visual_fields_but_keeps_number_formats_and_protection() {
    for namespace in [
        NS,
        "http://purl.oclc.org/ooxml/spreadsheetml/main",
        "http://schemas.microsoft.com/office/excel/2006/2",
        "http://schemas.openxmlformats.org/spreadsheetml/2006/5/main",
        "http://schemas.openxmlformats.org/spreadsheetml/2006/7/main",
    ] {
        let body = format!(
            r#"<sheetData/><u:content xmlns:x="{namespace}"><x:xf numFmtId="164" xfId="2" applyNumberFormat="1" applyProtection="1" fontId="discard-font" fillId="discard-fill" borderId="discard-border" applyFont="discard" applyFill="discard" applyBorder="discard" applyAlignment="discard" u:fontId="foreign-font">before<x:alignment marker="discard-alignment"/>middle<x:protection locked="1"/>after</x:xf><x:font>discard-font</x:font><x:fill>discard-fill</x:fill><x:border>discard-border</x:border><x:tabColor rgb="discard-color"/><u:font>foreign-font</u:font></u:content>"#
        );
        let book = extract_bytes(package(&body, None), &Limits::default()).unwrap();
        let entry = book
            .extension_content
            .iter()
            .find(|e| e.element.name.local_name == "content")
            .unwrap();
        let xml = serde_json::to_string(&entry.element).unwrap();
        assert!(!xml.contains("discard"));
        assert!(xml.contains("foreign-font"));
        assert_eq!(entry.element.children.len(), 2);
        let xf = &entry.element.children[0];
        for key in ["numFmtId", "xfId", "applyNumberFormat", "applyProtection"] {
            assert!(
                xf.attributes
                    .iter()
                    .any(|a| a.name.local_name == key && a.name.namespace.is_none())
            );
        }
        assert_eq!(xf.children[0].name.local_name, "protection");
        assert_eq!(
            xf.text_segments
                .iter()
                .map(|t| (t.before_child, t.text.as_str()))
                .collect::<Vec<_>>(),
            [(0, "before"), (0, "middle"), (1, "after")]
        );
    }
}

#[test]
fn drawing_paragraph_evidence_keeps_bullet_content_hierarchy_direction_and_foreign_names() {
    for namespace in [
        "http://schemas.openxmlformats.org/drawingml/2006/main",
        "http://purl.oclc.org/ooxml/drawingml/main",
        "http://schemas.openxmlformats.org/drawingml/2006/3/main",
    ] {
        for paragraph in ["pPr", "defPPr", "lvl1pPr", "lvl9pPr"] {
            let body = format!(
                r#"<sheetData/><u:content xmlns:a="{namespace}"><a:bodyPr marker="discard-body"/><a:grpSpPr marker="discard-group"/><a:{paragraph} lvl="2" rtl="1" marL="discard" marR="discard" indent="discard" algn="discard" defTabSz="discard" fontAlgn="discard" eaLnBrk="discard" latinLnBrk="discard" hangingPunct="discard" u:algn="foreign-alignment">before<a:buFont typeface="discard-font"/><a:buFontTx/><a:buClr><a:srgbClr val="discard-color"/></a:buClr><a:buClrTx/><a:buSzPct val="discard"/><a:buSzPts val="discard"/><a:buSzTx/><a:lnSpc/><a:spcBef/><a:spcAft/><a:tabLst/>middle<a:buChar char="•"/><a:buAutoNum type="arabicPeriod" startAt="3"/>after</a:{paragraph}><a:p><a:r><a:t>saved text</a:t></a:r></a:p><u:bodyPr>foreign-body</u:bodyPr><u:buFont>foreign-font</u:buFont></u:content>"#
            );
            let book = extract_bytes(package(&body, None), &Limits::default()).unwrap();
            let entry = book
                .extension_content
                .iter()
                .find(|e| e.element.name.local_name == "content")
                .unwrap();
            let xml = serde_json::to_string(&entry.element).unwrap();
            assert!(!xml.contains("discard"));
            for value in [
                "saved text",
                "foreign-body",
                "foreign-font",
                "foreign-alignment",
                "arabicPeriod",
                "•",
            ] {
                assert!(xml.contains(value));
            }
            let p = &entry.element.children[0];
            assert_eq!(p.name.local_name, paragraph);
            assert_eq!(p.attributes.len(), 3);
            assert!(
                p.attributes
                    .iter()
                    .any(|a| a.name.local_name == "lvl" && a.value == "2")
            );
            assert!(
                p.attributes
                    .iter()
                    .any(|a| a.name.local_name == "rtl" && a.value == "1")
            );
            assert_eq!(p.children.len(), 2);
            assert_eq!(
                p.text_segments
                    .iter()
                    .map(|t| (t.before_child, t.text.as_str()))
                    .collect::<Vec<_>>(),
                [(0, "before"), (0, "middle"), (2, "after")]
            );
        }
    }
}

#[test]
fn standalone_decorative_roots_do_not_create_extension_evidence() {
    let xml = r#"<a:bodyPr xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:u="urn:future" u:marker="discard"/>"#;
    let book = extract_bytes(
        package_part("<sheetData/>", Some(("xl/vendor.xml", xml))),
        &Limits::default(),
    )
    .unwrap();
    assert!(
        book.extension_content
            .iter()
            .all(|entry| entry.source_part != "xl/vendor.xml")
    );
    assert!(
        book.package_parts
            .iter()
            .any(|part| part.path == "xl/vendor.xml")
    );
}
