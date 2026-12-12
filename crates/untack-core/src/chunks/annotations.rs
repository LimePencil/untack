use super::{EmitError, Fragment, Output, SheetSection, SheetSource, SheetStart, fragment_end};
use crate::{
    address::CellRange,
    annotations::{self, Annotation, AnnotationSelection, Hidden},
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

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Annotation(annotations::Position),
    Picture(usize, PictureTextField),
}

#[derive(Clone, Copy)]
pub(super) struct Start {
    field: Field,
    byte: usize,
}

pub(super) struct Writer<'a, 'o, 'l> {
    pub(super) source: SheetSource<'a>,
    pub(super) start: SheetStart,
    pub(super) chunk_bytes: usize,
    pub(super) output: &'o mut Output<'l>,
}

impl<'a> Writer<'a, '_, '_> {
    pub(super) fn write(
        mut self,
        sheet: &'a Sheet,
        cells: impl Iterator<Item = &'a Cell>,
        selection: &AnnotationSelection<'_>,
        include_pictures: bool,
    ) -> Result<(), EmitError> {
        let position = match self.start.section {
            SheetSection::Annotations(start) => start.field,
            _ => Field::Annotation(annotations::Position::FIRST),
        };
        let (first_image, first_field) = match position {
            Field::Picture(image, field) => (image, field),
            Field::Annotation(position) => {
                annotations::visit(
                    sheet,
                    cells,
                    selection,
                    position,
                    &mut self,
                    |writer| Ok(writer.output.check_time()?),
                    Self::write_annotation,
                )?;
                (0, PictureTextField::Name)
            }
        };
        if include_pictures {
            self.write_pictures(sheet, selection, first_image, first_field)?;
        }
        Ok(())
    }

    fn write_annotation(
        &mut self,
        text: &str,
        annotation: Annotation<'_>,
        hidden: Hidden,
        position: annotations::Position,
    ) -> Result<(), EmitError> {
        let (kind, invisible) = match &annotation {
            Annotation::Comment { .. } => ("comment", false),
            Annotation::ThreadedComment { .. } => ("threaded_comment", false),
            Annotation::Drawing { hidden, .. } => ("drawing", *hidden == Some(true)),
        };
        self.write_text(
            Field::Annotation(position),
            text,
            &annotation,
            hidden,
            (kind, annotation.range(), invisible),
        )
    }

    fn write_pictures(
        &mut self,
        sheet: &Sheet,
        selection: &AnnotationSelection<'_>,
        first_image: usize,
        first_field: PictureTextField,
    ) -> Result<(), EmitError> {
        for (index, image) in sheet.images.iter().enumerate().skip(first_image) {
            self.output.check_time()?;
            if !selection.include_hidden && image.hidden == Some(true) {
                continue;
            }
            let Some(hidden) = selection.anchor(image.anchor) else {
                continue;
            };
            let description_only =
                index == first_image && first_field == PictureTextField::Description;
            for text_field in [PictureTextField::Name, PictureTextField::Description] {
                let text = match text_field {
                    PictureTextField::Name if description_only => continue,
                    PictureTextField::Name => image.name.as_deref(),
                    PictureTextField::Description => image
                        .description
                        .as_deref()
                        .filter(|text| description_only || Some(*text) != image.name.as_deref()),
                };
                if let Some(text) = text {
                    self.write_text(
                        Field::Picture(index, text_field),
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
        &mut self,
        field: Field,
        text: &str,
        annotation: &impl Serialize,
        hidden: Hidden,
        (kind, anchor, invisible): (&str, Option<CellRange>, bool),
    ) -> Result<(), EmitError> {
        let mut start = match self.start.section {
            SheetSection::Annotations(position) if position.field == field => position.byte,
            _ => 0,
        };
        if start == 0 && text.trim().is_empty() {
            return Ok(());
        }
        while start < text.len() {
            self.output.mark_start(SheetStart {
                sheet_index: self.start.sheet_index,
                section: SheetSection::Annotations(Start { field, byte: start }),
            });
            let end = fragment_end(text, start, self.chunk_bytes);
            let fragment = Fragment::new(start..end, text.len());
            let context_text = (self.source.with_context && !self.output.skipping()).then(|| {
                super::context::annotation(
                    self.source,
                    kind,
                    anchor,
                    invisible || hidden.row || hidden.column,
                    &text[start..end],
                    &fragment,
                )
            });
            self.output.line(&AnnotationRecord {
                source: self.source,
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
}
