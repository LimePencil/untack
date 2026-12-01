//! DrawingML content extraction: shape text and pictures. No drawing actions or
//! macros are executed, and linked pictures are never fetched.

use super::*;
use std::collections::btree_map::Entry;

const XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
const STRICT_XDR: &str = "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing";
const BETA_XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/3/spreadsheetDrawing";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const STRICT_A: &str = "http://purl.oclc.org/ooxml/drawingml/main";

pub(super) fn drawing(node: &XmlNode, local: &str) -> bool {
    node.local_name() == local && matches!(node.namespace(), Some(XDR | STRICT_XDR))
}

pub(super) fn text_node(node: &XmlNode, local: &str) -> bool {
    node.local_name() == local && matches!(node.namespace(), Some(A | STRICT_A))
}

pub(super) fn child<'a>(node: &'a XmlNode, local: &str) -> Option<&'a XmlNode> {
    node.children.iter().find(|node| drawing(node, local))
}

fn marker(node: &XmlNode) -> Option<CellAddress> {
    let row = child(node, "row")?.text.trim().parse().ok()?;
    let column = child(node, "col")?.text.trim().parse().ok()?;
    CellAddress::from_zero_based(row, column).ok()
}

pub(super) fn anchor(node: &XmlNode) -> Option<CellRange> {
    let start = marker(child(node, "from")?)?;
    match child(node, "to") {
        Some(to) => CellRange::new(start, marker(to)?).ok(),
        None => Some(CellRange::single(start)),
    }
}

pub(super) fn append(
    text: &mut String,
    value: &str,
    budget: &Budget<'_>,
) -> Result<(), PackageError> {
    let size = text
        .len()
        .checked_add(value.len())
        .ok_or_else(|| malformed("drawing text overflow"))?;
    Limits::check(
        "individual string bytes",
        size as u64,
        budget.limits.max_string_bytes,
    )?;
    budget.check_time()?;
    text.push_str(value);
    Ok(())
}

pub(super) fn append_paragraph(
    paragraph: &XmlNode,
    text: &mut String,
    budget: &Budget<'_>,
) -> Result<(), PackageError> {
    for run in &paragraph.children {
        budget.check_time()?;
        if text_node(run, "br") {
            append(text, "\n", budget)?;
        } else if text_node(run, "r") || text_node(run, "fld") {
            for leaf in run.children.iter().filter(|node| text_node(node, "t")) {
                append(text, &leaf.text, budget)?;
            }
        }
    }
    Ok(())
}

/// A `pic` element with the anchor and visibility that it inherits.
struct Picture<'a> {
    node: &'a XmlNode,
    properties: Option<&'a XmlNode>,
    anchor: Option<CellRange>,
    hidden: Option<bool>,
}

/// Walk the shapes under one anchor or group. Shape text goes to `texts`.
/// Pictures, including those inside groups, go to `pictures`.
fn walk<'a>(
    node: &'a XmlNode,
    position: Option<CellRange>,
    parent_hidden: Option<bool>,
    part: &str,
    texts: &mut Vec<DrawingText>,
    pictures: &mut Vec<Picture<'a>>,
    budget: &mut Budget<'_>,
) -> Result<(), PackageError> {
    for shape in &node.children {
        budget.check_time()?;
        let group = drawing(shape, "grpSp");
        let picture = drawing(shape, "pic");
        if !group && !picture && !drawing(shape, "sp") {
            continue;
        }
        let nv = child(
            shape,
            match (group, picture) {
                (true, _) => "nvGrpSpPr",
                (_, true) => "nvPicPr",
                _ => "nvSpPr",
            },
        )
        .and_then(|node| child(node, "cNvPr"));
        let own_hidden = nv
            .map(|node| optional_bool(node, "hidden"))
            .transpose()?
            .flatten();
        let hidden = crate::images::inherit_hidden(parent_hidden, own_hidden);
        if group {
            walk(shape, position, hidden, part, texts, pictures, budget)?;
            continue;
        }
        if picture {
            budget.metadata_item()?;
            pictures.push(Picture {
                node: shape,
                properties: nv,
                anchor: position,
                hidden,
            });
            continue;
        }
        let Some(body) = child(shape, "txBody") else {
            continue;
        };
        let mut paragraphs = Vec::new();
        for paragraph in body.children.iter().filter(|node| text_node(node, "p")) {
            budget.metadata_item()?;
            let mut text = String::new();
            append_paragraph(paragraph, &mut text, budget)?;
            budget.text(&text)?;
            paragraphs.push(text);
        }
        if !paragraphs.iter().any(|text| !text.is_empty()) {
            continue;
        }
        let name = nv.and_then(|node| node.attr("name"));
        budget.metadata_item()?;
        texts.push(DrawingText {
            hidden,
            name: copied_option(name, budget)?,
            anchor: position,
            paragraphs,
            source_part: copied(part, budget)?,
        });
    }
    Ok(())
}

/// Read one drawing part: its shape text goes to `texts` and its pictures are
/// returned.
fn parse<'a>(
    document: &'a XmlDocument,
    part: &str,
    texts: &mut Vec<DrawingText>,
    budget: &mut Budget<'_>,
) -> Result<Vec<Picture<'a>>, PackageError> {
    if !drawing(&document.root, "wsDr") {
        return Err(malformed(format!(
            "invalid worksheet drawing root in {part}"
        )));
    }
    let mut pictures = Vec::new();
    for node in &document.root.children {
        budget.check_time()?;
        if drawing(node, "twoCellAnchor")
            || drawing(node, "oneCellAnchor")
            || drawing(node, "absoluteAnchor")
        {
            walk(node, anchor(node), None, part, texts, &mut pictures, budget)?;
        }
    }
    Ok(pictures)
}

pub(super) fn extract(
    package: &Package,
    root: &XmlNode,
    relationships: &[Relationship],
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
    features: &mut Features,
) -> Result<(), PackageError> {
    for node in children(root, "drawing") {
        let binding = (|| {
            let id = relationship_id(node)
                .ok_or_else(|| malformed("worksheet drawing has no relationship id"))?;
            let rel = relationship(relationships, id)?;
            if !standard_relationship(rel, "drawing") {
                return Err(malformed(format!(
                    "drawing {id} has wrong relationship type"
                )));
            }
            internal_target(rel)
        })();
        let part = match binding {
            Ok(part) => part,
            Err(cause) if can_recover_part(&cause, budget) => {
                mark(features, "drawings", &sheet.part, true);
                diagnostic(
                    &mut sheet.diagnostics,
                    budget,
                    "unavailable_sheet_drawing",
                    &cause.to_string(),
                    &sheet.part,
                    None,
                    Severity::Warning,
                )?;
                continue;
            }
            Err(cause) => return Err(cause),
        };
        let document = if budget.include_charts {
            xml_part_with_charts(package, part, budget).map(|document| (document, None))
        } else {
            inventory::read_observed_xml(package, part, budget, inventory::Capture::SummaryOnly)
        }
        .and_then(|(document, pending)| {
            if drawing(&document.root, "wsDr") || document.root.is(BETA_XDR, "wsDr") {
                Ok((document, pending))
            } else {
                Err(malformed(format!(
                    "invalid worksheet drawing root in {part}"
                )))
            }
        });
        let Some((document, pending)) = recover_optional_part(
            document,
            part,
            "unavailable_sheet_drawing",
            &mut sheet.diagnostics,
            budget,
        )?
        else {
            mark(features, "drawings", part, true);
            continue;
        };
        if document.root.is(BETA_XDR, "wsDr") {
            mark(features, "drawings", part, true);
            mark(features, "extensions", part, true);
            diagnostic(
                &mut sheet.diagnostics,
                budget,
                "pre_release_drawingml",
                "Pre-release Excel 2007 drawing XML is retained as source metadata; its layout and text are not interpreted",
                part,
                None,
                Severity::Warning,
            )?;
            budget.observed_xml_parts.remember(part, document, pending);
            continue;
        }
        let before = sheet.drawing_text.len();
        let parsed_pictures = parse(&document, part, &mut sheet.drawing_text, budget);
        if sheet.drawing_text.len() != before {
            mark(features, "drawing_text", part, false);
        }
        let Some(pictures) = recover_optional_part(
            parsed_pictures,
            part,
            "unavailable_sheet_drawing",
            &mut sheet.diagnostics,
            budget,
        )?
        else {
            mark(features, "drawings", part, true);
            continue;
        };
        if budget.include_charts {
            chart_content::extract(package, &document, part, sheet, budget, features)?;
        }
        if !pictures.is_empty() {
            let drawing_relationships = package.relationships(part)?;
            for picture in pictures {
                let image = resolve_picture(
                    package,
                    part,
                    &drawing_relationships,
                    picture,
                    sheet,
                    budget,
                );
                if let Some(image) = recover_optional_part(
                    image,
                    part,
                    "unavailable_sheet_drawing",
                    &mut sheet.diagnostics,
                    budget,
                )? {
                    sheet.images.push(image);
                }
            }
        }
        budget.observed_xml_parts.remember(part, document, pending);
    }
    Ok(())
}

fn resolve_picture(
    package: &Package,
    part: &str,
    relationships: &[Relationship],
    picture: Picture<'_>,
    sheet: &mut Sheet,
    budget: &mut Budget<'_>,
) -> Result<SheetImage, PackageError> {
    let blip = child(picture.node, "blipFill")
        .and_then(|fill| fill.children.iter().find(|node| text_node(node, "blip")));
    let text = |name: &str| {
        picture
            .properties
            .and_then(|node| node.attr(name))
            .filter(|v| !v.trim().is_empty())
    };
    let mut image = SheetImage {
        name: copied_option(text("name"), budget)?,
        description: copied_option(text("descr"), budget)?,
        title: copied_option(text("title"), budget)?,
        hidden: picture.hidden,
        anchor: picture.anchor,
        drawing_part: copied(part, budget)?,
        ..SheetImage::default()
    };
    let Some(id) = blip.and_then(|node| {
        relationship_attr(node, "embed").or_else(|| relationship_attr(node, "link"))
    }) else {
        diagnostic(
            &mut sheet.diagnostics,
            budget,
            "image_reference_missing",
            "A drawing picture has no picture relationship",
            part,
            None,
            Severity::Warning,
        )?;
        return Ok(image);
    };
    let Some(rel) = relationships.iter().find(|rel| rel.id == id) else {
        diagnostic(
            &mut sheet.diagnostics,
            budget,
            "image_reference_missing",
            &format!("A drawing picture refers to the missing relationship {id}"),
            part,
            None,
            Severity::Warning,
        )?;
        return Ok(image);
    };
    if standard_relationship(rel, "image") {
        if rel.target_mode == TargetMode::External {
            image.source = ImageSource::Linked {
                target: copied(&rel.target, budget)?,
            };
            return Ok(image);
        }
        if let Some(target) = rel
            .resolved_target
            .as_deref()
            .filter(|target| crate::images::is_picture_part(package, target))
        {
            image.source = ImageSource::Part {
                path: copied(target, budget)?,
            };
            return Ok(image);
        }
    }
    diagnostic(
        &mut sheet.diagnostics,
        budget,
        "image_part_missing",
        &format!(
            "Picture relationship {id} has an invalid picture target or relationship type ({})",
            rel.target
        ),
        part,
        None,
        Severity::Warning,
    )?;
    Ok(image)
}

/// Read each picture part once, however many pictures show it, and record
/// what its bytes say on every picture that shows it. The parts become
/// extracted `images` content.
pub(super) fn describe_pictures(
    package: &Package,
    sheets: &mut [Sheet],
    budget: &mut Budget<'_>,
    features: &mut Features,
    supported: &mut BTreeSet<String>,
) -> Result<(), PackageError> {
    let mut described = BTreeMap::new();
    for image in sheets.iter_mut().flat_map(|sheet| &mut sheet.images) {
        let ImageSource::Part { path } = &image.source else {
            continue;
        };
        let stored = match described.entry(path.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let bytes = package.read_part(path)?;
                budget.check_time()?;
                let declared = package
                    .content_type(path)
                    .map_or(ImageFormat::Unknown, crate::images::declared_format);
                mark(features, "images", path, false);
                supported.insert(path.clone());
                entry.insert(crate::images::describe(&bytes, declared))
            }
        };
        stored.record(image);
        if let Some(content_type) = &image.content_type {
            budget.text(content_type)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(body: &str) -> XmlDocument {
        parse_xml(
            format!(
                r#"<x:wsDr xmlns:x="{XDR}" xmlns:a="{A}" xmlns:f="urn:foreign">{body}</x:wsDr>"#
            )
            .as_bytes(),
            &Limits::default(),
        )
        .unwrap()
    }

    #[test]
    fn drawing_text_preserves_runs_fields_breaks_and_group_paragraphs() {
        let document = document(
            r#"<x:twoCellAnchor><x:from><x:row>2</x:row><x:col>1</x:col></x:from><x:to><x:row>4</x:row><x:col>3</x:col></x:to><x:grpSp><x:nvGrpSpPr><x:cNvPr hidden="1"/></x:nvGrpSpPr><x:sp><x:nvSpPr><x:cNvPr name="Instructions" hidden="false"/></x:nvSpPr><x:txBody><a:p><a:r><a:t>one </a:t></a:r><a:fld><a:t>two</a:t></a:fld><a:br/><a:r><a:t>three</a:t></a:r></a:p><a:p/><a:p><a:r><a:t>last</a:t></a:r></a:p></x:txBody></x:sp></x:grpSp></x:twoCellAnchor>"#,
        );
        let limits = Limits::default();
        let mut budget = Budget::new(&limits, Instant::now());
        let mut output = Vec::new();
        parse(
            &document,
            "xl/drawings/drawing1.xml",
            &mut output,
            &mut budget,
        )
        .unwrap();
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].name.as_deref(), Some("Instructions"));
        assert_eq!(output[0].hidden, Some(true));
        assert_eq!(output[0].anchor, Some("B3:D5".parse().unwrap()));
        assert_eq!(output[0].paragraphs, ["one two\nthree", "", "last"]);
    }

    #[test]
    fn drawing_text_ignores_foreign_lookalikes_and_retains_absolute_text() {
        let document = document(
            r#"<x:absoluteAnchor><f:sp><x:txBody><a:p><a:r><a:t>fake shape</a:t></a:r></a:p></x:txBody></f:sp><x:sp><x:txBody><a:p><f:r><a:t>fake run</a:t></f:r><a:r><f:t>fake text</f:t><a:t>real</a:t></a:r></a:p></x:txBody></x:sp></x:absoluteAnchor>"#,
        );
        let limits = Limits::default();
        let mut budget = Budget::new(&limits, Instant::now());
        let mut output = Vec::new();
        parse(&document, "d.xml", &mut output, &mut budget).unwrap();
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].paragraphs, ["real"]);
        assert_eq!(output[0].anchor, None);
    }

    #[test]
    fn drawing_text_obeys_string_total_and_time_limits() {
        let document = document(
            r#"<x:absoluteAnchor><x:sp><x:txBody><a:p><a:r><a:t>123</a:t></a:r><a:r><a:t>456</a:t></a:r></a:p></x:txBody></x:sp></x:absoluteAnchor>"#,
        );
        for limits in [
            Limits {
                max_string_bytes: 5,
                ..Limits::default()
            },
            Limits {
                max_decoded_text_bytes: 5,
                ..Limits::default()
            },
            Limits {
                max_processing_millis: 0,
                ..Limits::default()
            },
        ] {
            let mut output = Vec::new();
            let mut budget = Budget::new(&limits, Instant::now());
            assert!(parse(&document, "d.xml", &mut output, &mut budget).is_err());
        }
    }
}
