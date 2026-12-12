use super::{EmitError, Fragment, Output, SheetSource, fragment_end};
use crate::{
    address::CellRange,
    annotations::{self, AnnotationSelection, Hidden},
    model::{Cell, Sheet},
};
use serde::Serialize;

#[derive(Serialize)]
#[serde(tag = "kind", rename = "picture")]
struct Picture<'a> {
    source_part: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    anchor: Option<CellRange>,
    image_id: &'a str,
    text_field: PictureTextField,
    #[serde(skip_serializing_if = "Option::is_none")]
    hidden: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum PictureTextField {
    Name,
    Description,
}

#[derive(Serialize)]
struct AnnotationRecord<'a, T> {
    #[serde(flatten)]
    source: SheetSource<'a>,
    #[serde(flatten)]
    annotation: &'a T,
    #[serde(flatten)]
    hidden: Hidden,
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    fragment: Option<Fragment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    context_text: Option<String>,
}

pub(super) fn write<'a>(
    source: SheetSource<'a>,
    sheet: &'a Sheet,
    cells: impl Iterator<Item = &'a Cell>,
    selection: &AnnotationSelection<'_>,
    chunk_bytes: usize,
    output: &mut Output<'_>,
) -> Result<(), EmitError> {
    annotations::visit(
        sheet,
        cells,
        selection,
        output,
        |output| Ok(output.check_time()?),
        |output, text, annotation, hidden| {
            use annotations::Annotation;
            let (kind, invisible) = match &annotation {
                Annotation::Comment { .. } => ("comment", false),
                Annotation::ThreadedComment { .. } => ("threaded_comment", false),
                Annotation::Drawing { hidden, .. } => ("drawing", *hidden == Some(true)),
            };
            write_text(
                output,
                source,
                chunk_bytes,
                text,
                &annotation,
                hidden,
                (kind, annotation.range(), invisible),
            )
        },
    )
}

pub(super) fn write_pictures(
    source: SheetSource<'_>,
    sheet: &Sheet,
    selection: &AnnotationSelection<'_>,
    chunk_bytes: usize,
    output: &mut Output<'_>,
) -> Result<(), EmitError> {
    for image in &sheet.images {
        output.check_time()?;
        if !selection.include_hidden && image.hidden == Some(true) {
            continue;
        }
        let Some(hidden) = selection.anchor(image.anchor) else {
            continue;
        };
        let name = image.name.as_deref();
        let description = image
            .description
            .as_deref()
            .filter(|text| Some(*text) != name);
        for (text_field, text) in [
            (PictureTextField::Name, name),
            (PictureTextField::Description, description),
        ] {
            if let Some(text) = text {
                write_text(
                    output,
                    source,
                    chunk_bytes,
                    text,
                    &Picture {
                        source_part: &image.drawing_part,
                        anchor: image.anchor,
                        image_id: &image.id,
                        text_field,
                        hidden: image.hidden,
                    },
                    hidden,
                    ("picture", image.anchor, image.hidden == Some(true)),
                )?;
            }
        }
    }
    Ok(())
}

fn write_text(
    output: &mut Output<'_>,
    source: SheetSource<'_>,
    chunk_bytes: usize,
    text: &str,
    annotation: &impl Serialize,
    hidden: Hidden,
    (kind, anchor, invisible): (&str, Option<CellRange>, bool),
) -> Result<(), EmitError> {
    if text.trim().is_empty() {
        return Ok(());
    }
    let mut start = 0;
    while start < text.len() {
        let end = fragment_end(text, start, chunk_bytes);
        let fragment = Fragment::new(start..end, text.len());
        let context_text = (source.with_context && !output.skipping()).then(|| {
            super::context::annotation(
                source,
                kind,
                anchor,
                invisible || hidden.row || hidden.column,
                &text[start..end],
                &fragment,
            )
        });
        output.line(&AnnotationRecord {
            source,
            annotation,
            hidden,
            text: &text[start..end],
            fragment,
            context_text,
        })?;
        start = end;
    }
    Ok(())
}
