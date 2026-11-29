use crate::{
    address::{CellAddress, CellRange},
    model::{Cell, Comment, Sheet},
    query::VisibilityIndex,
};
use serde::Serialize;

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Annotation<'a> {
    Comment {
        source_part: &'a str,
        address: CellAddress,
        comment_index: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        author: Option<&'a str>,
    },
    ThreadedComment {
        source_part: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        anchor: Option<CellRange>,
        comment_index: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        comment_id: Option<&'a str>,
    },
    Drawing {
        source_part: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        anchor: Option<CellRange>,
        drawing_index: usize,
        paragraph_index: usize,
        #[serde(skip_serializing_if = "Option::is_none")]
        hidden: Option<bool>,
    },
}

impl Annotation<'_> {
    pub(crate) fn range(&self) -> Option<CellRange> {
        match self {
            Self::Comment { address, .. } => Some(CellRange::single(*address)),
            Self::ThreadedComment { anchor, .. } | Self::Drawing { anchor, .. } => *anchor,
        }
    }
}

pub(crate) struct AnnotationSelection<'a> {
    pub(crate) visibility: &'a VisibilityIndex,
    pub(crate) range: Option<CellRange>,
    pub(crate) include_hidden: bool,
}

impl AnnotationSelection<'_> {
    pub(crate) fn cell(&self, address: CellAddress) -> Option<Hidden> {
        if self.range.is_some_and(|range| !range.contains(address)) {
            return None;
        }
        let hidden = Hidden {
            row: self.visibility.row_hidden(address.row()),
            column: self.visibility.column_hidden(address.column()),
        };
        (self.include_hidden || !hidden.any()).then_some(hidden)
    }

    pub(crate) fn anchor(&self, anchor: Option<CellRange>) -> Option<Hidden> {
        let Some(anchor) = anchor else {
            return self.range.is_none().then_some(Hidden::default());
        };
        let selected = self
            .range
            .map_or(Some(anchor), |range| range.intersection(anchor))?;
        if !self.include_hidden && !self.visibility.range_has_visible_coordinate(selected) {
            return None;
        }
        Some(Hidden {
            row: self.visibility.range_rows_hidden(anchor),
            column: self.visibility.range_columns_hidden(anchor),
        })
    }
}

#[derive(Clone, Copy, Default, Serialize)]
pub(crate) struct Hidden {
    #[serde(rename = "row_hidden", skip_serializing_if = "is_false")]
    pub(crate) row: bool,
    #[serde(rename = "column_hidden", skip_serializing_if = "is_false")]
    pub(crate) column: bool,
}

impl Hidden {
    fn any(self) -> bool {
        self.row || self.column
    }
}

pub(crate) fn visit<'a, State, Error>(
    sheet: &'a Sheet,
    cells: impl Iterator<Item = &'a Cell>,
    selection: &AnnotationSelection<'_>,
    state: &mut State,
    check_time: impl Fn(&State) -> Result<(), Error>,
    mut emit: impl FnMut(&mut State, &'a str, Annotation<'a>, Hidden) -> Result<(), Error>,
) -> Result<(), Error> {
    for cell in cells.filter(|cell| !cell.comments.is_empty()) {
        check_time(state)?;
        let Some(hidden) = selection.cell(cell.address) else {
            continue;
        };
        for (index, comment) in cell.comments.iter().enumerate() {
            check_time(state)?;
            emit(
                state,
                &comment.text,
                comment_at(cell.address, index, comment),
                hidden,
            )?;
        }
    }
    for (index, item) in sheet.unattached_comments.iter().enumerate() {
        check_time(state)?;
        if let Some(hidden) = selection.cell(item.address) {
            emit(
                state,
                &item.comment.text,
                comment_at(item.address, index, &item.comment),
                hidden,
            )?;
        }
    }
    for (comment_index, comment) in sheet.threaded_comments.iter().enumerate() {
        check_time(state)?;
        if let (Some(text), Some(hidden)) = (&comment.text, selection.anchor(comment.range)) {
            emit(
                state,
                text,
                Annotation::ThreadedComment {
                    source_part: &comment.source_part,
                    anchor: comment.range,
                    comment_index,
                    comment_id: comment.id.as_deref(),
                },
                hidden,
            )?;
        }
    }
    for (drawing_index, drawing) in sheet.drawing_text.iter().enumerate() {
        check_time(state)?;
        if !selection.include_hidden && drawing.hidden == Some(true) {
            continue;
        }
        let Some(hidden) = selection.anchor(drawing.anchor) else {
            continue;
        };
        for (paragraph_index, text) in drawing.paragraphs.iter().enumerate() {
            check_time(state)?;
            emit(
                state,
                text,
                Annotation::Drawing {
                    source_part: &drawing.source_part,
                    anchor: drawing.anchor,
                    drawing_index,
                    paragraph_index,
                    hidden: drawing.hidden,
                },
                hidden,
            )?;
        }
    }
    Ok(())
}

fn comment_at(address: CellAddress, comment_index: usize, comment: &Comment) -> Annotation<'_> {
    Annotation::Comment {
        source_part: &comment.source_part,
        address,
        comment_index,
        author: comment.author.as_deref(),
    }
}

fn is_false(value: &bool) -> bool {
    !value
}
