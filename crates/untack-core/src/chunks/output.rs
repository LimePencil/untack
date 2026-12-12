use super::{ChunkError, ChunkPage, ChunkPageError, ChunkPageRequest, ChunkSelection, SheetStart};
use crate::{
    limits::{LimitError, Limits},
    model::{ExtractionStatus, FileHash, Workbook},
    query::{OOXML_SHEET_NAME_XSTRING, ResponseStatus},
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Write},
    time::Instant,
};

const PAGE_PREFIX: &[u8] = b"{\"records\":[";
const BATCH_END: &[u8] = b"],\"more\":false}\n";
const BATCH_MORE: &[u8] = b"],\"more\":true}\n";
pub(super) const OUTPUT_BYTES: &str = "chunk output bytes";
const CURSOR_VERSION: &str = "c1";
const CURSOR_TOKEN_LEN: usize = CURSOR_VERSION.len() + 3 + 2 * 64 + 16;

pub(super) enum EmitError {
    PageSize,
    IndexOverflow,
    OutputLimit(LimitError),
    Failed(ChunkError),
}

impl EmitError {
    pub(super) fn into_chunk_error(self) -> ChunkError {
        match self {
            Self::OutputLimit(error) => error.into(),
            Self::Failed(error) => error,
            Self::PageSize | Self::IndexOverflow => {
                unreachable!("only paged output limits the record count")
            }
        }
    }
}

impl From<LimitError> for EmitError {
    fn from(error: LimitError) -> Self {
        Self::Failed(error.into())
    }
}

pub(super) struct Output<'a> {
    bytes: Vec<u8>,
    limits: &'a Limits,
    started: Instant,
    page: Option<Page<'a>>,
    limit_error: Option<LimitError>,
}

impl<'a> Output<'a> {
    pub(super) fn new(limits: &'a Limits) -> Self {
        Self {
            bytes: Vec::new(),
            limits,
            started: Instant::now(),
            page: None,
            limit_error: None,
        }
    }

    pub(super) fn for_page(
        workbook: &'a Workbook,
        selection: ChunkSelection<'_>,
        request: ChunkPageRequest<'_>,
        limits: &'a Limits,
        options: super::ChunkOptions,
        include_charts: bool,
    ) -> Result<Self, ChunkPageError> {
        let page = Page::new(workbook, selection, request, options, include_charts)?;
        Self::with_page(limits, page)
    }

    pub(super) fn for_batch(
        limits: &'a Limits,
        page_size: u64,
        bookmark: Option<&Bookmark>,
    ) -> Result<Self, ChunkPageError> {
        Self::with_page(
            limits,
            Page {
                binding: None,
                start_index: bookmark.map_or(0, |bookmark| bookmark.next_index),
                next_index: 0,
                page_size,
                complete_tail: BATCH_END.to_vec(),
                continuation_tail_len: BATCH_MORE.len(),
                anchor: None,
                progress: PageProgress::Empty,
            },
        )
    }

    fn with_page(limits: &'a Limits, page: Page<'a>) -> Result<Self, ChunkPageError> {
        check_output_bytes(
            limits.max_output_bytes,
            PAGE_PREFIX.len(),
            page.complete_tail.len(),
        )?;
        let mut output = Self::new(limits);
        output.bytes.extend_from_slice(PAGE_PREFIX);
        output.page = Some(page);
        Ok(output)
    }

    pub(super) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub(super) fn finish_page(
        self,
        result: Result<(), EmitError>,
    ) -> Result<(ChunkPage, Option<Bookmark>), ChunkPageError> {
        self.page
            .expect("paged output")
            .finish(self.bytes, self.limits.max_output_bytes, result)
    }

    pub(super) fn resume_at(&mut self, bookmark: Option<&Bookmark>) -> Option<SheetStart> {
        let bookmark = bookmark?;
        let page = self.page.as_mut()?;
        if bookmark.next_index != page.start_index
            || bookmark.selection_hash.as_ref() != page.binding.as_ref().map(|b| &b.selection_hash)
        {
            return None;
        }
        page.next_index = bookmark.anchor.index;
        Some(bookmark.anchor.start)
    }

    pub(super) fn mark_start(&mut self, start: SheetStart) {
        let Some(page) = &mut self.page else {
            return;
        };
        let next = Anchor {
            start,
            index: page.next_index,
        };
        page.anchor = Some(next);
        if let PageProgress::Resumable {
            next_index, anchor, ..
        } = &mut page.progress
            && *next_index == next.index
        {
            *anchor = Some(next);
        }
    }

    pub(super) fn check_time(&self) -> Result<(), LimitError> {
        self.limits.check_processing_time(self.started)
    }

    pub(super) fn skipping(&self) -> bool {
        self.page
            .as_ref()
            .is_some_and(|page| page.next_index < page.start_index)
    }

    pub(super) fn begin_record(&self) -> Result<(), EmitError> {
        if self
            .page
            .as_ref()
            .is_some_and(|page| page.next_index.saturating_sub(page.start_index) == page.page_size)
        {
            return Err(EmitError::PageSize);
        }
        Ok(())
    }

    fn needs_comma(&self) -> bool {
        self.page.is_some() && self.bytes.len() > PAGE_PREFIX.len()
    }

    fn check_bytes(&self, additional: usize) -> Result<(), LimitError> {
        let tail_bytes = self.page.as_ref().map_or(0, |page| {
            // The first record may fit only with the shorter "more":true tail.
            if page.next_index == page.start_index {
                page.complete_tail.len().min(page.continuation_tail_len)
            } else {
                page.complete_tail.len()
            }
        });
        check_output_bytes(
            self.limits.max_output_bytes,
            self.bytes.len(),
            additional.saturating_add(tail_bytes),
        )
    }

    pub(super) fn check_record_bytes(&self, additional: usize) -> Result<(), EmitError> {
        self.check_bytes(additional.saturating_add(usize::from(self.needs_comma())))
            .map_err(EmitError::OutputLimit)
    }

    pub(super) fn line(&mut self, record: &impl Serialize) -> Result<(), EmitError> {
        self.check_time()?;
        self.begin_record()?;
        if let Some(page) = &mut self.page
            && page.next_index < page.start_index
        {
            page.next_index += 1;
            return Ok(());
        }

        self.check_record_bytes(0)?;
        let record_start = self.bytes.len();
        if self.needs_comma() {
            self.bytes.push(b',');
        }
        if let Err(error) = serde_json::to_writer(&mut *self, record) {
            self.bytes.truncate(record_start);
            return Err(self.limit_error.take().map_or_else(
                || EmitError::Failed(ChunkError::Serialize(error)),
                EmitError::OutputLimit,
            ));
        }
        if let Some(page) = &mut self.page {
            page.record_emitted(self.bytes.len(), self.limits.max_output_bytes)?;
        } else {
            self.check_bytes(1).map_err(EmitError::OutputLimit)?;
            self.bytes.push(b'\n');
        }
        self.check_time()?;
        Ok(())
    }
}

impl Write for Output<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if let Err(error) = self.check_bytes(buffer.len()) {
            self.limit_error = Some(error);
            return Err(io::Error::other("chunk output budget exceeded"));
        }
        self.bytes.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn check_output_bytes(limit: u64, used: usize, additional: usize) -> Result<(), LimitError> {
    Limits::check(
        OUTPUT_BYTES,
        (used as u64).saturating_add(additional as u64),
        limit,
    )
}

struct Page<'a> {
    binding: Option<CursorBinding<'a>>,
    start_index: u64,
    next_index: u64,
    page_size: u64,
    complete_tail: Vec<u8>,
    continuation_tail_len: usize,
    anchor: Option<Anchor>,
    progress: PageProgress,
}

pub(super) struct Bookmark {
    selection_hash: Option<String>,
    next_index: u64,
    anchor: Anchor,
}

#[derive(Clone, Copy)]
struct Anchor {
    start: SheetStart,
    index: u64,
}

enum PageProgress {
    Empty,
    TerminalOnly {
        first_record_end: usize,
    },
    Resumable {
        next_index: u64,
        end: usize,
        // The live anchor can advance while writing records discarded by rollback.
        anchor: Option<Anchor>,
    },
}

impl<'a> Page<'a> {
    fn new(
        workbook: &'a Workbook,
        selection: ChunkSelection<'_>,
        request: ChunkPageRequest<'_>,
        options: super::ChunkOptions,
        include_charts: bool,
    ) -> Result<Self, ChunkPageError> {
        let file_hash = &workbook.source.sha256;
        let cursor = request.cursor_for_input(file_hash)?;
        let binding = CursorBinding::new(workbook, selection, options, include_charts)?;
        let start_index = if let Some(cursor) = cursor {
            if !cursor
                .selection_hash
                .eq_ignore_ascii_case(&binding.selection_hash)
            {
                return Err(ChunkPageError::ChangedRequest);
            }
            cursor.next_index
        } else {
            0
        };
        let extraction_status = workbook.extraction_status;
        let complete_tail = page_tail(
            binding.file_hash,
            extraction_status,
            &ResponseStatus::Complete,
            None,
        )
        .map_err(ChunkError::Serialize)?;
        let continuation_tail_len = page_tail(
            binding.file_hash,
            extraction_status,
            &ResponseStatus::Truncated,
            Some(&binding.encode(1)),
        )
        .map_err(ChunkError::Serialize)?
        .len();
        Ok(Self {
            binding: Some(binding),
            start_index,
            next_index: 0,
            page_size: request.page_size.get(),
            complete_tail,
            continuation_tail_len,
            anchor: None,
            progress: PageProgress::Empty,
        })
    }

    fn record_emitted(&mut self, record_end: usize, limit: u64) -> Result<(), EmitError> {
        self.next_index = self
            .next_index
            .checked_add(1)
            .ok_or(EmitError::IndexOverflow)?;
        if check_output_bytes(limit, record_end, self.continuation_tail_len).is_ok() {
            self.progress = PageProgress::Resumable {
                next_index: self.next_index,
                end: record_end,
                anchor: self.anchor,
            };
        } else if matches!(self.progress, PageProgress::Empty) {
            self.progress = PageProgress::TerminalOnly {
                first_record_end: record_end,
            };
        }
        Ok(())
    }

    fn finish(
        self,
        mut bytes: Vec<u8>,
        limit: u64,
        result: Result<(), EmitError>,
    ) -> Result<(ChunkPage, Option<Bookmark>), ChunkPageError> {
        let (tail, response_status, resume) = match result {
            Ok(()) => {
                if self.start_index != 0 && self.next_index <= self.start_index {
                    return Err(ChunkPageError::InvalidContinuation(
                        "record index is past the end of the selection",
                    ));
                }
                (self.complete_tail, ResponseStatus::Complete, None)
            }
            Err(EmitError::Failed(error)) => return Err(error.into()),
            Err(EmitError::IndexOverflow) => return Err(ChunkPageError::IndexOverflow),
            Err(stop) => match self.progress {
                PageProgress::Resumable {
                    next_index,
                    end,
                    anchor,
                } => {
                    bytes.truncate(end);
                    let tail = match &self.binding {
                        Some(binding) => page_tail(
                            binding.file_hash,
                            binding.extraction_status,
                            &ResponseStatus::Truncated,
                            Some(&binding.encode(next_index)),
                        )
                        .map_err(ChunkError::Serialize)?,
                        None => BATCH_MORE.to_vec(),
                    };
                    let bookmark = anchor.map(|anchor| Bookmark {
                        selection_hash: self.binding.map(|binding| binding.selection_hash),
                        next_index,
                        anchor,
                    });
                    (tail, ResponseStatus::Truncated, bookmark)
                }
                PageProgress::TerminalOnly { first_record_end } => {
                    return Err(check_output_bytes(
                        limit,
                        first_record_end,
                        self.continuation_tail_len,
                    )
                    .expect_err("the first record cannot fit with a continuation")
                    .into());
                }
                PageProgress::Empty => match stop {
                    EmitError::OutputLimit(error) => return Err(error.into()),
                    _ => unreachable!("a positive page size allows a first record"),
                },
            },
        };
        check_output_bytes(limit, bytes.len(), tail.len())?;
        bytes.extend_from_slice(&tail);
        Ok((
            ChunkPage {
                bytes,
                response_status,
            },
            resume,
        ))
    }
}

fn page_tail(
    file_hash: &FileHash,
    extraction_status: ExtractionStatus,
    response_status: &ResponseStatus,
    continuation: Option<&str>,
) -> Result<Vec<u8>, serde_json::Error> {
    #[derive(Serialize)]
    struct Fields<'a> {
        file_hash: &'a FileHash,
        extraction_status: ExtractionStatus,
        response_status: &'a ResponseStatus,
        continuation: Option<&'a str>,
    }
    let fields = serde_json::to_vec(&Fields {
        file_hash,
        extraction_status,
        response_status,
        continuation,
    })?;
    let mut tail = Vec::with_capacity(fields.len() + 2);
    tail.extend_from_slice(b"],");
    tail.extend_from_slice(&fields[1..]);
    tail.push(b'\n');
    Ok(tail)
}

struct CursorBinding<'a> {
    file_hash: &'a FileHash,
    extraction_status: ExtractionStatus,
    selection_hash: String,
}

impl<'a> CursorBinding<'a> {
    fn new(
        workbook: &'a Workbook,
        selection: ChunkSelection<'_>,
        options: super::ChunkOptions,
        include_charts: bool,
    ) -> Result<Self, ChunkError> {
        let mut digest = Sha256::new();
        digest.update(b"chunk_content_v5\0");
        if let Some(revision) = crate::extract::delimited_cursor_revision(workbook.format) {
            digest.update(revision);
        }
        if let Some(revision) = crate::legacy::row_repeat_cursor_revision(workbook) {
            digest.update(revision);
        }
        if let Some(revision) = crate::legacy::drawing_cursor_revision(workbook.format) {
            digest.update(revision);
        }
        if workbook.sheets.iter().any(|sheet| sheet.name_raw.is_some()) {
            digest.update(OOXML_SHEET_NAME_XSTRING);
        }
        digest.update(serde_json::to_vec(&selection)?);
        if options.with_context {
            digest.update(b"\0with_context_v9\0");
        }
        if options.include_pictures {
            digest.update(b"\0include_pictures_v1\0");
        }
        if include_charts {
            digest.update(b"\0include_charts_v1\0");
        }
        Ok(Self {
            file_hash: &workbook.source.sha256,
            extraction_status: workbook.extraction_status,
            selection_hash: hex::encode(digest.finalize()),
        })
    }

    fn encode(&self, next_index: u64) -> String {
        format!(
            "{CURSOR_VERSION}.{}.{}.{next_index:016x}",
            self.file_hash, self.selection_hash
        )
    }
}

impl<'a> ChunkPageRequest<'a> {
    /// Check the continuation's format and input hash without a resolved sheet selector.
    ///
    /// [`super::page_json`] also checks that the continuation matches the resolved selection.
    pub fn check_input(self, file_hash: &FileHash) -> Result<(), ChunkPageError> {
        self.cursor_for_input(file_hash).map(|_| ())
    }

    fn cursor_for_input(self, file_hash: &FileHash) -> Result<Option<Cursor<'a>>, ChunkPageError> {
        self.continuation
            .map(|token| Cursor::decode_for_input(token, file_hash))
            .transpose()
    }
}

struct Cursor<'a> {
    selection_hash: &'a str,
    next_index: u64,
}

impl<'a> Cursor<'a> {
    fn decode_for_input(token: &'a str, input_hash: &FileHash) -> Result<Self, ChunkPageError> {
        let invalid =
            ChunkPageError::InvalidContinuation("expected a valid chunk continuation token");
        if token.len() != CURSOR_TOKEN_LEN {
            return Err(invalid);
        }
        let mut parts = token.splitn(4, '.');
        let (Some(version), Some(file_hash), Some(selection_hash), Some(index)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(invalid);
        };
        if version != CURSOR_VERSION {
            return Err(ChunkPageError::InvalidContinuation("unsupported version"));
        }
        if [(file_hash, 64), (selection_hash, 64), (index, 16)]
            .iter()
            .any(|(field, len)| {
                field.len() != *len || !field.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        {
            return Err(invalid);
        }
        let next_index = u64::from_str_radix(index, 16).map_err(|_| invalid)?;
        if next_index == 0 {
            return Err(ChunkPageError::InvalidContinuation(
                "record index must be positive",
            ));
        }
        if !file_hash.eq_ignore_ascii_case(input_hash.as_str()) {
            return Err(ChunkPageError::ChangedInput);
        }
        Ok(Self {
            selection_hash,
            next_index,
        })
    }
}
