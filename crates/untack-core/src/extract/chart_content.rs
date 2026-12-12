//! Worksheet charts backed by saved ChartML text and point caches.

use super::{drawing_text, *};

use crate::xml::{CHART_NS as C, STRICT_CHART_NS as STRICT_C};

pub(super) const UNAVAILABLE: &str = "chart_content_unavailable";
const CX: &str = "http://schemas.microsoft.com/office/drawing/2014/chartex";
const CX_REL: &str = "http://schemas.microsoft.com/office/2014/relationships/chartEx";

fn chart(node: &XmlNode, local: &str) -> bool {
    node.local_name() == local && matches!(node.namespace(), Some(C | STRICT_C))
}

fn child<'a>(node: &'a XmlNode, local: &str) -> Option<&'a XmlNode> {
    node.children.iter().find(|node| chart(node, local))
}

fn plot_kind(node: &XmlNode) -> Option<&'static str> {
    if !matches!(node.namespace(), Some(C | STRICT_C)) {
        return None;
    }
    Some(match node.local_name() {
        "areaChart" | "area3DChart" => "area",
        "barChart" | "bar3DChart" => match child(node, "barDir").and_then(|dir| dir.attr("val")) {
            Some("col") => "column",
            _ => "bar",
        },
        "bubbleChart" => "bubble",
        "doughnutChart" => "doughnut",
        "lineChart" | "line3DChart" => "line",
        "ofPieChart" => "of_pie",
        "pieChart" | "pie3DChart" => "pie",
        "radarChart" => "radar",
        "scatterChart" => "scatter",
        "stockChart" => "stock",
        "surfaceChart" | "surface3DChart" => "surface",
        _ => return None,
    })
}

fn cache<'a>(node: &'a XmlNode, missing_cache: &mut bool) -> Option<&'a XmlNode> {
    for source in &node.children {
        if !matches!(source.namespace(), Some(C | STRICT_C)) {
            continue;
        }
        let cache_name = match source.local_name() {
            "strRef" => "strCache",
            "numRef" => "numCache",
            "multiLvlStrRef" => "multiLvlStrCache",
            "strLit" | "numLit" => return Some(source),
            _ => continue,
        };
        let saved = child(source, cache_name);
        *missing_cache |= saved.is_none()
            && child(source, "f").is_some_and(|formula| !formula.text.trim().is_empty());
        return saved;
    }
    None
}

fn pt_value(point: &XmlNode) -> Result<(u32, &str), PackageError> {
    let index = uint(required_attr(point, "idx")?, "chart point index")?;
    let value = child(point, "v").ok_or_else(|| malformed("chart point has no saved value"))?;
    Ok((index, &value.text))
}

fn category_levels(
    cache: &XmlNode,
    budget: &mut Budget<'_>,
) -> Result<Vec<ChartPoint>, PackageError> {
    let mut positions = BTreeMap::<u32, Vec<(usize, &str)>>::new();
    for (level, node) in cache
        .children
        .iter()
        .filter(|node| chart(node, "lvl"))
        .enumerate()
    {
        budget.check_time()?;
        for point in node.children.iter().filter(|node| chart(node, "pt")) {
            budget.metadata_item()?;
            let (index, text) = pt_value(point)?;
            let labels = positions.entry(index).or_default();
            if labels
                .last()
                .is_some_and(|(previous, _)| *previous == level)
            {
                return Err(malformed(
                    "duplicate chart point index within a category level",
                ));
            }
            labels.push((level, text));
        }
    }

    // ChartML stores the leaf level first. Parent groups carry forward only
    // across positions for which some level saved a point.
    let mut parents = BTreeMap::new();
    let mut points = Vec::new();
    for (index, labels) in positions {
        budget.check_time()?;
        let mut leaf = "";
        for (level, label) in labels {
            if level == 0 {
                leaf = label;
            } else if label.is_empty() {
                parents.remove(&level);
            } else {
                parents.insert(level, label);
            }
        }
        let mut value = String::new();
        for label in parents
            .values()
            .rev()
            .copied()
            .chain(Some(leaf))
            .filter(|label| !label.is_empty())
        {
            if !value.is_empty() {
                drawing_text::append(&mut value, " / ", budget)?;
            }
            drawing_text::append(&mut value, label, budget)?;
        }
        budget.text(&value)?;
        points.push(ChartPoint { index, value });
    }
    Ok(points)
}

fn point_list(
    source: Option<&XmlNode>,
    missing_cache: &mut bool,
    budget: &mut Budget<'_>,
) -> Result<Vec<ChartPoint>, PackageError> {
    let Some(cache) = source.and_then(|node| cache(node, missing_cache)) else {
        return Ok(Vec::new());
    };
    if chart(cache, "multiLvlStrCache") {
        return category_levels(cache, budget);
    }
    let mut values = BTreeMap::new();
    for point in cache.children.iter().filter(|node| chart(node, "pt")) {
        budget.metadata_item()?;
        let (index, value) = pt_value(point)?;
        if values.insert(index, copied(value, budget)?).is_some() {
            return Err(malformed("duplicate chart point index"));
        }
    }
    Ok(values
        .into_iter()
        .map(|(index, value)| ChartPoint { index, value })
        .collect())
}

fn saved_text(
    tx: Option<&XmlNode>,
    missing_cache: &mut bool,
    budget: &mut Budget<'_>,
) -> Result<Option<String>, PackageError> {
    let Some(tx) = tx else { return Ok(None) };
    if let Some(rich) = child(tx, "rich") {
        let mut paragraphs = rich
            .children
            .iter()
            .filter(|p| drawing_text::text_node(p, "p"));
        let Some(first) = paragraphs.next() else {
            return Ok(None);
        };
        let mut result = String::new();
        for (i, paragraph) in std::iter::once(first).chain(paragraphs).enumerate() {
            if i > 0 {
                drawing_text::append(&mut result, "\n", budget)?;
            }
            drawing_text::append_paragraph(paragraph, &mut result, budget)?;
        }
        budget.text(&result)?;
        return Ok(Some(result));
    }
    if let Some(value) = child(tx, "v") {
        return Ok(Some(copied(&value.text, budget)?));
    }
    Ok(point_list(Some(tx), missing_cache, budget)?
        .into_iter()
        .next()
        .map(|point| point.value))
}

fn parse(
    document: &XmlDocument,
    part: &str,
    anchor: Option<CellRange>,
    budget: &mut Budget<'_>,
) -> Result<(Chart, bool), PackageError> {
    let root = &document.root;
    if !chart(root, "chartSpace") {
        return Err(malformed("invalid chartSpace root"));
    }
    let chart_node = child(root, "chart").ok_or_else(|| malformed("missing chart element"))?;
    let plot_area =
        child(chart_node, "plotArea").ok_or_else(|| malformed("missing chart plot area"))?;
    budget.metadata_item()?;
    let mut missing_cache = false;
    let title = saved_text(
        child(chart_node, "title").and_then(|node| child(node, "tx")),
        &mut missing_cache,
        budget,
    )?;
    let mut series = Vec::new();
    for plot in &plot_area.children {
        budget.check_time()?;
        let Some(kind) = plot_kind(plot) else {
            continue;
        };
        let (category, value) = match kind {
            "scatter" | "bubble" => ("xVal", "yVal"),
            _ => ("cat", "val"),
        };
        for ser in plot.children.iter().filter(|node| chart(node, "ser")) {
            budget.metadata_item()?;
            series.push(ChartSeries {
                kind: copied(kind, budget)?,
                name: saved_text(child(ser, "tx"), &mut missing_cache, budget)?,
                categories: point_list(child(ser, category), &mut missing_cache, budget)?,
                values: point_list(child(ser, value), &mut missing_cache, budget)?,
                bubble_sizes: if kind == "bubble" {
                    point_list(child(ser, "bubbleSize"), &mut missing_cache, budget)?
                } else {
                    Vec::new()
                },
            });
        }
    }
    if series.is_empty() {
        return Err(malformed("chart has no supported series"));
    }
    Ok((
        Chart {
            title,
            source_part: copied(part, budget)?,
            source_offset: None,
            anchor,
            series,
        },
        missing_cache,
    ))
}

struct Reference<'a> {
    node: Option<&'a XmlNode>,
    namespace: &'a str,
    anchor: Option<CellRange>,
    invalid_anchor: bool,
}

fn references<'a>(
    parent: &'a XmlNode,
    anchor: Option<CellRange>,
    invalid_anchor: bool,
    found: &mut Vec<Reference<'a>>,
    budget: &Budget<'_>,
) -> Result<(), PackageError> {
    for node in &parent.children {
        budget.check_time()?;
        if drawing_text::drawing(node, "grpSp") {
            references(node, anchor, invalid_anchor, found, budget)?;
        }
        if !drawing_text::drawing(node, "graphicFrame") {
            continue;
        }
        let Some(data) = node
            .children
            .iter()
            .find(|n| drawing_text::text_node(n, "graphic"))
            .and_then(|graphic| {
                graphic
                    .children
                    .iter()
                    .find(|n| drawing_text::text_node(n, "graphicData"))
            })
        else {
            continue;
        };
        if let Some(namespace @ (C | STRICT_C | CX)) = data.attr("uri") {
            found.push(Reference {
                node: data
                    .children
                    .iter()
                    .find(|node| node.is(namespace, "chart")),
                namespace,
                anchor,
                invalid_anchor,
            });
        }
    }
    Ok(())
}

fn optional_failure(
    error: PackageError,
    part: &str,
    sheet: &mut Sheet,
    features: &mut Features,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    if matches!(
        error,
        PackageError::Limit(_) | PackageError::Xml(XmlError::Limit(_))
    ) {
        return Err(error);
    }
    mark(features, "chart_content", part, true);
    diagnostic(
        &mut sheet.diagnostics,
        budget,
        UNAVAILABLE,
        &error.to_string(),
        part,
        None,
        Severity::Warning,
    )
}

pub(super) fn extract(
    package: &Package,
    document: &XmlDocument,
    drawing_part: &str,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    let mut found = Vec::new();
    for node in &document.root.children {
        budget.check_time()?;
        let two_cell = drawing_text::drawing(node, "twoCellAnchor");
        let one_cell = drawing_text::drawing(node, "oneCellAnchor");
        let absolute = drawing_text::drawing(node, "absoluteAnchor");
        if two_cell || one_cell || absolute {
            let position = if two_cell {
                drawing_text::anchor(node).filter(|_| drawing_text::child(node, "to").is_some())
            } else if one_cell {
                drawing_text::anchor(node).filter(|_| drawing_text::child(node, "to").is_none())
            } else {
                None
            };
            references(
                node,
                position,
                !absolute && position.is_none(),
                &mut found,
                budget,
            )?;
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    let relationships = match package.relationships(drawing_part) {
        Ok(relationships) => relationships,
        Err(error) => return optional_failure(error, drawing_part, sheet, features, budget),
    };
    for reference in found {
        budget.check_time()?;
        let target = (|| {
            let id = reference.node.and_then(relationship_id).ok_or_else(|| {
                malformed("chart frame has no valid chart relationship reference")
            })?;
            let rel = relationship(&relationships, id)?;
            let is_chart = if reference.namespace == CX {
                rel.relationship_type == CX_REL
            } else {
                standard_relationship(rel, "chart")
            };
            if !is_chart {
                return Err(malformed("chart frame has the wrong relationship type"));
            }
            internal_target(rel)
        })();
        let part = match target {
            Ok(part) => part,
            Err(error) => {
                optional_failure(error, drawing_part, sheet, features, budget)?;
                continue;
            }
        };
        if reference.namespace == CX {
            optional_failure(
                malformed("extended chart format is unsupported"),
                part,
                sheet,
                features,
                budget,
            )?;
            continue;
        }
        let result = xml_part_with_charts(package, part, budget)
            .and_then(|document| parse(&document, part, reference.anchor, budget));
        match result {
            Ok((chart, missing_cache)) => {
                mark(features, "chart_content", part, missing_cache);
                if missing_cache {
                    diagnostic(
                        &mut sheet.diagnostics,
                        budget,
                        "chart_cache_unavailable",
                        "Chart data references a formula without a saved cache",
                        part,
                        None,
                        Severity::Warning,
                    )?;
                }
                if reference.invalid_anchor {
                    optional_failure(
                        malformed("invalid chart cell anchor"),
                        drawing_part,
                        sheet,
                        features,
                        budget,
                    )?;
                }
                sheet.charts.push(chart);
            }
            Err(error) => optional_failure(error, part, sheet, features, budget)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::{ZipWriter, write::SimpleFileOptions};

    const CHART_PART: &str = "xl/objects/saved.xml";
    const DRAWING_PART: &str = "xl/drawings/sheet.xml";
    const STRICT_XDR: &str = "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing";
    const STRICT_A: &str = "http://purl.oclc.org/ooxml/drawingml/main";

    fn workbook_parts(chart_xml: &str) -> Package {
        let types = format!(
            r#"<Types xmlns="{}"><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#,
            crate::xml::CONTENT_TYPES_NS,
        );
        let rels = |body: &str| {
            format!(
                r#"<Relationships xmlns="{}">{body}</Relationships>"#,
                crate::xml::PACKAGE_REL_NS
            )
        };
        let root_rel = rels(&format!(
            r#"<Relationship Id="root" Type="{REL_NS}/officeDocument" Target="xl/workbook.xml"/>"#
        ));
        let workbook = format!(
            r#"<workbook xmlns="{SPREADSHEET_NS}" xmlns:r="{REL_NS}"><sheets><sheet name="Sheet" sheetId="1" r:id="s"/></sheets></workbook>"#
        );
        let workbook_rel = rels(&format!(
            r#"<Relationship Id="s" Type="{REL_NS}/worksheet" Target="worksheets/sheet.xml"/>"#
        ));
        let sheet = format!(
            r#"<worksheet xmlns="{SPREADSHEET_NS}" xmlns:r="{REL_NS}"><sheetData/><drawing r:id="d"/></worksheet>"#
        );
        let sheet_rel = rels(&format!(
            r#"<Relationship Id="d" Type="{REL_NS}/drawing" Target="../drawings/sheet.xml"/>"#
        ));
        let drawing = format!(
            r#"<x:wsDr xmlns:x="{STRICT_XDR}" xmlns:a="{STRICT_A}" xmlns:c="{STRICT_C}" xmlns:r="{STRICT_REL_NS}" xmlns:f="urn:foreign">
              <x:twoCellAnchor>
                <x:from><x:row>2</x:row><x:col>1</x:col></x:from>
                <x:to><x:row>4</x:row><x:col>3</x:col></x:to>
                <x:graphicFrame><a:graphic><a:graphicData uri="{STRICT_C}"><c:chart r:id="c"/></a:graphicData></a:graphic></x:graphicFrame>
              </x:twoCellAnchor>
              <x:absoluteAnchor>
                <f:graphicFrame><a:graphic><a:graphicData uri="{STRICT_C}"><c:chart r:id="bad"/></a:graphicData></a:graphic></f:graphicFrame>
              </x:absoluteAnchor>
              <x:absoluteAnchor>
                <x:graphicFrame><a:graphic><a:graphicData uri="{STRICT_C}"><c:chart r:id="external"/></a:graphicData></a:graphic></x:graphicFrame>
              </x:absoluteAnchor>
            </x:wsDr>"#
        );
        let drawing_rel = rels(&format!(
            r#"<Relationship Id="c" Type="{STRICT_REL_NS}/chart" Target="../objects/saved.xml"/><Relationship Id="external" Type="{STRICT_REL_NS}/chart" TargetMode="External" Target="https://example.invalid/chart.xml"/>"#
        ));

        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (part, xml) in [
            ("[Content_Types].xml", types.as_str()),
            ("_rels/.rels", &root_rel),
            ("xl/workbook.xml", &workbook),
            ("xl/_rels/workbook.xml.rels", &workbook_rel),
            ("xl/worksheets/sheet.xml", &sheet),
            ("xl/worksheets/_rels/sheet.xml.rels", &sheet_rel),
            (DRAWING_PART, &drawing),
            ("xl/drawings/_rels/sheet.xml.rels", &drawing_rel),
            (CHART_PART, chart_xml),
        ] {
            writer
                .start_file(part, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(xml.as_bytes()).unwrap();
        }
        Package::from_bytes(writer.finish().unwrap().into_inner(), &Limits::default()).unwrap()
    }

    #[test]
    fn chart_opt_in_follows_strict_anchors_and_reads_sparse_saved_values() {
        let package = workbook_parts(&format!(
            r#"<c:chartSpace xmlns:c="{STRICT_C}" xmlns:a="{STRICT_A}" xmlns:f="urn:foreign">
              <c:chart>
                <c:title><c:tx><c:rich><a:p><a:r><a:t>Saved </a:t></a:r><a:fld><a:t>title</a:t></a:fld></a:p><a:p><a:r><a:t>line two</a:t></a:r></a:p></c:rich></c:tx></c:title>
                <c:plotArea>
                  <c:barChart><c:barDir val="col"/><c:ser>
                    <c:tx><c:strRef><c:f>NeverEvaluate()</c:f><c:strCache><c:pt idx="0"><c:v>Last year</c:v></c:pt></c:strCache></c:strRef></c:tx>
                    <c:cat><c:strLit><c:pt idx="8"><c:v>August</c:v></c:pt><c:pt idx="1"><c:v>January</c:v></c:pt></c:strLit></c:cat>
                    <c:val><c:numRef><c:numCache>
                      <c:pt idx="8"><c:v>1.20e+03</c:v></c:pt>
                      <f:pt idx="4"><c:v>foreign point</c:v></f:pt>
                      <c:pt idx="1"><c:v>2.00</c:v></c:pt>
                    </c:numCache></c:numRef></c:val>
                  </c:ser></c:barChart>
                  <c:scatterChart><c:ser><c:tx><c:v>Scatter</c:v></c:tx>
                    <c:xVal><c:numLit><c:pt idx="3"><c:v>2.5</c:v></c:pt></c:numLit></c:xVal>
                    <c:yVal><c:numLit><c:pt idx="3"><c:v>5.0</c:v></c:pt></c:numLit></c:yVal>
                  </c:ser></c:scatterChart>
                </c:plotArea>
              </c:chart>
            </c:chartSpace>"#
        ));
        let limits = Limits::default();
        let mut budget = Budget::new(&limits, Instant::now());
        let workbook = extract_package(&package, None, &mut budget, None).unwrap();
        assert!(workbook.sheets[0].charts.is_empty());

        let mut budget = Budget::new(&limits, Instant::now());
        budget.include_charts = true;
        let workbook = extract_package(&package, None, &mut budget, None).unwrap();
        let sheet = &workbook.sheets[0];
        assert_eq!(sheet.charts.len(), 1);
        let diagnostics: Vec<_> = sheet
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.code == "chart_content_unavailable")
            .collect();
        assert_eq!(diagnostics.len(), 1);
        assert!(diagnostics[0].message.contains("external relationship"));
        let chart = &sheet.charts[0];
        assert_eq!(chart.source_part, CHART_PART);
        assert_eq!(chart.anchor, Some("B3:D5".parse().unwrap()));
        assert_eq!(chart.title.as_deref(), Some("Saved title\nline two"));
        assert_eq!(chart.series.len(), 2);
        let columns = &chart.series[0];
        assert_eq!(columns.kind, "column");
        assert_eq!(columns.name.as_deref(), Some("Last year"));
        assert_eq!(columns.values.len(), 2);
        assert_eq!(columns.values[0].index, 1);
        assert_eq!(columns.values[0].value, "2.00");
        assert_eq!(columns.values[1].index, 8);
        assert_eq!(columns.values[1].value, "1.20e+03");
        assert_eq!(columns.categories[1].value, "August");
        let scatter = &chart.series[1];
        assert_eq!(scatter.kind, "scatter");
        assert_eq!(scatter.categories[0].value, "2.5");
        assert_eq!(scatter.values[0].value, "5.0");
    }

    #[test]
    fn multilevel_categories_carry_parents_at_saved_positions_only() {
        let limits = Limits::default();
        let xml = format!(
            r#"<multiLvlStrCache xmlns="{C}"><ptCount val="4294967295"/>
              <lvl><pt idx="10"><v>Q2</v></pt><pt idx="2"><v>Q1</v></pt>
                <pt idx="4294967295"><v>Q3</v></pt></lvl>
              <lvl><pt idx="1"><v>North</v></pt><pt idx="100"><v>South</v></pt></lvl>
              <lvl><pt idx="1"><v>Americas</v></pt></lvl>
            </multiLvlStrCache>"#
        );
        let document = parse_xml(xml.as_bytes(), &limits).unwrap();
        let mut budget = Budget::new(&limits, Instant::now());
        let points = category_levels(&document.root, &mut budget).unwrap();
        assert_eq!(
            points
                .iter()
                .map(|p| (p.index, p.value.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (1, "Americas / North"),
                (2, "Americas / North / Q1"),
                (10, "Americas / North / Q2"),
                (100, "Americas / South"),
                (u32::MAX, "Americas / South / Q3"),
            ],
        );

        let limited = Limits {
            max_decoded_text_bytes: 40,
            ..limits
        };
        let mut budget = Budget::new(&limited, Instant::now());
        assert!(matches!(
            category_levels(&document.root, &mut budget),
            Err(PackageError::Limit(_))
        ));
    }

    #[test]
    fn missing_formula_caches_warn_and_retain_saved_chart_data() {
        let package = workbook_parts(&format!(
            r#"<chartSpace xmlns="{C}"><chart>
              <title><tx><strRef><f>Sheet!A1</f></strRef></tx></title>
              <plotArea><lineChart>
                <ser>
                  <tx><strRef><f>Sheet!B1</f></strRef></tx>
                  <cat><strLit><pt idx="0"><v>January</v></pt></strLit></cat>
                  <val><numRef><f>Sheet!B2</f></numRef></val>
                </ser>
                <ser><val><numLit><pt idx="0"><v>7</v></pt></numLit></val></ser>
              </lineChart></plotArea></chart></chartSpace>"#
        ));
        let limits = Limits::default();
        let mut budget = Budget::new(&limits, Instant::now());
        budget.include_charts = true;
        let workbook = extract_package(&package, None, &mut budget, None).unwrap();
        let sheet = &workbook.sheets[0];
        let diagnostic = sheet
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == "chart_cache_unavailable")
            .unwrap();
        assert_eq!(diagnostic.severity, Severity::Warning);
        assert_eq!(diagnostic.part.as_deref(), Some(CHART_PART));
        assert!(workbook.coverage.iter().any(|coverage| {
            coverage.feature == "chart_content"
                && coverage.status == CoverageStatus::PresentButUnsupported
                && coverage.parts.iter().any(|part| part == CHART_PART)
        }));
        let chart = &sheet.charts[0];
        assert!(chart.title.is_none());
        assert_eq!(chart.series.len(), 2);
        assert!(chart.series[0].name.is_none());
        assert_eq!(chart.series[0].categories[0].value, "January");
        assert!(chart.series[0].values.is_empty());
        assert_eq!(chart.series[1].values[0].value, "7");
    }

    #[test]
    fn each_formula_reference_without_a_cache_marks_the_chart_incomplete() {
        let reference = "<strRef><f>Sheet!A1</f></strRef>";
        let limits = Limits::default();
        for (title, series) in [
            (
                format!("<title><tx>{reference}</tx></title>"),
                String::new(),
            ),
            (String::new(), format!("<tx>{reference}</tx>")),
            (
                String::new(),
                "<bubbleSize><numRef><f>Sheet!A1</f></numRef></bubbleSize>".into(),
            ),
        ] {
            let xml = format!(
                r#"<chartSpace xmlns="{C}"><chart>{title}<plotArea><bubbleChart><ser>{series}</ser></bubbleChart></plotArea></chart></chartSpace>"#
            );
            let document = parse_xml(xml.as_bytes(), &limits).unwrap();
            let mut budget = Budget::new(&limits, Instant::now());
            let (_, missing_cache) = parse(&document, CHART_PART, None, &mut budget).unwrap();
            assert!(missing_cache);
        }
    }

    #[test]
    fn bubble_sizes_are_sparse_and_empty_optional_sources_do_not_warn() {
        let xml = format!(
            r#"<chartSpace xmlns="{C}"><chart><title/><plotArea><bubbleChart>
              <ser>
                <xVal><numRef><f>Sheet!A2</f><numCache/></numRef></xVal>
                <yVal><numLit><pt idx="9"><v>4</v></pt></numLit></yVal>
                <bubbleSize><numLit><pt idx="9"><v>25.0</v></pt></numLit></bubbleSize>
              </ser>
              <ser/>
            </bubbleChart></plotArea></chart></chartSpace>"#
        );
        let limits = Limits::default();
        let document = parse_xml(xml.as_bytes(), &limits).unwrap();
        let mut budget = Budget::new(&limits, Instant::now());
        let (chart, missing_cache) = parse(&document, CHART_PART, None, &mut budget).unwrap();
        assert!(!missing_cache);
        assert_eq!(chart.series[0].bubble_sizes[0].index, 9);
        assert_eq!(chart.series[0].bubble_sizes[0].value, "25.0");
        let json = serde_json::to_value(&chart.series[1]).unwrap();
        assert!(json.get("bubble_sizes").is_none());
        let decoded: ChartSeries = serde_json::from_value(json).unwrap();
        assert!(decoded.bubble_sizes.is_empty());

        let limited = Limits {
            max_metadata_items: 3,
            ..limits
        };
        let mut budget = Budget::new(&limited, Instant::now());
        assert!(matches!(
            parse(&document, CHART_PART, None, &mut budget),
            Err(PackageError::Limit(_))
        ));
    }

    #[test]
    fn malformed_chart_namespace_is_diagnostic_and_chart_limits_propagate() {
        let limits = Limits::default();
        for malformed in [
            r#"<chartSpace xmlns="urn:foreign"><chart/></chartSpace>"#,
            "<chartSpace",
        ] {
            let package = workbook_parts(malformed);
            let mut budget = Budget::new(&limits, Instant::now());
            budget.include_charts = true;
            let workbook = extract_package(&package, None, &mut budget, None).unwrap();
            let sheet = &workbook.sheets[0];
            assert!(sheet.charts.is_empty());
            assert!(sheet.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == "chart_content_unavailable"
                    && diagnostic.part.as_deref() == Some(CHART_PART)
            }));
            let coverage = workbook
                .coverage
                .iter()
                .find(|entry| entry.feature == "chart_content")
                .unwrap();
            assert_eq!(coverage.status, CoverageStatus::PresentButUnsupported);
            assert_eq!(coverage.sheet_ids, std::slice::from_ref(&sheet.id));
        }

        let chart = format!(
            r#"<chartSpace xmlns="{C}"><chart><plotArea><lineChart><ser><val><numLit><pt idx="1"><v>123</v></pt></numLit></val></ser></lineChart></plotArea></chart></chartSpace>"#
        );
        let document = parse_xml(chart.as_bytes(), &limits).unwrap();
        let limited = Limits {
            max_metadata_items: 2,
            ..Limits::default()
        };
        let mut budget = Budget::new(&limited, Instant::now());
        assert!(matches!(
            parse(&document, CHART_PART, None, &mut budget),
            Err(PackageError::Limit(_))
        ));
    }
}
