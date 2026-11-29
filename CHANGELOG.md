# Changelog

## Unreleased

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

[0.1.1]: https://github.com/LimePencil/untack/releases/tag/v0.1.1
[0.1.0]: https://github.com/LimePencil/untack/releases/tag/v0.1.0
