# Changelog

## Unreleased

## [0.1.10] (2026-12-23)

- Reduce the size of the WASI CLI and Node.js module. The Node.js loaders
  can also read a local Brotli-compressed module when the raw file is absent.
- Build separate binary and XML readers for deployments that need fewer
  formats. Pass `{ input }` to a Node.js loader to select an installed reader
  from the workbook bytes. The release archive keeps the general module.
- Retain only the saved values and metadata needed for repeated spreadsheet
  reads. Expose the original sheet count as `snapshot.sourceSheetCount`
  when `sheetLimit` truncates the workbook.

## [0.1.9] (2026-12-22)

- Add optional `chunks --with-context` for sheet and table labels alongside unchanged cell citations.
- Cite percentage displays, explicit units, currency symbols, display scales
  and simple saved SUM ranges in chunk context. Flag unknown cache freshness
  and sums that include a subtotal together with its inputs.
- Keep wide rows, vertical merges and formula results legible in chunk context.
  Cite a vertical merge's original label beside adjacent rows, including
  when the label came from an earlier chunk.
  Keep the column heading and group separately cited on continuations
  where the covered column has no stored cells.
  Cite sparse column headings and values on separate lines. Keep merged
  labels and title units with their sources.
- Reuse table context and range indexes across session pages. Limit searches
  for nearby cells to the requested columns and skip them at radius zero.
- Run export audits and fixture checks on Windows.

If you used a development build with `--with-context`, restart contextual
pagination after upgrading. Plain chunk cursors are unchanged.

## [0.1.8] (2026-12-09)

- Use `export --recover-sheets` to keep readable worksheets when a dialog or
  macro sheet part is missing.
- Decode escaped OOXML worksheet names in listings, exact selections, and
  saved defined-name references. Keep literal worksheet names in HanCell
  workbooks. When decoding changes a name, `name_raw` holds the original
  spelling.
- Report the source citation and the `read --cells-only` fallback when a
  whole-row or whole-column table exceeds rendering limits.
- Restore downloads for two pinned Youngjin workbook fixtures.

Restart pagination for workbooks whose worksheet names now decode. Rust
callers that construct `Sheet` or `SheetSummary` with a struct literal must
set the new optional `name_raw` field.

## [0.1.7] (2026-12-08)

- Page and filter saved worksheet inventories. Pin workbook hashes across
  listings, queries, image reads, and exports to detect source replacement.
- Read and render saved OOXML names that refer to one absolute cell or range
  on the selected worksheet. Read whole rows or columns with A1 shorthand.
- Limit search to a worksheet range and opt in to NFC normalization or
  ISO calendar dates. Matches preserve saved values and citations.
- Query saved hyperlinks and formula-cache states, and filter inspection by
  worksheet or evidence kind. Sessions also support saved charts, sheet
  inventory pages, hyperlinks, formula caches, and defined-name reads.
- Use `export --exclude-hidden` to omit hidden sheets, rows, and columns from
  Markdown. Use `--recover-sheets` to keep readable worksheets from incomplete
  OOXML packages.
- Reduce work for full-width read pages and for session paging through chunks,
  dense searches, and saved formula-cache results. Recover long item text by
  its original JSON pointer.
- Pin compact WASI reads to the original workbook hash. Set a Markdown output
  budget in Node.js. Markdown and canonical JSON report `output_limit` when
  their output exceeds the budget.
- Stage verified release archives with SHA-256 checksums. Select the build
  profile explicitly when validating an executable extracted from an archive.

## [0.1.6] (2026-12-07)

- Add a reproducible workbook search evaluation for English and Korean
  questions, with source-cell verification.
- Document how sheet names improve lexical retrieval when questions name
  the target worksheet.
- Add saved-chart verification recipes for the CLI.

## [0.1.5] (2026-12-03)

- Export Markdown from UTF-8 BOM worksheets without losing values next to
  compacted blank cells.
- Use less memory for adjacent OOXML merges, shared strings outside the
  requested range, and repeated worksheet extension records.
- Reuse verified XML and extension indexes during workbook reads and repeated
  range queries. Skip formula index scans when a BIFF8 sheet is known to have no
  formula records.
- Play the English and Korean HanCell demos inline in the READMEs.

## [0.1.4] (2026-12-02)

- Listing sheets and reading a small range in large BIFF8 workbooks now use
  less memory. Canonical JSON extraction also uses less memory for dense
  numeric OOXML sheets while preserving their saved number text.
- Paginated cell searches in a session can reuse matches across pages when
  annotations are disabled and the search finds at most 8,192 cells.
- OOXML reads process runs of styled blank cells and wide column style ranges
  in batches. The CLI defers setup for unused subcommands at startup.

## [0.1.3] (2026-12-01)

- Large spreadsheet reads, sheet inventories, and canonical JSON exports do less
  work on styled blank cells. A bounded OOXML read also releases directly styled
  numeric cells outside the requested range once it has validated them.
- Repeated queries in a session reuse the workbook's cell order.
- OOXML recovery keeps readable cells when optional parts are damaged or a
  worksheet target is malformed. It reports unavailable worksheet and comment
  bindings and preserves the original sheet positions.
- OOXML extraction keeps saved core properties when the standard title is blank
  or missing and the workbook supplies a single text-only Dublin Core Terms title.

## [0.1.2] (2026-11-30)

- Read saved cells and formula results with `loadUntackSpreadsheet()`. Open a
  workbook once, select source sheets, and read bounded row and column ranges.
  Selections retain the sheet catalog and original positions.
- Use `sheetLimit` to retain an initial set of OOXML, BIFF8, or Cell8 worksheets.
  Use the large input profile for workbooks with larger XML parts.
- Enable worksheet recovery to keep readable OOXML sheets when another sheet is
  missing or malformed. Recover supported parts in incomplete OOXML packages
  and skip malformed hyperlink anchors while retaining valid cells.
- Extract saved OOXML title, author, description, and timestamps from core
  document properties.
- Distinguish BIFF workbook padding from trailing content, preserve inherited
  number-format IDs, and skip out-of-grid BIFF8 scalar records when recovery is
  enabled.
- Use `untack charts` to page through saved chart values with source citations.
  Use `untack inspect --charts` for chart coverage and diagnostics.
- `untack chunks` now reports `output_limit` for oversized JSON Lines output
  and explains how to retry in pages.
- Use the new static musl archive on Linux x86-64. Release checks cover Ubuntu
  20.04 and AlmaLinux 8 for musl and Ubuntu 22.04 for GNU.
- Build WASI artifacts with stable source paths.

## [0.1.1] (2026-11-30)

- Extract saved chart titles, series, values, and source locations from
  supported XLSX and HanCell workbooks with `untack extract --charts`.
- Use `loadUntackWorkbook()` to read structured workbook data from bytes on
  Node.js 20 or later. Pass `{ charts: true }` to include saved chart data.
- Verify the same WASI archive on Node.js 20, 22, and 24. Run both examples in
  the archive README and isolate each WASI CLI check in its own process.
- Add a Korean quickstart and a contributor guide.

## [0.1.0] (2026-11-29)

- First public release of Untack, a read-only tool for saved spreadsheet values,
  formulas, and their source locations.
- Read HanCell Cell8, OOXML, and supported older spreadsheet formats. Export
  Markdown, query cited cells, and emit chunks for retrieval.
- Search saved comments and drawing text, extract supported worksheet pictures,
  and read supported sheet filters and repeated rows.
- Download native CLI archives for Linux x86-64, Apple silicon macOS, and Windows
  x86-64. The WASI archive includes the CLI and a Node.js module for exporting
  workbook bytes to Markdown.

[0.1.10]: https://github.com/LimePencil/untack/releases/tag/v0.1.10
[0.1.9]: https://github.com/LimePencil/untack/releases/tag/v0.1.9
[0.1.8]: https://github.com/LimePencil/untack/releases/tag/v0.1.8
[0.1.7]: https://github.com/LimePencil/untack/releases/tag/v0.1.7
[0.1.6]: https://github.com/LimePencil/untack/releases/tag/v0.1.6
[0.1.5]: https://github.com/LimePencil/untack/releases/tag/v0.1.5
[0.1.4]: https://github.com/LimePencil/untack/releases/tag/v0.1.4
[0.1.3]: https://github.com/LimePencil/untack/releases/tag/v0.1.3
[0.1.2]: https://github.com/LimePencil/untack/releases/tag/v0.1.2
[0.1.1]: https://github.com/LimePencil/untack/releases/tag/v0.1.1
[0.1.0]: https://github.com/LimePencil/untack/releases/tag/v0.1.0
