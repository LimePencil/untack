# Use Untack from Node.js

Extract the `wasm32-wasip1` release archive. Use Node.js 20 or later with
built-in WASI Preview 1. Keep `untack.mjs` and `untack_markdown.wasm` in the
same directory. For compact extraction, also keep `spreadsheet.mjs` there.

## Extract structured workbook data

Save the following as `example.mjs` beside the module. Run `node example.mjs`.

```js
import { readFile } from 'node:fs/promises';
import { loadUntackWorkbook } from './untack.mjs';

const extractWorkbook = await loadUntackWorkbook();
const bytes = await readFile(new URL('./settlement.cell', import.meta.url));
const workbook = extractWorkbook(bytes, { charts: true });

console.log(workbook.format, workbook.extraction_status);
for (const sheet of workbook.sheets) {
  console.log(sheet.name, sheet.cells.length);
}
```

`loadUntackWorkbook()` compiles the module once. The returned function accepts a
`Uint8Array` or Node.js `Buffer` and runs synchronously in a fresh Wasm instance.
It returns Untack's canonical workbook object with original cell addresses,
saved values and formula caches, merges, sheet metadata, and diagnostics.
The workbook includes the hash of the input bytes. Its source filename is
`null` because this API receives bytes.

Set `charts: true` to include saved chart data when supported. Chart extraction
defaults to off. The serialized workbook is limited to 8 MiB by default.
Set `maxOutputBytes` to a positive integer up to 64 MiB to change the output
limit. The limit counts the exact UTF-8 bytes of the JSON, including its trailing
newline. If the JSON exceeds the limit, the function throws an error with
`code: 'output_limit'`. The default input and processing limits still apply.

Read `extraction_status` and diagnostics to identify partial extraction. Invalid
input and resource-limit failures throw an error.

## Extract compact saved spreadsheet data

```js
import { readFile } from 'node:fs/promises';
import { loadUntackSpreadsheet } from './untack.mjs';

const extractSpreadsheet = await loadUntackSpreadsheet();
const bytes = await readFile(new URL('./settlement.cell', import.meta.url));
const spreadsheet = extractSpreadsheet(bytes, { charts: true });
console.log(spreadsheet.sheet_count, spreadsheet.sheets[0].cells);

const snapshot = extractSpreadsheet.open(bytes);
try {
  const metadata = snapshot.read({ metadataOnly: true });
  const firstRows = snapshot.read({
    sheetIndex: 0,
    startRow: 1,
    endRow: 100,
    cellsOnly: true,
  });
  console.log(metadata.sheets[0].name, firstRows.sheets[0].cells.length);
} finally {
  snapshot.close();
}
```

`loadUntackSpreadsheet()` compiles the Wasm module once and returns a
synchronous reader. Use the reader directly for one projection. Use
`open(bytes, { charts })` to reuse one extracted workbook across reads,
including after an output limit error. Call `close()` to release the snapshot.
Both forms accept the same chart and output limits as
`loadUntackWorkbook()`.

Pass `expectedFileHash` to the direct reader or `open()` to verify that the
input matches a previous projection's `file_hash`. The SHA-256 hash must
contain exactly 64 hexadecimal digits. Uppercase and lowercase letters are
accepted. A mismatch throws an error with `code: 'changed_input'` before the
reader returns a projection or snapshot.

Pass `sheetIndices` to select source sheets for the snapshot. The list accepts
up to 256 zero-based unsigned 32-bit indices. Duplicates and indices outside
the retained catalog have no effect. The response keeps the original sheet order
and slots, with empty content for sheets outside the selection. Pass
`sheetIndices: []` to read only the sheet catalog. You can use the option with
both the direct reader and `open()`. Older BIFF readers may decode worksheet
content to build the catalog.

For OOXML, BIFF8, and Cell8 input, pass `sheetLimit` when opening to retain up
to that many initial sheets, subject to the extraction sheet ceiling. When the
limit truncates the workbook, `snapshot.sourceSheetCount` gives the original
count and `snapshot.read().sheet_count` gives the retained count. The
`sheet_limit_reached` warning reports both counts for display.

For OOXML input, pass `recoverSheets: true` to keep the original slots of missing or malformed
worksheet parts when another selected sheet is usable. A failed slot has
empty content and a `missing_worksheet_part` or `malformed_worksheet_part`
diagnostic. Invalid hyperlink anchors are omitted with a diagnostic, while
the sheet cells and valid links remain available. The reader can recover a
canonical styles or shared-string part without a workbook relationship when
the manifest explicitly declares its role and the XML root matches.
In BIFF8, `recoverSheets: true` skips scalar value records outside the
supported grid and reports `legacy_out_of_bounds_cell`.

Use `inputProfile: 'large'` when a spreadsheet exceeds the default
per-part XML size or node count. This profile allows ZIP parts and XML
parts up to 100 MiB, up to eight million XML nodes per part, and a
90-second processing budget. It accepts up to 128 MiB of original workbook
bytes, including ZIP framing. The 256 MiB expanded archive limit and the
normal cell, metadata, retained text, and output limits still apply.

The response has `schema_version: 1`, the detected `format`, the
`date_system`, the retained `sheet_count`, `extraction_status`, and `sheets` in
source order. Every projection includes `file_hash`, the lowercase
hexadecimal SHA-256 digest of the original workbook bytes. It matches
`source.sha256` in the canonical workbook. Use `file_hash` and a sheet's `id`
together to identify the source sheet across reads.
`number_formats` lists custom formats as `{ id, code }`.
`core_properties` has the saved title, creator, description, and creation
and modification timestamps when present.
`diagnostics` and `coverage` report warnings and unsupported or unverified
features.

Each sheet has a zero-based `order`, stable `id`, `name`, `visibility`,
source `part`, and `observed_bounds` as an A1 range or `null`. The
`cells` array contains tuples `[row, column, display, details?]` with one-based
physical coordinates. Unpopulated records are omitted. An empty saved value
has an empty display string. An unavailable formula cache has a `null`
display value. If the formula has no display text, `details.formula` contains
its original expression. A tuple without a `details.kind` represents a
string. Other kinds are `number`, `date`, `boolean`, `error`, `blank`,
and `unsupported`. Where display formatting changes numeric text,
`details.raw` preserves the saved text. `details.number_format_id` identifies
a nonzero number format on the cell style. When inheritance resolves to a
different format, `details.effective_number_format_id` identifies that format.

Sheet metadata includes A1 `merges`, `hyperlinks` with saved targets and
locations, `comments` with addresses and authors, `threaded_comments`,
`drawing_text`, `charts`, and `diagnostics`. Select a sheet with the
zero-based `sheetIndex`. To select part of that sheet, pass `startRow` or
`endRow` as inclusive, one-based bounds. The projection keeps original
coordinates and returns anchored metadata whose range intersects the selected
rows. Unanchored metadata and workbook diagnostics appear in each read.
Use `metadataOnly: true` to omit cells. Use `cellsOnly: true` to leave
metadata arrays empty while retaining workbook and sheet identifiers and
bounds.

For a cells-only read with a `sheetIndex`, pass `startColumn` or `endColumn`
to select inclusive, one-based column bounds from 1 through 16,384. An omitted
bound uses the first or last column of the grid. Combine row and column bounds
to read a rectangle while keeping original coordinates. Column windows let
you recover cells when a full row exceeds the output budget.

Errors from the reader have a `code`. An `output_limit` error means the
encoded projection exceeds `maxOutputBytes`. A `resource_limit` error means
the input or extraction exceeds a work limit. An `invalid_selection` error
means the selected sheet is absent. An `encrypted` error identifies recognized
password protection. An `unsupported` error identifies an unsupported format.
An `invalid_workbook` error identifies an extraction failure.

For other JavaScript hosts, import `createUntackSpreadsheet` from
`spreadsheet.mjs`. Pass a function that creates a fresh, initialized WASI
Preview 1 instance of `untack_markdown.wasm` and returns its exports.
Requests with `expectedFileHash` require the `read_spreadsheet_file_hash`
export. The wrapper reports `unsupported` for a pinned request on an older
reactor.
With a reactor that lacks the `spreadsheet_source_sheet_count` export,
`snapshot.sourceSheetCount` is `undefined`.

## Load a reader by file contents

The default loaders use the general module in the release archive. If a
deployment only reads certain formats, [build a reader](https://github.com/LimePencil/untack/blob/main/docs/DEVELOPMENT.md#build-wasi-modules)
and put its `.wasm` or `.wasm.br` file beside the JavaScript files.

| Reader | Inputs |
| --- | --- |
| `untack_binary` | Cell8, OLE compound files and raw BIFF |
| `untack_xml` | OOXML and Excel 2003 XML spreadsheets |

When using these separate builds, read the workbook bytes first. In the
spreadsheet example above, move the loader call below the `bytes` declaration
and use `const extractSpreadsheet = await loadUntackSpreadsheet({ input: bytes });`.
The same option works with `loadUntackWorkbook` and `loadUntack`. The loaders
choose the reader from the file contents, even when both formats use the
same extension.

Call the loader again for each new input format. All three APIs share a
compiled module per reader. Missing files produce a local file error.
The loader never downloads a reader or falls back to another module.
Installing both readers costs more disk space than installing the general
module because each includes shared code.

## Export Markdown

```js
import { readFile } from 'node:fs/promises';
import { loadUntack } from './untack.mjs';

const exportMarkdown = await loadUntack();
const bytes = await readFile(new URL('./settlement.cell', import.meta.url));
const { markdown, extractionStatus } = exportMarkdown(bytes);
console.log(markdown, extractionStatus);
```

The function accepts the same byte inputs as structured extraction. It returns
saved cell content as Markdown and reports `complete_for_supported_scope` or
`partial`. Failed extraction throws an error.

Markdown output is limited to 8 MiB by default. Pass `{ maxOutputBytes }` as
the second argument to set a limit from 1 byte up to 64 MiB. The limit counts
the exact UTF-8 bytes of the Markdown document. If the document exceeds the
limit, the function throws an error with `code: 'output_limit'`. The default
input and processing limits still apply.

## Run the WASI CLI

The archive also contains `untack.wasm` for WASI Preview 1 runtimes. Give the
runtime access to the workbook directory. To save output to a file, choose a
new path in a writable directory that supports hard links.

When using Node.js 20 to host the WASI CLI, start each CLI invocation in a
separate process. Node's WASI runtime can crash when it repeatedly starts CLI
instances in one process. The byte-based loaders above can be reused normally.
