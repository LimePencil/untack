# Changelog

## Unreleased

- Retain an explicit prefix of BIFF8 and Cell8 worksheets with `sheetLimit`.
- Build the WASI artifacts with stable source paths.

- Read a compact, bounded sheet view with `loadUntackSpreadsheet()`. Open a
  snapshot once and read selected sheets or row ranges without reopening the
  workbook.
- Open a compact snapshot by source sheet index while retaining the sheet
  catalog and original positions.
- Extract saved OOXML title, author, description, and timestamps from core
  document properties.
- Read usable worksheets when another OOXML sheet is missing or malformed
  by opting into sheet recovery. Use the large input profile for supported
  workbooks with larger XML parts.
- Recognize safe worksheet locations in incomplete OOXML packages and keep
  valid cells when corrupt cell references are outside the sheet grid.
- Distinguish BIFF workbook padding from trailing content and preserve inherited
  number-format IDs in the compact sheet view.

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
