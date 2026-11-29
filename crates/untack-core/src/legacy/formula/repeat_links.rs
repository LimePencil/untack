//! Physical local-link provenance for initial native name and repeat bindings.
//! Ordinary NameX and repeated local 3-D text use distinct target checks.

use super::super::record::Record;
use std::num::NonZeroUsize;

/// One row per physical XTI, including unusable and unused tuples. This replaces
/// the loader's temporary span vector; it does not allocate a second catalog.
#[derive(Clone, Copy)]
pub(in crate::legacy) struct Link {
    book: u16,
    first: u16,
    last: u16,
    self_at_dispatch: bool,
    ordered_source: Option<NonZeroUsize>,
}

impl Link {
    pub(in crate::legacy) fn new(book: u16, first: u16, last: u16, self_at_dispatch: bool) -> Self {
        Self {
            book,
            first,
            last,
            self_at_dispatch,
            ordered_source: None,
        }
    }

    pub(in crate::legacy) fn with_prior_book(
        mut self,
        book_offset: Option<usize>,
        link_offset: usize,
    ) -> Self {
        if self.self_at_dispatch && book_offset.is_some_and(|offset| offset < link_offset) {
            self.ordered_source = NonZeroUsize::new(link_offset);
        }
        self
    }

    pub(in crate::legacy) fn worksheet_target_before(self, name_offset: usize) -> Option<usize> {
        (self.ordered_source?.get() < name_offset && self.first == self.last && self.first < 0x8000)
            .then_some(usize::from(self.first))
    }

    pub(in crate::legacy) fn ordinary_span(self) -> Option<(u16, u16)> {
        (self.self_at_dispatch && self.first != self.last && self.first.max(self.last) < 0x8000)
            .then_some((self.first, self.last))
    }
}

#[derive(Clone, Copy)]
pub(in crate::legacy) struct Catalog<'a> {
    links: &'a [Link],
    sheets: usize,
    books: usize,
    allowed: bool,
}

impl Catalog<'_> {
    fn local_target(self, index: u16) -> Option<Link> {
        if index > 0x7fff {
            return None;
        }
        self.links
            .get(usize::from(index))
            .copied()
            .filter(|link| link.self_at_dispatch && usize::from(link.book) < self.books)
    }

    /// NameX selects a NAME scope, so its XTI sheet endpoints are not a gate.
    pub(super) fn name_target_allowed(self, index: u16) -> bool {
        self.allowed && self.local_target(index).is_some()
    }

    pub(super) fn target_allowed(self, index: u16) -> bool {
        self.allowed
            && self.local_target(index).is_some_and(|link| {
                link.first <= link.last
                    && link.last <= 0x7fff
                    && usize::from(link.last) < self.sheets
            })
    }

    pub(super) fn reverse_span_allowed(self, index: u16) -> bool {
        self.allowed
            && self
                .local_target(index)
                .and_then(Link::ordinary_span)
                .is_some_and(|(first, last)| first > last && usize::from(first) < self.sheets)
    }

    /// Physical self-workbook link with both saved sheet endpoints deleted.
    pub(super) fn deleted_target(self, index: u16) -> bool {
        self.local_target(index)
            .is_some_and(|link| link.first == 0xffff && link.last == 0xffff)
    }

    pub(super) fn deleted_target_allowed(self, index: u16) -> bool {
        self.allowed && self.deleted_target(index)
    }
}

/// One allocation-free assessment of physical globals, never one per formula.
/// Failures withhold NameX and local 3-D repeated text, not ordinary Name text.
#[derive(Clone, Copy)]
pub(in crate::legacy) struct Globals {
    allowed: bool,
    native_tables: bool,
    table_archive_allowed: bool,
    seen_name: bool,
    books: usize,
    xtis: usize,
}

impl Globals {
    pub(in crate::legacy) fn new() -> Self {
        Self {
            allowed: true,
            native_tables: false,
            table_archive_allowed: true,
            seen_name: false,
            books: 0,
            xtis: 0,
        }
    }

    pub(in crate::legacy) fn observe(&mut self, record: Record<'_>) {
        match record.id {
            0x01ae => {
                self.allowed &= !self.seen_name
                    && record.data.len() == 4
                    && record.data.get(2..4) == Some(&[1, 4]);
                match self.books.checked_add(1) {
                    Some(count) => self.books = count,
                    None => self.allowed = false,
                }
            }
            0x0017 => {
                self.allowed &= !self.seen_name;
                let Some(header) = record.data.get(..2) else {
                    self.allowed = false;
                    return;
                };
                let count = usize::from(u16::from_le_bytes([header[0], header[1]]));
                self.allowed &= count.checked_mul(6).and_then(|bytes| bytes.checked_add(2))
                    == Some(record.data.len());
                match self.xtis.checked_add(count) {
                    Some(count) => self.xtis = count,
                    None => self.allowed = false,
                }
            }
            0x0018 => self.seen_name = true,
            0x0059 | 0x005a => self.allowed = false,
            0xb005 | 0xb00b..=0xb00d => self.native_tables = true,
            0xb006..=0xb00a => {
                self.native_tables = true;
                self.table_archive_allowed = false;
            }
            _ => {}
        }
    }

    pub(in crate::legacy) fn catalog<'a>(
        &self,
        links: &'a [Link],
        sheets: usize,
        supported_sheets: bool,
        definitions_allowed: bool,
        builtin_visitors: Option<usize>,
    ) -> Catalog<'a> {
        Catalog {
            links,
            sheets,
            books: self.books,
            allowed: self.allowed
                && !self.native_tables
                && self.books != 0
                && self.xtis == links.len()
                && (1..=32_767).contains(&sheets)
                && supported_sheets
                && definitions_allowed
                && builtin_visitors.is_some_and(|count| capacity_allowed(self.xtis, count)),
        }
    }

    /// Initial globals snapshot for table text only. The reviewed fresh archive
    /// paths preserve link prefixes when every column avoids conversion repair.
    /// Worksheet NameX/repeated-formula catalogs retain their table exclusion.
    pub(in crate::legacy) fn table_catalog<'a>(
        &self,
        links: &'a [Link],
        sheets: usize,
        supported_sheets: bool,
        definitions_allowed: bool,
        builtin_visitors: Option<usize>,
        imports_allowed: bool,
    ) -> Catalog<'a> {
        Self {
            native_tables: false,
            allowed: self.allowed && self.table_archive_allowed && imports_allowed,
            ..*self
        }
        .catalog(
            links,
            sheets,
            supported_sheets,
            definitions_allowed,
            builtin_visitors,
        )
    }

    /// NameX import performs lookup immediately, unlike copied Ref3D indices.
    /// Require the referenced physical XTI and self book to have been loaded at
    /// this definition/column, even though `links` contains the complete saved
    /// catalog. Earlier built-in visitors must fit the native append bound.
    pub(in crate::legacy) fn import_namex_loaded(
        &self,
        links: &[Link],
        index: u16,
        prior_builtin_visitors: Option<usize>,
    ) -> bool {
        self.allowed
            && self.table_archive_allowed
            && prior_builtin_visitors.is_some_and(|count| capacity_allowed(self.xtis, count))
            && index <= 0x7fff
            && usize::from(index) < self.xtis
            && links
                .get(usize::from(index))
                .is_some_and(|link| link.self_at_dispatch && usize::from(link.book) < self.books)
    }
}

fn capacity_allowed(physical: usize, visitors: usize) -> bool {
    visitors == 0
        || physical
            .checked_add(visitors)
            .is_some_and(|sum| sum <= 16_384)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: u16, data: &[u8]) -> Record<'_> {
        Record {
            id,
            offset: 0,
            header_size: 4,
            data,
        }
    }

    fn assess(records: &[Record<'_>]) -> Globals {
        let mut globals = Globals::new();
        for &record in records {
            globals.observe(record);
        }
        globals
    }

    fn valid() -> Globals {
        assess(&[
            record(0x01ae, &[0xff, 0xff, 1, 4]),
            record(0x0017, &[1, 0, 0, 0, 0, 0, 0, 0]),
        ])
    }

    #[test]
    fn deleted_sheet_targets_need_paired_endpoints_and_eligible_local_catalog() {
        let globals = valid();
        for (first, last, local, definitions, expected) in [
            (0xffff, 0xffff, true, true, true),
            (0xffff, 0xfffe, true, true, false),
            (0, 0xffff, true, true, false),
            (0xffff, 0xffff, false, true, false),
            (0xffff, 0xffff, true, false, false),
        ] {
            let links = [Link::new(0, first, last, local)];
            let catalog = globals.catalog(&links, 1, true, definitions, Some(0));
            assert_eq!(catalog.deleted_target_allowed(0), expected);
            assert!(!catalog.deleted_target_allowed(1));
        }
    }

    #[test]
    fn table_initial_links_do_not_relax_worksheet_catalogs() {
        let links = [Link::new(0, 0, 0, true)];
        for id in [0xb005, 0xb00b, 0xb00c, 0xb00d] {
            let mut globals = valid();
            globals.observe(record(id, &[]));
            assert!(
                !globals
                    .catalog(&links, 1, true, true, Some(0))
                    .target_allowed(0)
            );
            assert!(
                globals
                    .table_catalog(&links, 1, true, true, Some(0), true)
                    .target_allowed(0)
            );
            assert!(
                !globals
                    .table_catalog(&links, 1, true, true, Some(0), false)
                    .target_allowed(0)
            );
        }
        for id in [0x0059, 0x005a, 0xb006, 0xb007, 0xb008, 0xb009, 0xb00a] {
            let mut globals = valid();
            globals.observe(record(id, &[]));
            assert!(
                !globals
                    .table_catalog(&links, 1, true, true, Some(0), true)
                    .target_allowed(0)
            );
        }
        for (sheets, supported, definitions, visitors) in [
            (0, true, true, Some(0)),
            (32_768, true, true, Some(0)),
            (1, false, true, Some(0)),
            (1, true, false, Some(0)),
            (1, true, true, None),
            (1, true, true, Some(16_384)),
        ] {
            assert!(
                !valid()
                    .table_catalog(&links, sheets, supported, definitions, visitors, true)
                    .target_allowed(0)
            );
        }
    }

    #[test]
    fn table_namex_load_requires_current_prefix_not_final_catalog_membership() {
        let links = [Link::new(0, 0xffff, 0xffff, true)];
        let mut globals = Globals::new();
        assert!(!globals.import_namex_loaded(&links, 0, Some(0)));
        globals.observe(record(0x0017, &[1, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]));
        assert!(!globals.import_namex_loaded(&links, 0, Some(0)));
        globals.observe(record(0x01ae, &[1, 0, 1, 4]));
        assert!(globals.import_namex_loaded(&links, 0, Some(0)));
        for index in [1, 32768, 65535] {
            assert!(!globals.import_namex_loaded(&links, index, Some(0)));
        }
        assert!(!globals.import_namex_loaded(&[Link::new(0, 0, 0, false)], 0, Some(0)));
        assert!(!globals.import_namex_loaded(&[Link::new(1, 0, 0, true)], 0, Some(0)));
    }

    #[test]
    fn namex_imports_bound_only_prior_builtin_visitors() {
        let links = [Link::new(0, 0, 0, true)];
        let mut globals = valid();
        for (physical, visitors, allowed) in [
            (16384, Some(0), true),
            (16384, Some(1), false),
            (16383, Some(1), true),
            (16383, Some(2), false),
            (32768, Some(0), true),
            (1, None, false),
            (1, Some(usize::MAX), false),
        ] {
            globals.xtis = physical;
            assert_eq!(globals.import_namex_loaded(&links, 0, visitors), allowed);
        }
    }

    #[test]
    fn global_gate_requires_exact_self_envelopes_and_physical_link_order() {
        let links = [Link::new(0, 0, 0, true)];
        assert!(
            valid()
                .catalog(&links, 1, true, true, Some(0))
                .target_allowed(0)
        );
        for payload in [
            &[][..],
            &[0, 0],
            &[0, 0, 1, 4, 0],
            &[0, 0, 1, 0x3a],
            &[0, 0, 0, 0],
        ] {
            let g = assess(&[
                record(0x01ae, payload),
                record(0x0017, &[1, 0, 0, 0, 0, 0, 0, 0]),
            ]);
            assert!(!g.catalog(&links, 1, true, true, Some(0)).target_allowed(0));
        }
        for late in [record(0x01ae, &[0, 0, 1, 4]), record(0x0017, &[0, 0])] {
            let mut g = valid();
            g.observe(record(0x0018, &[]));
            g.observe(late);
            assert!(!g.catalog(&links, 1, true, true, Some(0)).target_allowed(0));
        }
        // External-name records do not acquire an invented exclusion.
        let mut g = valid();
        g.observe(record(0x0023, &[]));
        assert!(g.catalog(&links, 1, true, true, Some(0)).target_allowed(0));
        for payload in [
            &[][..],
            &[0],
            &[0, 0, 0],
            &[1, 0],
            &[1, 0, 0, 0, 0, 0, 0, 0, 0],
        ] {
            let mut g = valid();
            g.observe(record(0x0017, payload));
            assert!(!g.catalog(&links, 1, true, true, Some(0)).target_allowed(0));
        }
    }

    #[test]
    fn excluded_families_and_all_sheet_kinds_only_clear_link_catalog() {
        let links = [Link::new(0, 0, 0, true)];
        for id in [
            0x0059, 0x005a, 0xb005, 0xb006, 0xb007, 0xb008, 0xb009, 0xb00a, 0xb00b, 0xb00c, 0xb00d,
        ] {
            let mut g = valid();
            g.observe(record(id, &[]));
            assert!(!g.catalog(&links, 1, true, true, Some(0)).target_allowed(0));
        }
        for sheets in [0, 32_768, usize::MAX] {
            assert!(
                !valid()
                    .catalog(&links, sheets, true, true, Some(0))
                    .target_allowed(0)
            );
        }
        assert!(
            valid()
                .catalog(&links, 32_767, true, true, Some(0))
                .target_allowed(0)
        );
        assert!(
            !valid()
                .catalog(&links, 1, false, true, Some(0))
                .target_allowed(0)
        );
        assert!(
            !valid()
                .catalog(&links, 1, true, false, Some(0))
                .target_allowed(0)
        );
        assert!(
            !valid()
                .catalog(&links, 1, true, true, None)
                .target_allowed(0)
        );
        assert!(
            !Globals::new()
                .catalog(&links, 1, true, true, Some(0))
                .target_allowed(0)
        );
    }

    #[test]
    fn target_checks_full_signed_ordinals_without_compacting_unused_rows() {
        let links = [
            Link::new(1, 0, 1, true),
            Link::new(0, 0, 1, true),
            Link::new(9, 0, 0, true),
        ];
        let g = assess(&[
            record(0x01ae, &[0, 0, 1, 4]),
            record(
                0x0017,
                &[3, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 9, 0, 0, 0, 0, 0],
            ),
            record(0x01ae, &[7, 0, 1, 4]),
        ]);
        let c = g.catalog(&links, 2, true, true, Some(0));
        // The final physical SUPBOOK prefix may resolve a forward ordinal.
        assert!(c.target_allowed(0));
        assert!(c.target_allowed(1));
        assert!(!c.target_allowed(2));
        assert!(!c.target_allowed(3));
        assert_eq!(links[0].ordinary_span(), Some((0, 1)));
        assert_eq!(Link::new(0, 1, 0, true).ordinary_span(), Some((1, 0)));
        assert_eq!(Link::new(0, 2, 2, true).ordinary_span(), None);
        assert_eq!(Link::new(0, 0x8000, 1, true).ordinary_span(), None);
        assert_eq!(Link::new(0, 1, 0x8000, true).ordinary_span(), None);
        assert_eq!(Link::new(0, 1, 0, false).ordinary_span(), None);
        assert_eq!(Link::new(0, 0, 1, false).ordinary_span(), None);
        for (first, last) in [
            (1, 0),
            (0, 2),
            (2, 0),
            (0, 0x8000),
            (0x8000, 0),
            (0xfffe, 0xfffe),
            (0xffff, 0xffff),
        ] {
            let endpoints = [Link::new(0, first, last, true)];
            let globals = valid();
            let catalog = globals.catalog(&endpoints, 2, true, true, Some(0));
            assert!(!catalog.target_allowed(0));
            assert_eq!(catalog.reverse_span_allowed(0), (first, last) == (1, 0));
        }
        let large = vec![Link::new(0, 0, 0, true); 32_769];
        let c = Catalog {
            links: &large,
            sheets: 1,
            books: 1,
            allowed: true,
        };
        assert!(c.target_allowed(32_767));
        assert!(!c.target_allowed(32_768));
        assert!(!c.target_allowed(u16::MAX));
    }

    #[test]
    fn visitor_capacity_is_checked_only_when_visitors_can_append() {
        assert!(capacity_allowed(16_383, 1));
        assert!(capacity_allowed(16_382, 2));
        assert!(!capacity_allowed(16_384, 1));
        assert!(!capacity_allowed(16_383, 2));
        assert!(capacity_allowed(16_385, 0));
        assert!(capacity_allowed(usize::MAX, 0));
        assert!(!capacity_allowed(usize::MAX, 1));
        assert!(!capacity_allowed(1, usize::MAX));
    }
}
