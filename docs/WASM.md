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

Pass `inputFormat: 'csv'` or `inputFormat: 'tsv'` to the compact reader
or `open()` for delimited UTF-8 bytes. This selects a single sheet at index
0 with ID `csv:1` or `tsv:1`. Every field is a literal string, including
leading zeros, empty fields and text starting with `=`. Quoted fields can
contain doubled quotes, delimiters and line breaks. The SHA-256 includes
the original line endings and any leading UTF-8 BOM. Save `inputFormat`
alongside it when reopening the same bytes. Omit the option for automatic
workbook detection.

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
limit truncates the workbook, `sheet_limit_reached` reports both counts.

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
Use `catalogOnly: true` for the workbook identity, extraction status and
sheet slots with their names, visibility and bounds. This leaves cells and
metadata arrays empty, including large comments and drawing text. It works
on an already open snapshot without changing the retained sheets.
Use `metadataOnly: true` to include metadata but omit cells, or
`cellsOnly: true` to include cells but omit metadata. Select at most one
of these three options. The default includes both cells and metadata.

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

## Index passages from one snapshot

Use `snapshot.iterChunks()` to index saved values, comments and drawing text
one record at a time. It reads bounded pages from the open snapshot. This
example maps the original sheet order to a one-based page number and keeps
the complete record alongside the text for retrieval.

```js
import { readFile } from 'node:fs/promises';
import { loadUntackSpreadsheet } from './untack.mjs';

const reader = await loadUntackSpreadsheet();
const bytes = await readFile(new URL('./settlement.cell', import.meta.url));
const snapshot = reader.open(bytes);
try {
  const catalog = snapshot.read({ catalogOnly: true });
  for (const sheet of catalog.sheets) {
    const records = snapshot.iterChunks({
      sheetIndex: sheet.order,
      excludeHidden: true,
      withContext: true,
      chunkBytes: 2048,
      pageSize: 100,
    });
    for (const record of records) {
      const passage = {
        page: sheet.order + 1,
        breadcrumb: [record.sheet_name],
        text: record.context_text,
        source: record,
      };
      console.log(JSON.stringify(passage));
    }
  }
} finally {
  snapshot.close();
}
```

For a future Kordoc adapter, assign `blockRange` only after matching the
passage to actual document blocks. Keep the sheet ID and original A1
addresses even when a rendered table has dropped empty leading rows.
Check a cited cell with `snapshot.read({ sheetIndex, startRow, endRow,
startColumn, endColumn, cellsOnly: true })` before closing the snapshot.
If you reopen it, pass the record's `file_hash` as `expectedFileHash`.

For smaller selections, `snapshot.chunks(options)` returns the same records
in an array. An empty selection yields no records and the array form returns
`[]`. Both methods use the following options.

- Omit `sheetIndex` to select all retained sheets. Row and column bounds
  require a sheet index and are one-based and inclusive. Use a whole sheet
  for a complete index. Splitting it into row windows can omit unanchored
  annotations, repeat those crossing a boundary and change record grouping.
- Hidden content is included by default. Set `excludeHidden: true` for a
  visible-only index. `includePictures: true` adds picture names and
  alternative text. `withContext: true` adds tentative labels, format and
  coordinates to `context_text`. Both options default to false.
- `chunkBytes` limits the UTF-8 bytes in each decoded `text` field. It
  defaults to 2048 and accepts integers from 4 through 4294967295.
  `cells[].text_bytes` indexes that field in bytes, even when you embed
  `context_text`. A split value has a `fragment` range. Retain the source
  part and any anchor for annotations.
- `maxOutputBytes` defaults to 8 MiB and accepts up to 64 MiB. For
  `chunks()` it counts the entire UTF-8 JSON Lines response including
  newlines. For `iterChunks()` it counts each encoded page including the
  JSON envelope and trailing newline. Decoded JavaScript objects can use
  more memory.
- Check `extraction_status` and the snapshot's diagnostics. The compact
  reader skips some formula reconstruction. The full workbook reader can
  report additional warnings even for identical saved values. Use it
  when the formula expression or its interpretation matters.

### Iterate large selections

`iterChunks()` returns a synchronous iterator. Its `pageSize` option limits
each internal page to 1–1,000 records and defaults to 100. The byte limit
can end a page earlier. Changing page size preserves record boundaries,
text and citations. The first `next()` captures the options and starts
reading. No continuation token is needed.

Each snapshot supports one active iterator. Starting another replaces it,
and advancing the old iterator throws even if it has buffered records.
You can still call `read()` and `chunks()` between records. Breaking out
of a `for...of` loop releases the stream. When consuming manually, call
`return()` if stopping early. Closing the snapshot stops any active stream.

If a single record and its envelope exceed the budget, the iterator throws
`output_limit`. Earlier pages may already have been consumed. For an atomic
index update, stage records until iteration finishes. The array form always
returns the full selection or throws. Both leave the snapshot open after a
limit error so you can retry with a larger budget or smaller `chunkBytes`.

The host wrapper requires `open_delimited_spreadsheet` for delimited input,
`read_spreadsheet_chunks` for arrays, and `start_spreadsheet_chunks`,
`next_spreadsheet_chunks` and `cancel_spreadsheet_chunks` for iteration.
Missing exports on older reactors cause `unsupported` only when the feature
is used. Iteration checks the exports on the first `next()`.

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
