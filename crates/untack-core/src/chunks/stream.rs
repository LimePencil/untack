use super::{
    Bookmark, CachedContext, ChunkCache, ChunkPage, ChunkPageError, Limits, Output, SheetAccess,
    VisibilityIndex, Workbook, emit, validate_selection,
};
use crate::spreadsheet::ChunkRequest;
use std::num::NonZeroU64;

pub(crate) struct SnapshotStream {
    request: ChunkRequest,
    page_size: NonZeroU64,
    limits: Limits,
    bookmark: Option<Bookmark>,
    visibility: Option<(usize, VisibilityIndex)>,
    context: Option<CachedContext>,
}

impl SnapshotStream {
    pub(crate) fn new(
        request: ChunkRequest,
        page_size: NonZeroU64,
        limits: &Limits,
    ) -> Result<Self, ChunkPageError> {
        Limits::check(
            "chunk page size",
            page_size.get(),
            limits.max_response_items,
        )
        .map_err(ChunkPageError::PageSizeLimit)?;
        Ok(Self {
            request,
            page_size,
            limits: limits.clone(),
            bookmark: None,
            visibility: None,
            context: None,
        })
    }

    pub(crate) fn next(&mut self, workbook: &Workbook) -> Result<ChunkPage, ChunkPageError> {
        let selection = self.request.selection(workbook)?;
        validate_selection(workbook, selection)?;
        let mut output =
            Output::for_batch(&self.limits, self.page_size.get(), self.bookmark.as_ref())?;
        let resume = output.resume_at(self.bookmark.as_ref());
        let result = emit(
            workbook,
            selection,
            resume,
            &mut output,
            self.request.options,
            &mut ChunkCache {
                sheets: SheetAccess::Snapshot(&mut self.visibility),
                context: &mut self.context,
            },
        );
        let (page, bookmark) = output.finish_page(result)?;
        self.bookmark = bookmark;
        Ok(page)
    }

    pub(crate) fn has_more(&self) -> bool {
        self.bookmark.is_some()
    }
}
