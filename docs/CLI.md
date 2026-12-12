# Agent CLI

Install the workspace binary with `cargo install --locked --path crates/untack-cli`. See [README.md](../README.md) for build requirements and [LIMITS.md](LIMITS.md) for resource budgets. File extension does not determine support: the reader identifies package contents.

```bash
untack chunks report.cell --output report.jsonl
untack sheets report.cell
untack inspect report.cell
untack find report.cell --query "총사업비"
untack read report.cell --sheet "사업비" --range "B6:F24"
untack formula-caches report.cell --state missing
untack charts report.cell --sheet "사업비"
untack extract report.cell --format json
```

Evidence queries write one UTF-8 JSON document and a trailing newline to stdout.
By default, `chunks` writes JSON Lines and `export` writes Markdown. Both accept `--output`
to save a file and print a JSON receipt with the workbook's `file_hash`.
`session` writes one response per request line.
`read-table --output PATH` saves the rendered document and prints a JSON receipt.
Runtime and argument failures write `{"error":{"code":"...","message":"..."}}` to stderr
and leave stdout empty. Help and version information go to stdout.

Use `--expected-file-hash HASH` with `chunks`, `export`, `tables`, `read-table`,
or `view` to require a match before selecting content or writing output.
Supply the original workbook's SHA-256 as 64 hexadecimal digits. For
`--password-file`, use the encrypted workbook's hash. A mismatch returns
`changed_input` and preserves an existing output file.
With `--output`, the `chunks` and `export` documents and receipts each have
to fit `--max-output-bytes`. The receipt's trailing newline counts toward its limit.

| Exit | Meaning |
| --- | --- |
| `0` | Supported extraction and complete requested response |
| `2` | Usable JSON with partial extraction or a truncated response/window |
| `1` | Invalid request, unsupported/failed extraction, I/O failure, or resource/output limit |

Extraction status and response status are independent. `complete_for_supported_scope` does not mean all workbook features are supported. A paginated response can have complete extraction and `response_status: "truncated"`. Inspect `extraction_status`, `coverage`, `response_status`, and continuation/windows even when a command has produced JSON.

## Command and flag reference

Every command takes `FILE`, accepts `--limits FILE`, and supports `--help`. Top-level `--help` and `--version` are also available. All commands accept either `--password-file PATH` or [`--input-format csv|tsv`](#csv-and-tsv). Numeric defaults below are decimal and supplied values must satisfy configured resource ceilings.

| Command | Flags (defaults where applicable) |
| --- | --- |
| `chunks` | `--sheet NAME_OR_ID` or `--sheet-id ID`, `--range RANGE` (requires a sheet), `--exclude-hidden`, `--include-pictures`, `--with-context`, `--chunk-bytes 2048`, `--output PATH`, `--page-size N`, `--continuation TOKEN`, `--expected-file-hash HASH`, `--max-output-bytes 8388608` |
| `sheets` | `--exclude-hidden`, `--name-contains TEXT`, `--expected-file-hash SHA256`, `--page-size COUNT`, `--continuation TOKEN` (requires `--page-size`), `--max-output-bytes 65536` |
| `images` | `--sheet NAME_OR_ID` or `--sheet-id ID`, repeatable `--image ID`, `--expected-file-hash HASH`, `--output-dir DIR`, `--exclude-hidden`, `--max-output-bytes 1048576` |
| `charts` | Common query flags; optional `--sheet NAME_OR_ID` or `--sheet-id ID` |
| `links` | Common query flags, optional `--sheet NAME_OR_ID` or `--sheet-id ID`, optional `--query TEXT` |
| `inspect` | Common query flags below; optional `--sheet NAME_OR_ID` or `--sheet-id ID`, `--preview-cells 5`, `--charts`, repeatable `--kind KIND` |
| `find` | Common query flags; required `--query TEXT`; optional `--sheet NAME_OR_ID` or `--sheet-id ID`, `--range A1:B9` (requires a sheet), `--ignore-case`, `--normalize-nfc`, `--calendar-dates`, `--formulas`, `--annotations`, `--context 1` |
| `read` | Common query flags; required `--sheet NAME_OR_ID` or `--sheet-id ID`, and `--range RANGE` or `--defined-name NAME`; optional `--cells-only` |
| `formula-caches` | Common query flags and optional `--sheet NAME_OR_ID` or `--sheet-id ID`, `--state missing\|empty\|error\|value` |
| `extract` | `--charts`, `--format json` (only format), `--max-output-bytes 8388608` |
| `export` | `--sheet NAME_OR_ID` or `--sheet-id ID`, `--exclude-hidden`, `--recover-sheets`, `--output PATH`, `--expected-file-hash HASH`, `--max-output-bytes 8388608` |
| `view` | Required `--sheet NAME_OR_ID` or `--sheet-id ID` and `--range RANGE` or `--defined-name NAME`; `--expected-file-hash HASH`, `--output PATH`, `--max-rows 100`, `--max-columns 32`, `--max-cell-bytes 4096`, `--max-output-bytes 131072` |
| `tables` | `--sheet NAME_OR_ID` or `--sheet-id ID`, `--expected-file-hash HASH`, `--max-scanned-cells 100000`, `--max-candidates 100`, `--max-label-bytes 4096`, `--nearby-rows 2`, `--max-output-bytes 262144` |
| `read-table` | Required `--sheet NAME_OR_ID` or `--sheet-id ID` and `--range RANGE` or `--defined-name NAME`; `--expected-file-hash HASH`, `--format markdown` (`markdown`/`html`), `--formula-view evidence` (`evidence`/`saved-values`), `--output PATH`, `--max-rows 100`, `--max-columns 32`, `--max-cell-bytes 4096`, `--max-output-bytes 131072` |
| `session` | `--max-requests 1000`, `--max-request-bytes 65536` |

Use at most one sheet selector per command. `--sheet NAME_OR_ID` matches an exact
original name or stable ID and reports an error if multiple sheets match.
`--sheet-id ID` matches only the stable ID. Use it with the `id` from
`sheets` or the `sheet_id` from a source citation.

The common query flags for `inspect`, `find`, `read`, `formula-caches`, `charts`, and `links` are `--exclude-hidden`, `--page-size 100`, `--continuation TOKEN`, `--text-offset 0`, `--text-limit 256`, `--array-offset 0`, `--array-limit 32`, `--object-offset 0`, `--object-limit 32`, repeatable `--window-offset '/original/path=N'`, `--expected-file-hash SHA256`, and `--max-output-bytes 8388608`. Window offsets and continuation are explained below.

## Pick a command for a specific question

Use `find --context 0` to find the label if you do not know the address.
If it occurs more than once, use the sheet name and adjacent cells to identify
the intended row. Read the smallest range that contains the answer with
`read --cells-only`. Check `read_scope.sheet_visibility` and the formula's
`cache.freshness` before reporting the result.

Use `export` to read a sheet as a document. To cite a value found in its
Markdown, find the row and read the original cells. Use `extract` when you
need the full workbook model for an audit.

## CSV and TSV

Choose the delimiter explicitly for UTF-8 text. Omitting `--input-format`
keeps automatic workbook detection, even for a path ending in `.csv`.

```bash
untack chunks fixtures/retrieval/expenses.csv --input-format csv --with-context --chunk-bytes 128
untack read fixtures/retrieval/expenses.csv --input-format csv --sheet-id csv:1 --range A2:E2 --cells-only
untack chunks fixtures/retrieval/inventory.tsv --input-format tsv --with-context
```

CSV uses commas and sheet `CSV` with ID `csv:1`. TSV uses tabs and sheet
`TSV` with ID `tsv:1`. The first logical record occupies row 1. Quoted
fields can span lines, contain delimiters and encode a literal double quote
as `""`. LF, CRLF and CR end records outside quotes. An initial UTF-8 BOM
is skipped during decoding. Invalid UTF-8, NUL bytes and malformed quoting
fail the entire read.

Every field is a string. Untack preserves whitespace, leading zeros and
formula-like text. An empty field is an empty string. A short row has no
cells for absent trailing fields. A blank record contains one empty field,
and an empty file has no cells. Normal grid, input, part, cell and retained
text limits apply. For `sheets` and one-shot `read --range`, Untack validates
and counts all fields while allocating cells only for the requested range.
These inputs cannot use `--password-file`.

Use the same format for every command on that source. For a session, pass
the option at startup. Session caches and continuations distinguish the
two delimiters. The SHA-256 covers the original bytes, including any BOM
and line endings. Save the format with the hash and sheet ID for later reads.

## Build a retrieval index

```bash
untack chunks fixtures/synthetic/settlement.cell --output index.jsonl
untack chunks fixtures/synthetic/settlement.cell --sheet Summary --range A2:B2
```

Store one record per passage in your index. Index `context_text` when using
`--with-context` and `text` otherwise. Keep the full record for citations.
The workbook hash identifies the original bytes.
After retrieval, pass the sheet ID and cell addresses to `read --sheet-id ID --cells-only`.
Pass the workbook hash with `--expected-file-hash` to check that the read uses
the same input. A passage groups nearby content for search. Its
boundaries do not establish the extent of a spreadsheet table.

For lexical search by worksheet name, add `sheet_name` to the text you index.
Keep the original `text` for citation spans. Sheet names helped distinguish
similar labels across sheets in the [lexical retrieval evaluation](RETRIEVAL.md).

`--chunk-bytes` limits decoded UTF-8 bytes in `text`. The document's
`--max-output-bytes` also counts JSON metadata, escaping and newlines.
Cells use tabs within rows and newlines between rows. Each `cells[].text_bytes`
pair gives the start and exclusive end byte in decoded UTF-8 text. When a
long cell spans records, `fragment` gives offsets into the original rendered
value. A repeated row label carries `context: true`. Comments and drawing
paragraphs have separate records with a source part and any known anchor.
An empty selection emits zero records. Row-range batches omit unanchored
annotations and can repeat annotations that span multiple ranges.
`--exclude-hidden` limits the index to visible content.
`--output` writes the complete document atomically. The default writes JSON
Lines to stdout, one record per line. The save receipt includes `file_hash`
even when the saved index is empty.
If the full stream exceeds `--max-output-bytes`, `chunks` reports `output_limit`
before writing to stdout or the output file. Retry with `--page-size N` and omit
`--output`.

Use `--include-pictures` to index saved picture names and alternative text.
Picture records carry an image ID and the saved anchor when available. Use
`untack images FILE --image ID` to find the stored picture. A range selection
includes only pictures with intersecting anchors. `--exclude-hidden` also
omits hidden pictures and pictures anchored entirely in hidden cells.

### Document context

```bash
untack chunks fixtures/synthetic/agent-tables.cell --with-context --exclude-hidden --chunk-bytes 72
```

This option adds `context_text` to each JSON Lines record or page item. It
uses the workbook alone. Use this field on its own as model input. Retain
the original JSON for verification. The default output, record boundaries,
`text` and all offsets into it stay unchanged. Session requests accept
`"with_context":true`. The Rust API accepts `ChunkOptions` through
`chunks::jsonl_with_options` and `ChunkPager::page_with_options`.

- The heading identifies the sheet and file format. It never includes the
  input path. A CSV or TSV passage can repeat short first-row text for the
  columns it cites when row 1 is in scope. `first row` describes the source
  position. Check whether that record contains headings or data.
- Each contiguous row run normally starts with its A1 address or range.
  A gap starts a new run. Multi-cell runs use `address=value` pairs for
  checkmarks, star ratings, three or more quantity-like strings, repeated
  column names, wide headers and long sequences of numbers. Tabs separate
  values. Quoting distinguishes numeric-looking strings and escapes embedded delimiters. A fragment has a half-open byte
  interval in its original rendered value. Repeated labels, cached results,
  errors, hidden data and partial extraction carry explicit markers.
  `[formula cache]` marks the saved result of a formula. Check for an adjacent
  missing or empty result marker. Untack does not recalculate the formula.
  In a two-number run with one literal and one cached result, the two
  addresses and `[literal number]` distinguish the sources.
- `[percent fraction]` identifies a saved fraction with an unambiguous
  percentage format. OOXML IDs 9 and 10 identify built-in percentages
  even without an explicit format code. Unresolved style inheritance
  suppresses display hints.
- `[display] D2=27%` describes a saved fraction such as `0.270000`.
  Simple formats from `0%` through nine decimal places use decimal rounding
  with ties away from zero. A zero display from a nonzero value is marked,
  including the original sign for negative values.
  Selected explicit formats also supply `[unit]`, `[currency symbol]` and
  `[display scale]` hints. For example, `K11=/1000(천원)` describes the
  display divisor and suffix. The saved value stays in its original scale.
  A symbol alone does not identify a national currency. Hidden cells, split
  values, normalized dates and unsupported formats get no display hints.
- `[saved formula]` cites a simple same-sheet SUM over a single rectangle
  of 2 to 64 complete, visible numeric cells in the same chunk. If the
  range contains another such SUM and all its inputs, the first overlap
  is flagged. This does not establish an error or verify the saved result.
  The heading flags unknown or mixed cache freshness. Consult each cell's
  `formula_cache.freshness` for its status.
  Numeric hint entries share a byte allowance equal to the length of
  `text` clamped to 1,024–4,096 bytes, excluding headings. If the next entry
  will not fit, `[more numeric hints omitted]` ends the list.
- `table?` marks inferred context. Title, unit, column and note labels cite
  their original coordinates. A blank row within one panel can separate
  tables even if a neighbouring panel continues. A vertical hint such as
  `merge anchor B2="Team" through row 4` cites B2 as the source and
  describes B2:B4 without filling covered cells. A run containing a
  vertical merge anchor uses individual cell addresses.
  On later rows, `[merged label B16] C18=Overseas` ties the row to the
  label stored at B16. The value still belongs to C18. No B18 value is
  created. This requires a cited vertical text label and a run in the
  same table starting immediately to its right with a complete visible
  literal number or nonblank string. Short linked runs of up to eight
  cells use individual addresses. Sparse number-to-header links take
  precedence. The label budget also covers these merge references.
  When a vertical merge continues into a chunk with no cells in the
  label column, Untack can cite its heading and group on separate lines.
  For example, `[header?] "Category" (source cell B5)` followed by
  `[merged label] "Arts" (source cell B14) through row 26` distinguishes
  the column name from the group. This requires one visible heading above
  the anchor in that column. Repeated headings and headings spanning
  multiple columns are excluded. If the pair exceeds the label budget,
  Untack tries the compact merge citation instead.
  Multi-tier
  header hints follow column order to keep groups beside their children.
  For a single numeric entry after a gap, the inferred column heading
  and its value each cite their source on a separate line. For example,
  `[header?] "East" (source cell C1)` precedes `[value] 30 (source cell C3)`.
  This requires
  one complete tier of unique visible single-cell headings. Long or multiline
  headings use just their address. These links share the label budget.
  A marker such as `[title unit A1="천"]` quotes the unit declared in
  the title. It does not rescale any values or assign a unit to every row.
  A local label may appear by address alone. A matching repeated header in the same panel
  can supply the label locally. A unit in a column name stays with that column.
  On vertical forms, `row` identifies the label beside the value. In
  alternating label and data rows, the column headers follow their own panel.
  Hints respect the selected range, omit hidden labels and skip labels from other detected panels. With conflicting units,
  verify their scope in the original workbook before doing arithmetic.
- Inference can miss tables. `[table hints unavailable]` signals that discovery
  could not finish. Above 100,000 stored cells, workbook table hints use
  only the first 128 rows and columns and carry `[table hints limited to A1:DX128]`.
  This bound applies to label discovery. Selected cell values beyond that area
  still appear. The extra label allowance is the byte length of `text`
  clamped to 1024–4096. `[more labels omitted]` marks a limit reached between
  labels. Both cases retain the rendered values. `--max-output-bytes` counts
  the entire serialized output, including context. Budget tokens separately
  in your application. Keep the same context option when resuming a page.
  Restart older `--with-context` continuations after upgrading to this format.
  Plain chunk cursors are unaffected by the context change.

### Resume an index in bounded pages

```bash
untack chunks report.cell --page-size 50 --max-output-bytes 65536
untack chunks report.cell --page-size 50 --max-output-bytes 65536 --continuation "$token"
```

With `--page-size`, stdout is one JSON object followed by a newline. Index the
`records` in order. They match the records in the JSON Lines stream, including
fragments, repeated row labels, and annotations. Pass the `continuation` string
to the next call. A null `continuation` marks the end of the selection.

`response_status` is `truncated` while more records remain and `complete` on the
last page. The envelope also reports `file_hash` and `extraction_status`.
Exit `2` can mean either a truncated response or partial extraction. Check
both status fields before accepting the page and deciding whether to resume.
An empty selection returns a complete page with `records: []`.

Use a positive page size up to `max_response_items` in the configured limits.
`--max-output-bytes` includes the records, envelope, continuation, and newline.
The byte limit can return fewer records than the page size. If the next record
and any required continuation cannot fit, the command reports `output_limit` and
leaves stdout empty. Increase the output limit to retry with the same token.

A continuation requires `--page-size`. Both flags are incompatible with
`--output`. Keep the same workbook bytes, sheet, range, hidden policy, picture
option, context option, and chunk size when you resume. Use the same Untack build for every page in an indexing
run. You can change the page size or output byte limit, and you can add
`--expected-file-hash` with the previous page's `file_hash`. Each invocation extracts
the workbook again. To reuse one extracted workbook, send chunk page requests in
a [session](#page-chunks-in-a-session).

After upgrading, restart `chunks`, `inspect`, and `read` pagination for Cell8
and BIFF8 workbooks, including Nexcel saves. Saved drawing text, anchors, and
visibility can change which records a page includes.

Restart chunk streams when upgrading from a build that predates saved AM/PM
spacing support. The rendered text can change where chunks split.

## Explicit passwords

```bash
untack sheets book.xls --password-file /path/to/password.txt
untack export book.xlsx --password-file /path/to/password.txt --output book.md
```

`--password-file` reads at most 4096 UTF-8 bytes and removes one trailing LF or CRLF. No password is guessed or automatically substituted. Supported schemes are BIFF XOR (including BIFF5), RC4, RC4 CryptoAPI, OOXML Standard AES and Agile AES. Decryption occurs in memory without writing a decrypted workbook. Source hashes and citations identify the original encrypted file; part contents and binary offsets describe the decrypted workbook. The password is not stored in the evidence model. Wrong, missing or unsupported encryption credentials fail explicitly. Untack identifies HanCell's native `HCellCrypto` password format as unsupported encryption.
For a session, supply the password file at startup. The session decrypts the workbook once. Requests use the same snapshot and original encrypted source hash. See [password coverage evidence](SPREADSHEET_COVERAGE.md#password-protected-files).

## Sheet discovery

`sheets FILE` returns a compact, complete inventory with each sheet's stable `id`, exact `name`, original `order`, `visibility`, `declared_bounds`, `observed_bounds`, `stored_cell_count`, and `merged_range_count`. Use its names or IDs with `find`, `read`, `tables`, or `read-table`. Observed bounds enclose sparse stored records; they do not establish that every coordinate exists. Empty sheets retain null bounds where appropriate.

The inventory includes hidden and very hidden sheets by default. `--exclude-hidden` removes those sheets. Counts on retained sheets still include records in hidden rows or columns. The response includes the original file hash, extraction status, coverage overview, and `include_hidden`.

Use `--name-contains TEXT` to match a literal, case-sensitive substring of
`name`. For OOXML, `name` decodes valid ST_Xstring escapes once. When decoding
changes the spelling, `name_raw` contains the stored attribute. Untack preserves
literal sheet names in HanCell OOXML workbooks that declare `appName="HCell"`.
The filter runs before pagination and the byte limit.
The response reports the filter as `name_contains`. An empty filter matches
all names and leaves the response unchanged.

Pass an earlier response's `file_hash` to `--expected-file-hash` to inventory
that exact workbook. A mismatch returns `changed_input` before a page is
emitted. Matching pins leave the inventory and its continuation tokens
unchanged. Protected workbooks use the hash of the original encrypted file.

`sheets` defaults to `--max-output-bytes 65536` and accepts `--limits FILE`.
Without `--page-size`, it returns every selected sheet in one
`untack.sheets.v1` response or fails with `output_limit` and empty stdout.
A successful unpaged response has `response_status: "complete"`. Partial
extraction still produces exit code 2.
The byte budget includes the trailing newline. Use `inspect` for detailed
metadata, coverage, and diagnostics.

Use `--page-size COUNT` to get up to that many sheet summaries in one
`untack.sheets.page.v1` response. The page can contain fewer summaries to fit
the byte budget. Every summary retains the full sheet name. If the page
cannot fit the next summary and its envelope, `sheets` returns `output_limit`
with empty stdout. The page size must fit `max_response_items` in the configured
limits, which defaults to 1000.

```bash
untack sheets fixtures/synthetic/settlement.cell --page-size 1
untack sheets fixtures/synthetic/settlement.cell --page-size 1 --continuation "$TOKEN"
```

Copy the first response's `continuation` into `TOKEN`. The first page lists
`Summary`, and the second lists `Archive`. Append each `sheets` array in
`start_index` order to reconstruct the `total_items` selected summaries.
`start_index` is zero-based and `total_items` counts only the selected sheets.
When another page exists, `response_status` is `truncated` and the command
exits with code 2. The last page has `response_status: "complete"` and
`continuation: null`. Partial extraction still yields exit code 2.

Keep the same workbook bytes, page size, and visibility and name filters
while resuming. You can change `--max-output-bytes` between pages.

Restart sheet inventory, query, and chunk continuations from older versions
when the workbook contains a decoded worksheet name. A `name_raw` field in
the unfiltered sheet inventory identifies a decoded name.

## Pictures

`images FILE` lists the pictures in worksheet drawings of OOXML, BIFF8 and HanCell Cell8 workbooks. Each entry has the stable `id` (`image1`, `image2`, ... in sheet then drawing order), `sheet_id`, `sheet_name`, `name`, alternative text in `description`, `anchor` cells, `format`, `content_type`, `width_px`, `height_px`, `size_bytes`, `sha256`, `hidden` and `source`, which says where the bytes are: `{"kind": "part", "path": ...}` for a package part, `{"kind": "store", "index": N}` for a BIFF8/Cell8 picture store entry, `{"kind": "linked", "target": ...}` for a linked picture, which is never fetched, or `{"kind": "missing"}` when the bytes could not be found (see the diagnostics). Only `part` and `store` pictures have bytes. Rotation, crop and offsets inside cells are not read. `--sheet`/`--sheet-id` and repeatable `--image ID` select pictures. An unknown ID or sheet fails with `unknown_image` or `unknown_sheet`.

`--exclude-hidden` omits hidden pictures, pictures on hidden sheets, and pictures
whose saved anchor contains no visible cell. Pictures with a partly visible
anchor or no saved anchor remain eligible when the picture and its sheet are visible.

Pass the top-level `file_hash` from a previous listing with
`--expected-file-hash HASH`. The hash covers the original workbook bytes,
including the encrypted container when using `--password-file`.
A mismatch returns `changed_input` before listing or saving any pictures.

`--output-dir DIR` saves each selected picture as `<ID>.<extension>` and reports `saved_path`, or an `error` for a picture without stored bytes. The JSON receipt must fit `--max-output-bytes` before any pictures are published. Existing files are replaced atomically and the input workbook is never a valid destination. The command re-reads `FILE` (decrypting with `--password-file`) and fails with `changed_input` if its hash differs from the one extraction recorded, or with `input_limit` if it now exceeds the input byte limit. Bytes are saved as stored, except that a BIFF8/Cell8 DIB bitmap gets a BMP file header, a compressed metafile is inflated and a PICT gets its 512-byte file header. The sum of successfully prepared picture files must fit `max_expanded_bytes`, including multiple copies of a stored picture. A picture that would exceed the limit gets an `error`. Exit `2` marks partial extraction or a picture that could not be saved.

`export` writes one line such as `[Image image1 at B3:D6, PNG, 40x25 px: Logo: Company logo]` for every picture. Use its ID with `untack images FILE --image image1 --output-dir DIR` to fetch the file.

## Hyperlinks

```bash
untack links fixtures/hancell/ledger-native.cell --query 'example.invalid/untack'
untack links fixtures/synthetic/agent-report.cell --sheet-id sheet:1 --page-size 1
```

`links FILE` lists saved worksheet hyperlink records in workbook sheet order
and then saved record order. Each `hyperlink` item cites the workbook hash,
sheet ID, and saved range. The data carries the saved `target`, `location`,
`display`, `tooltip`, and relationship ID when present. Destinations are
returned as text.

`--query TEXT` matches a case-sensitive substring of the saved target,
location, display, or tooltip before text windowing. An empty query returns
`empty_query`. `--exclude-hidden` omits hidden sheets and hyperlinks whose
range contains no visible cell. A selected hidden sheet returns
`hidden_sheet_excluded`.

Follow `continuation` with the same query, sheet selection, and output options.
To recover a text window, repeat the selection with `--text-offset` and the
original `file_hash` as `--expected-file-hash`. The Rust entry point is
`query::links`.

## Inspect, find, and read

Saved BIFF8/Cell8 filters appear as `binary_auto_filter_record` items in
`inspect` and metadata-bearing `read`. Counts, raw flags, scalar criteria and
original bytes remain available through bounded field windows. For a verified
worksheet filter, a separate `binary_worksheet_auto_filter` item cites the saved
range and maps saved criteria to worksheet columns. Range reads omit the linked
filter info and criteria when the filter range is disjoint. Unresolved and
table-scoped records remain visible as sheet metadata. Criteria are never applied.
Restart older `inspect` and metadata-bearing `read` continuations for workbooks
that gain this association.

Schema 2 no longer emits the former `native_dxf_record` items: Cell8
differential-format records are decorative and are not decoded (see the
[schema migration](SCHEMA.md#migration-from-schema-1)).

Cell8 saved table metadata appears as `native_table_record` items in `inspect`
and metadata-bearing `read`, with bounded field windows. Separate
`native_table_association` items link nonzero, unique, finalized definitions
to worksheet references when their column count matches their range width.
Missing or ambiguous matches remain explicit. Range reads include linked
associations only when their range intersects the request; unresolved items
remain sheet metadata. Physical records stay unchanged and no cells are created.
Cursors issued
before this addition must restart for `inspect`/`read`; `find` is unchanged.

`inspect` pages workbook/package metadata, detailed coverage and diagnostics, names, external references, number formats, sheet inventory, merges, visibility definitions, supported hyperlinks/comments, and bounded cell previews. `--preview-cells 5` selects the first five eligible stored cells per sheet in row/column order; `0` disables previews. A `preview_policy` item states eligible counts and the recovery operation. Previews are explicitly sampled; read the sheet's observed range to retrieve the other stored cells. Inventory metadata also paginates, so follow continuation until it is null.

Use `--sheet NAME_OR_ID` or `--sheet-id ID` to inspect one worksheet. The
selection limits sheet items, previews, sheet-local names and diagnostics,
and extensions with known sheet ownership. Detailed coverage includes
workbook-level entries and entries that apply to the selected sheet.
A selected inspection includes workbook-wide items such as package parts,
styles, workbook names and diagnostics, external references, and shared
metadata such as people, pivot caches, XML maps, and cell metadata. Package,
style, and shared metadata can describe the complete workbook. The response
envelope reports the original workbook hash, extraction status, and
workbook-wide coverage.

```bash
untack inspect fixtures/synthetic/agent-report.cell --sheet-id sheet:2 \
  --kind sheet --kind preview_cell --preview-cells 2
```

This request returns the hidden sheet `보관` and two of its stored cells.
Selecting a hidden sheet with `--exclude-hidden` returns
`hidden_sheet_excluded`. Keep the same selector flag and value to resume.

When previews are enabled, `--text-limit` must not exceed the configured `max_preview_chars` (256 by default); larger requests fail with `invalid_limit`. Use `--preview-cells 0` for larger metadata text windows, or `read`/`find` to recover cell text under `max_content_chunk_chars`. A zero preview-character ceiling is usable with previews disabled. The preview ceiling does not restrict `read` or `find`.

Use `--kind KIND` on `inspect` to return items with that exact, case-sensitive
`kind` value. Repeat the flag to include any of the listed kinds. A kind
absent from the inspection contributes zero items. Items retain their
inspection order, and `total_items` counts only matches. Workbook coverage and
extraction status still describe the original extraction.

```bash
untack inspect fixtures/hancell/ledger-ooxml.cell --preview-cells 0 \
  --kind defined_name --kind diagnostic --page-size 2
```

This example reports `total_items: 3` for one defined name and two
diagnostics. The first page returns two items and a continuation. Repeat
the command with `--continuation TOKEN` to retrieve the last item. Keep the
same kinds when resuming. Their flag order and duplicates do not matter.

`find --query TEXT` performs literal substring search, case-sensitive by default. `--ignore-case` compares Unicode lowercase strings; it does not perform locale-specific collation or full Unicode case folding. Search includes strings, typed errors, date text, numeric values in their original stored spelling, and booleans as `true`/`false`. Numeric matching does not round or normalize: `9007199254740993` remains searchable exactly, and a stored `1e3` does not match `1000`. Numeric `matched_fields` names `stored.raw_value` or `formula.cache.raw`; other types keep their typed field names. Formula cells search their saved cache only. Missing caches do not become zero. `--formulas` also searches the stored formula text and any derived expression. Derived expressions include decoded OOXML formulas, reconstructed OOXML shared followers, and reconstructed binary formulas. Matches identify the field as `formula.text` or `formula.derived_expression.value`. No formula is evaluated. Use `--sheet NAME_OR_ID` or `--sheet-id ID` to restrict the search. Results name their `matched_fields`; coverage counts are in the envelope and detailed feature records are available through inspect.

Use `find --normalize-nfc` to match canonically equivalent text, such as a
precomposed Hangul syllable and its decomposed Jamo. The query and searched
text use Unicode NFC for comparison. With `--ignore-case`, the search applies
NFC before and after Unicode lowercasing. Results retain the saved text and
source addresses. Use the same normalization setting when following a
continuation.

Use `find --calendar-dates` to also search the ISO calendar display of saved
numbers in recognized date formats, including saved numeric formula results.
The formatter uses the workbook's recorded date system. Clock-only formats,
durations, and the fictitious Excel 1900 leap day contribute no calendar match.
A matching item includes `data.calendar_date` and `calendar_date` in
`matched_fields`, alongside the saved value and source. The date uses ordinary
text windows. Keep the same calendar setting when following a continuation.

`find --context 1` includes other stored cells within one row/column of each match. The allowed radius is 0–10. Context is sparse and every context cell has its own source reference. Lower context to reduce response size.

Supply `--range` and a sheet selector to limit both cell matches and context to
an inclusive A1 rectangle. A single cell such as `A3` is also accepted.

```bash
untack find fixtures/synthetic/agent-tables.cell --query '항목' --sheet '표문맥' --range A1:C7
```

Use `find --annotations` to also search saved comments, threaded comments, and
drawing text. An annotation match carries its own source part and saved cell or
anchor when available. `--context` adds neighboring cells to cell matches only.
With `--range`, an annotation's saved anchor must intersect the rectangle. With
`--exclude-hidden`, the intersection must include a visible coordinate.
Citations keep the full saved anchor. Unanchored annotations are available in
whole-sheet searches. Keep the range and annotation option the same when
following a continuation.

When present, workbook `calculation_properties` appears in canonical `extract` output and the workbook metadata returned by `inspect`/`read`. It retains the source part and the observed `calcPr` attribute map, including calculation mode and requests to recalculate. Absent settings stay absent, and omitted attributes receive no invented defaults. These settings do not prove cache freshness or trigger calculation. Large maps use the existing metadata windows.

`read` requires a sheet selector and either `--range` or `--defined-name`. It returns explicit stored cells
first, followed by relevant workbook and sheet metadata. Continue pagination
to recover all items. Absent records remain absent, explicit blanks remain
cells, and merges retain their original anchors. Unattached comments are
separate sourced items.

Range selections accept A1 references, whole columns such as `B:D`, and whole
rows such as `4:7`. Use two endpoints even for one row or column, as in `D:D`
or `7:7`. Lowercase ASCII and `$` markers are accepted. The shorthand expands
to canonical A1 endpoints. For example, `$B:$D` expands to `B1:D1048576` and
`$4:$7` expands to `A4:XFD7`. Sheet-qualified, reversed, and multi-area
selections fail. Specify the sheet with `--sheet` or `--sheet-id`.

`read`, `chunks`, `view`, and `read-table` accept the same range syntax.
The JSON Lines `read` and `chunks` requests accept it in `range`. Shorthand
and matching A1 endpoints use the same continuations. `read` and `chunks`
traverse stored records in sparse selections. `view` and `read-table` apply
rendering limits to the full expanded range. Use `read --cells-only` to retrieve
stored cells when the range exceeds those limits.

`inspect`, `find`, and `read` include hidden sheets, rows, and columns by
default and report `include_hidden`. `--exclude-hidden` filters hidden sheets,
stored cells, contexts, comments, and hyperlinks with no visible coordinate in
scope. With
`read --exclude-hidden`, that visible coordinate must be inside the requested
range. The citation retains the full hyperlink range. Selecting an excluded
hidden sheet directly fails. Row and column visibility definitions, named
definitions, merges, diagnostics, and other structural metadata remain
inspectable, including flags that explain omitted cell evidence.
For OOXML worksheets with default-hidden rows, explicit row records supply
their own visibility and implicit rows are hidden.

Ordering is deterministic: original sheet order (stable ID breaks ties), then numeric row/column. Find returns one item per matching cell with saved-value match before formula match. Inspect lists metadata before cell previews. Read lists requested cells first, then metadata in the documented category order; vector records retain their extraction order. Canonical extraction retains original workbook order. Repeating unchanged bytes and identical options yields identical JSON and page tokens.

### Read a saved defined name

Use `read --defined-name NAME` to read an absolute range from an OOXML
workbook's saved defined-name text. OOXML defined names can also represent
formulas and constants. [Microsoft Learn's DefinedName reference](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.definedname?view=openxml-3.0.1)

```bash
untack read fixtures/synthetic/agent-report.cell --sheet-id sheet:1 \
  --defined-name BudgetRecords --cells-only
```

`BudgetRecords` refers to `'사업비'!$B$4:$B$5`. Untack requires one exact
name that is workbook-scoped or local to the selected sheet. If both scopes
contain that name, the request returns `ambiguous_defined_name`. An exact
name with unresolved scope returns `unresolved_defined_name_scope` before
the ambiguity check.

The saved text must qualify one cell or rectangle with the exact name of the
selected sheet, and that name must identify one sheet. Each endpoint must
use absolute column and row coordinates, with no leading zero in the row.
Unquoted qualifiers can include names like `2026Q4`, `.Ledger`, and `이름🧮`.
Use single quotes around names containing whitespace or operators, and double
an interior apostrophe as in `'Ops'' Review'`. Relative references, formulas,
unions, external and 3D references, reversed ranges, and whole-axis references
return `unsupported_defined_name`. See the [OOXML formula grammar](https://learn.microsoft.com/en-us/openspecs/office_standards/ms-xlsx/3d025add-118d-4413-9856-ab65712ec1b0).

When supplied, `--expected-file-hash` or `--continuation` checks the original
input before defined-name lookup. The response and continuation describe the
resolved A1 range. You can resume with the equivalent `--range` on the same
workbook bytes and with the same sheet selector and query options.

### Cite a formula and its saved result

Search for the label, then pass its `source.sheet_id` to `read`. Include the
neighboring formula cells in the requested range. For example, the label
“Travel allowance” is at A3 in the bundled workbook.

```bash
untack find fixtures/synthetic/settlement.cell --query "Travel allowance" --context 0
untack read fixtures/synthetic/settlement.cell --sheet-id sheet:2 --range B3:C3 --cells-only
```

Read `read_scope.sheet_visibility` for the sheet's state. The top-level
`include_hidden` flag describes the search or read policy. For each cell,
cite its `source` and take the original expression from `data.formula.text`.
A shared follower can have empty stored text and a reconstructed expression in
`data.formula.derived_expression.value`. Report the saved value or error from
`data.formula.cache.value` together with `data.formula.cache.freshness`.
For an array formula, `data.formula.range` gives its declared extent when available.

### Audit saved formula results

Use `formula-caches` to find formula cells by the state of their saved result.
Each `formula_cache` item cites the original workbook hash, sheet ID, and
exact cell. Results follow worksheet order, then row and column order.

```bash
untack formula-caches workbook.xlsx --state missing
untack formula-caches workbook.xlsx --sheet-id sheet:1 --state error --page-size 25
```

Omit `--state` to list every formula cell. Use `--exclude-hidden` to omit
hidden sheets, rows, and columns.

| State | Saved result |
| --- | --- |
| `missing` | The cache value is absent. |
| `empty` | The cache is present and empty. |
| `error` | A nonempty cache has a typed spreadsheet error. |
| `value` | Any other nonempty cache, including raw text without a typed interpretation. |

`data.cache` keeps the original `raw`, `value`, and `freshness` fields.
An empty string has a typed string value, while an untyped empty cache has a
null value. Saved formula results can be stale. Use the cited address with
`read --cells-only` to retrieve the formula expression.

Keep the state and sheet selector when following `continuation`. Use the
original `file_hash` with `--expected-file-hash` to recover later windows
of long cache values.

## Pages and exact byte limits

Common defaults are `--page-size 100`, `--text-limit 256`, `--array-limit 32`, `--object-limit 32`, and `--max-output-bytes 8388608`. Values must fit the configured limits. The byte budget counts the exact serialized JSON encoding and its newline, including multibyte characters, JSON escapes, source references, windows, metadata, and continuation. The implementation reduces a page only with a continuation identifying the first unreturned item. If one usable item/envelope cannot fit, `output_limit` fails explicitly; lower context/text/collection limits or raise the output budget within the configured ceiling.

```bash
untack find report.cell --query "비" --context 0 --page-size 2
untack find report.cell --query "비" --context 0 --page-size 2 --continuation "$TOKEN"
```

Preserve every option while continuing. Each token binds the original file hash,
operation, options, and next item index. Changed input returns `changed_input`.
Changing the operation or options returns `changed_request`. A malformed token
or an index outside the results returns `invalid_continuation`.

Schema 2 invalidated earlier `inspect`, `find`, and `read` tokens. Restart the
request without `--continuation` to obtain a current token. See the
[schema migration](SCHEMA.md#migration-from-schema-1) for the current bindings.

Restart `inspect` and `read` requests with tokens issued before the inherited
number-format correction. The correction can remove diagnostics and shift page
offsets.

For a workbook with `date_system: "gregorian1900"`, restart `inspect` and `read`
requests with tokens issued before the Strict OOXML calendar correction.

For OOXML workbooks, restart `inspect` and `read` requests with tokens issued
before negative zero support was extended to cell and rich-value metadata
attributes. The corrections can remove style, count, or metadata
diagnostics and shift page offsets.

For Cell8 and BIFF8 workbooks, restart `inspect`, `read`, and `find` requests
with tokens issued before binary `IFERROR` formula text was added. For
Cell8, also restart tokens issued before repeated fixed and named `IFERROR`
text was added. In both formats, restart tokens issued before local sheet spans
could preserve both saved endpoint orders. For Cell8, use a new token when
upgrading from a build that predates reverse spans in repeated rows.

For OOXML workbooks, restart `inspect`, `read`, and `find` requests with
tokens issued before escaped formula text was decoded. Restart `inspect` and
`read` when upgrading from a build that predates defined-name escape decoding.

Restart `inspect` and `read` requests for a workbook with pictures when the token was issued before picture items were added.

Restart `inspect --exclude-hidden` with older continuations when a visible sheet
has default-hidden rows. Restart metadata-bearing `read --exclude-hidden` when
its selected sheet has that default. Filtering implicit rows can remove anchored
metadata and shift item offsets.

Use `read --cells-only` when you need just the stored cells in a range. It preserves cell values, styles, attached cell comments, formula/cache evidence, source references, windows, pagination, coverage overview, and hidden-content policy. Its `read_scope` gives the selected sheet ID, range, sheet visibility, date system, and metadata recovery command. Use ordinary `read` or `inspect` for hyperlinks, unattached or threaded comments, merge definitions, row and column visibility, and named definitions. A complete cells-only response means that the selected cell records are complete, not that all metadata was returned. Keep the option unchanged when following continuation.

## Recovering long text and metadata

Every item has `kind`, `source`, and `data`. Cell sources include the original hash, stable sheet identity, and exact A1 range. Document metadata has a hash and no invented cell coordinate. `data` preserves model fields; long nonstructural string leaves contain only their indicated text window. IDs, coordinates, semantic type tags, matched-field paths, and nested source references remain exact.

`text_windows` record `path`, `original_path`, `offset`, `total_chars`, `returned_chars`, `complete`, and `next_offset`. Offsets count Unicode scalar values; UTF-8 characters are never split. `path` is an RFC 6901 pointer into returned `data`, while `original_path` identifies the original field before collection slices. Short strings remain complete regardless of text offset.

```bash
untack read report.cell --sheet-id "sheet:1" --range "B11" --text-limit 1024
untack read report.cell --sheet-id "sheet:1" --range "B11" --text-limit 1024 \
  --text-offset 1024 --expected-file-hash "$ORIGINAL_SHA256"
```

Use each field's `next_offset`, concatenate its returned text chunks, and stop when that offset is null. Nonzero text or collection offsets require `--expected-file-hash` from the first response. Any mismatching expected hash fails before evidence is returned. A later text window still reports a truncated response because the original prefix is outside that window.

To recover one long string, pass `--window-offset` with the field's
`original_path` and `next_offset`. For example, `--window-offset
'/stored/source_text=1001'` starts that string at Unicode scalar offset 1001.
Other long strings use `--text-offset`. A field-specific offset of `0`
starts that window at the beginning, even with a nonzero `--text-offset`.
If an earlier release ignored an override targeting text when it issued a
continuation, start the query again so every page uses the same text offsets.

Large arrays use `array_windows` with `total_items`/`returned_items`; XML attribute maps and arbitrary derived JSON maps use `object_windows` with `total_entries`/`returned_entries`. Both also record path/original_path, offset, complete, and next_offset. Objects use lexical key order. To recover a single flat vector/map, repeat its operation with `--array-offset N` or `--object-offset N`. To recover nested collections independently, use `--window-offset '/original/path=N'` to override the global offset for that original pointer. If `inspect` reports `original_path: "/calculation_properties/attributes"` with `next_offset: 2`, repeat it with `--window-offset '/calculation_properties/attributes=2'` and the expected workbook hash. Source references within returned collection windows remain complete.

When changing any window option, restart item pagination; old page tokens reject changed options. For metadata at later item pages, repeat the operation with its updated window offsets/hash and follow its new continuation chain. Return to `original_path` to reconstruct nested arrays at their original indexes. Large metadata keys retain their spelling; if their JSON pointers cannot fit a small budget, raise the response budget. XML names are capped by the reader's documented resource limit.

## Read saved chart data

Use `charts` to page through saved charts from supported OOXML and native
HanCell Cell8 workbooks. The query emits one item per chart in workbook sheet
order and saved chart order within each sheet. The source cites the workbook
hash, sheet ID, and cell anchor when available. The item data carries the title,
source part, any native stream byte offset, and saved series. Cached chart values
can be stale.

```bash
untack charts workbook.xlsx --sheet-id sheet:1 --page-size 1 --array-limit 16
```

Hidden sheets are included by default. `--exclude-hidden` omits hidden sheets
and charts with anchors entirely in hidden rows or columns. It keeps unanchored
charts on visible sheets because their cell placement is unknown. For a one-cell
anchor, the filter uses the starting cell.

Follow `continuation` for later charts. To recover collection windows, repeat
the same sheet selection with the initial `file_hash` as `--expected-file-hash`.
For example, if `/series/0/values` reports a `next_offset` of 16, add
`--window-offset '/series/0/values=16'` and restart without a continuation.
For chart coverage details and diagnostics, run
`untack inspect FILE --charts --preview-cells 0`. Follow the inspection's
`continuation` to read later pages. Start a new inspection when changing
whether chart coverage is included.

## Canonical extraction and custom limits

`extract --format json` serializes the canonical workbook model with all stored evidence and metadata. It does not apply response windows. If the complete encoded document cannot fit, `output_limit` writes no stdout and recommends bounded inspect/find/read recovery. Raising the configured budget is another explicit option; canonical extraction never silently drops cells or metadata.

Add `--charts` to include saved chart titles, categories, series, and values in
the JSON under each sheet's `charts` field. If that output exceeds the budget,
use `charts` for bounded recovery. Chart extraction works with supported OOXML
workbooks, including OOXML `.cell` saves, and supported native HanCell Cell8
chart records. Check `chart_content` in the coverage list for supported chart
extraction. Saved chart values can be stale.

```bash
untack extract workbook.xlsx --charts
untack extract workbook.cell --charts
```

In Rust, pass `ExtractOptions { include_charts: true }` to
`extract::extract_path_with_options` or `extract::extract_bytes_with_options`.

All commands accept `--limits FILE`, a bounded JSON configuration with any subset of the [Limits fields](LIMITS.md). Unspecified fields retain defaults. For example, a configuration with `{"max_output_bytes":16777216}` permits `--max-output-bytes 16777216`. The output flag by itself cannot exceed the configuration's ceiling. Processing deadlines are checked separately during extraction and during each bounded query. They limit processing work.

The public library exposes `extract_path`, `query::inspect`, `query::find`, `query::read`, `query::charts`, `query::bounded_json`, `chunks::jsonl`, and `chunks::page_json`. Use `query::find_by_sheet_id` and `query::read_by_sheet_id` to match the request's sheet field against stable IDs only. Pass a `SheetSelector` to `query::charts` to select one sheet, or pass a `SheetSelector` and a `CellRange` to `query::find_in_range` to search a rectangle. Request/response structs and exact source references are described in [SCHEMA.md](SCHEMA.md). End-to-end tests check lookup, aggregation, formula/cache distinctions, hidden policies, Unicode recovery, exact budgets, and changed-file continuation.

## Optional table conveniences

To read the workbook as a single Markdown document, use `export`. For individually citable passages, use [chunks](#build-a-retrieval-index).

```bash
untack export report.cell --output report.md
untack export report.cell --exclude-hidden --output visible.md
untack export report.cell --sheet "사업비" > report.md
```

The document contains sheet headings and actual content, with no generated row/column labels, coordinates, sources, formula expressions, cache metadata, or blank-cell markers. All sheets (including hidden sheets) are included by default. Rows and columns without content are removed. Zero, false and spreadsheet errors remain content. Formulas use saved results without recalculation. Markdown displays `[Result unavailable]` for missing saved results and empty scalars with no typed value. A saved empty or whitespace-only string contributes no content on its own. Supported calendar dates, clock times and elapsed durations are rendered readably. Unknown formats retain their raw values.

`--exclude-hidden` omits hidden and very hidden sheets, cells in hidden rows
or columns, and comments and hyperlink details attached to those cells.
A selected hidden sheet returns `hidden_sheet_excluded`. The export omits
shapes and pictures that are marked hidden or anchored entirely in hidden
cells. It keeps other shapes and pictures at their saved anchors. Unanchored
content on visible sheets is retained with placement unknown. Merges retain
the visible values stored within their ranges. Use `export::markdown_visible`
for the same filter in Rust.

Use `untack export FILE --recover-sheets` to keep readable sheets in an OOXML
workbook with missing or malformed worksheets. A skipped or unsupported sheet
keeps its original name and position. Its heading is followed by a
`Sheet unavailable` notice with the diagnostic code. Unsupported sheets include
macro and dialog sheets. If a sheet is unavailable, the export exits with
status 2 and a successful save reports `extraction_status: "partial"`.
Recovery requires a readable worksheet or chart sheet and honors resource limits.

Empty source rows can separate content blocks when their retained column sets differ. Each block omits its own empty columns, so unrelated parts of a sheet do not add blank table cells to one another. A vertical merge prevents a break through its span; consecutive blocks with identical column sets stay together. Comment and hyperlink content participates in these decisions. These are presentation breaks, not inferred table boundaries: column positions are local to each block. Use `read` or `read-table` when original coordinates and alignment across empty rows matter.

Only row groups requiring merged spans use HTML within Markdown, with spans remapped to the retained rows/columns. These groups use HTML optional cell and row end tags. Explicit `<tr>` starts preserve every row, including rows covered by vertical spans; `<table>` boundaries remain explicit. Row end tags and their formatting newlines are omitted together, so generated whitespace cannot become cell text. Each HTML table body is compact on one line; source line breaks remain `<br>`. Parse embedded markup as HTML, not XML. Vertical spans stay inside one group. Isolated full-width merged rows become paragraphs, and merges that collapse to one retained slot need no HTML. Other rows use Markdown tables. Values stored beneath merge anchors are retained in reading order. A complete textual first sheet row can supply Markdown headers; later row groups use empty headers to keep continuation data in the body; ambiguous/headerless tables use an empty Markdown header, with every saved row kept in the table body. Markdown punctuation uses short backslash escapes; literal HTML and ampersands remain entity-escaped. One-column content is emitted as paragraphs. Comments, link destinations/tooltips and DrawingML shape text remain part of the document. Each picture becomes a one-line placeholder with its ID; save the file with `images`. Native styles, drawing geometry, picture pixels and macro execution are outside this content export. The existing extraction status is returned through exit status (2 for partial); source metadata stays out of the Markdown.

Bare list markers such as `1.`, `1)`, `-`, and `+` remain literal cell text instead of becoming empty list items. Closing brackets need no escape because opening brackets are escaped; backslashes before ordinary text remain literal without doubling. Punctuation-adjacent and trailing backslashes stay protected. Generated blocks and sheets use one blank line between them; source line breaks remain `<br>`.

Export returns an error if a remapped merge would require an HTML cell spanning more than 1,000 columns or 65,534 rows. [HTML cell span limits](https://html.spec.whatwg.org/multipage/tables.html#attributes-common-to-td-and-th-elements)

Pipe tables use compact cells such as `Name|Value`, without generated padding.
Delimiter rows use one hyphen per column, such as `-|-`; see the
[separator validation](TABLE_SEPARATORS_20261021.md).
Optional boundary pipes are omitted; leading empty or indented cells retain
their boundary. Trailing empty body cells are implicit in the header width,
while interior empty cells keep their separators. A row containing only its
first value uses a leading pipe, such as `|Value`, to remain a table row.
Use a GFM table parser to handle escaped pipes. Source whitespace
within retained values and protective backslash spaces remain intact. See
[table boundary validation](TABLE_BOUNDARIES_20261021.md) and the preceding
[padding change](TABLE_PADDING_20261021.md).

Without `--output`, stdout is raw Markdown. With `--output`, the file is saved atomically and stdout contains a small JSON receipt. The default complete-document limit is 8 MiB; `--max-output-bytes` and `--limits` work as for other commands. Exceeding a limit fails without truncating text or replacing an existing destination. `read-table` retains its detailed evidence API.

At each hyperlink anchor, export emits an exact saved value or nonblank link
detail once, even when comments or multiple link records are present. Different
destinations, multiline values and whitespace differences in nonblank details
remain distinct. Canonical extraction retains every original hyperlink record and
range.

For the existing HTML presentation, `view` selects HTML and saved values:

```bash
untack view report.cell --sheet "사업비" --range "A3:C8" --output report.html
```

`view` accepts the same row/column/cell/output bounds as `read-table`. It includes text from drawing shapes whose anchors intersect the requested range (or have no cell anchor). It does not execute the controls those shapes describe.

Use `--defined-name NAME` in place of `--range` in either command to render
an [exact saved OOXML range](#read-a-saved-defined-name) on the selected
sheet. The same rendering limits apply, and JSON responses and save receipts
cite the resolved A1 range.

```bash
untack read-table fixtures/synthetic/agent-report.cell --sheet-id sheet:1 \
  --defined-name BudgetRecords --output budget.md
untack view fixtures/synthetic/agent-report.cell --sheet-id sheet:1 \
  --defined-name BudgetRecords --output budget.html
```

```bash
untack tables report.cell --sheet "사업비"
untack read-table report.cell --sheet "사업비" --range "A3:C8"
untack read-table report.cell --sheet "사업비" --range "A3:C8" --format html
untack read-table report.cell --sheet "사업비" --range "A3:C8" --format html --output report.html
untack read-table report.cell --sheet "사업비" --range "A3:C8" --format html \
  --formula-view saved-values --output report-values.html
```

`tables` returns conservative region/header/title/unit/total/note suggestions with source references and uncertainty. Omit both sheet flags to include all sheets. Bounds are `--max-scanned-cells 100000`, `--max-candidates 100`, `--max-label-bytes 4096`, `--nearby-rows 2`, and `--max-output-bytes 262144` by default. Suggestions neither select aggregation records nor alter cells. `sheet_contexts` lists every selected sheet, even when no table is suggested. Its sourced `inspection_range` encloses all stored cells and complete merge extents; `unclassified_bounds` locates evidence outside candidate tables, such as date fields or report notes. These are inspection envelopes, not additional inferred tables, and may include gaps or overlap candidates. Use `read` for large ranges; HTML requires full intersecting merges. The stored-cell scan limit also bounds scanned merge records and per-candidate preview merge visits. Each candidate keeps its full `source` and offers a `preview_range` enclosing nonempty saved values with complete intersecting merges. Omitted stored-cell/formula counts make template tails explicit; the preview is an inspection convenience and may still include blanks or unrelated context. Use the full source for exhaustive evidence.

`read-table --format markdown|html` returns a JSON envelope with the original range and citations for every requested coordinate. The default is `markdown`, with the existing `markdown` field and coordinate-by-coordinate pipe table. Markdown pipe tables cannot express merged cells. `--format html` instead returns an `html` field containing a standalone HTML document with observed merges rendered as `rowspan` and `colspan`. It also retains structured merge sources and any stored cells covered by a span. HTML preserves merge geometry and evidence; it does not reproduce native HanCell fonts, colors, arbitrary number formatting, drawings, or exact display layout. `extract --format json` remains the canonical extraction command.

HTML output contains no stylesheet or inline CSS. Cell and drawing text use preformatted elements to preserve spaces, tabs and line breaks; nested text elements also preserve a leading newline. Citations, merges and formula evidence remain available.

`--formula-view evidence|saved-values` applies to either format, with or without `--output`. The default `evidence` view retains formula expressions beside their saved results and freshness. `saved-values` puts the existing cached result in each formula cell. Both views prefix typed error caches with `[saved error]`, so a saved `#N/A` error is distinct from the same text. Non-date numbers keep their original lexical spelling, including zero. Booleans display `true` or `false`, and textual caches keep their evidence text. Missing caches display `[missing saved result]`. Present-empty caches retain their empty-string or uninterpreted-scalar distinction. Unsupported or uninterpreted values remain marked. No formulas are calculated, and saved results retain their recorded freshness, normally `unknown`.

The saved-values document retains each original formula record, including its expression, kind, attributes, shared index/reference, saved cache, and freshness. HTML puts it in collapsed details within the cited cell; Markdown appends a cited formula-evidence supplement. Merge-covered stored records remain in their existing evidence section. The JSON envelope and any `--output` receipt add `formula_view: "saved_values"` for this option; the field is omitted in the default evidence view. Formula evidence still consumes the cell/output budgets, so saved-values mode is a reading preference, not a way to omit oversized metadata.

Recognized date-formatted numbers automatically display ISO dates using the workbook’s date system, including saved formula results. HTML retains the raw serial under **Date details**; Markdown includes a serial annotation. Other numeric values stay numeric. Unsupported or ambiguous formats stay raw; see [date display rules](TABLES.md).

Save a browser-viewable file directly from the local cultural heritage workbook:

```bash
untack sheets data/corpus/files/01f95dd4c12bd0eb8c892b99b84178661cf8c561ff827014c5ad3038896fb7ac.cell
untack read-table data/corpus/files/01f95dd4c12bd0eb8c892b99b84178661cf8c561ff827014c5ad3038896fb7ac.cell \
  --sheet "대한민국 문화유산" --range "C2:I23" --format html \
  --formula-view saved-values --output report-values.html
```

When you follow a table suggestion, pass its `source.file_hash` to
`read-table --expected-file-hash` or `view --expected-file-hash`. An inventory
from `sheets` reports the same hash in `file_hash`.

`--output PATH` writes the selected HTML or Markdown document and returns a small JSON receipt containing `source`, `extraction_status`, `complete_for_requested_range`, `format`, `output_path`, and `bytes` (the rendered file's UTF-8 byte count). The destination's parent must exist. Rendering and receipt encoding finish before a temporary file in that directory is written and atomically renamed into place. An existing regular file is replaced without a prompt. Directories, symlinks, and the input workbook's canonical path are refused; Unix device/inode checks also refuse hard-link aliases. Failed rendering, invalid destinations, and failed replacement preserve an existing destination. `invalid_output` identifies a refused path; `output_io` identifies a filesystem failure.

The receipt includes `saved: true` and `exit_status_reason: "partial_workbook_extraction"` (or `"complete"`), plus a `presentation` summary shared with stdout table envelopes. It reports date-display policy and actual date, merge, covered-record and formula counts; `formulas_evaluated` is false.

Exit `2` can accompany a successfully saved file and receipt when workbook extraction is partial; check `extraction_status` independently of `complete_for_requested_range`. Both standalone formats display extraction status, native-layout limitations, and sheet visibility. Literal values that resemble rendered state markers are explicitly quoted as text, and non-normal formulas show their kind and available shared index/reference. Original cells remain unchanged. Without `--output`, stdout retains the existing full JSON envelope; redirecting that response directly to `.html` saves JSON.

Both formats default to `--max-rows 100`, `--max-columns 32`, `--max-cell-bytes 4096`, and `--max-output-bytes 131072`. Without `--output`, the output budget includes the complete serialized JSON envelope and its newline. With `--output`, the UTF-8 document and JSON receipt must each fit the limit; unused envelope metadata does not consume the file-export budget. Both table commands include hidden content and state that policy. They fail with `table_request_failed` if rendering cannot fit a bound, with `read` recovery described in the error; final JSON encoding can report `output_limit`. The paginated cell workflow remains available. HTML also rejects a range that cuts through a merge or contains overlapping merges. Select a range containing each intersecting merge in full. See [TABLES.md](TABLES.md) for rendering details, inference limitations, and the separate evaluation gate.

## Input readers

Input detection uses bytes, not the filename suffix. Supported readers cover OOXML (including supported Strict and pre-release forms), CFB HanCell Cell8 (`0x1001`), Excel BIFF2–8/Nexcel, BIFF4W embedded worksheets, and Excel 2002/2003 XML Spreadsheet files. See the [current capability matrix](CAPABILITIES.md) for verified scope and unresolved semantics. Unsupported formats fail explicitly. Password-to-open requires the explicit option below. Binary formula tokens and caches are retained; any reconstructed expression is labeled as derived. Formula results always come from saved caches.

`export` selects a reader using bounded cell-density sampling: canonical extraction for dense data, compact XML where useful, and calamine with custom metadata handling for large sheets dominated by blanks. Unusual layouts retain canonical handling. It keeps original numeric lexicals and formula-cache distinctions, while avoiding safe blank-cell allocations. `extract`, query commands and HTML `view` retain the complete canonical evidence model. The library exposes reader selection, per-sheet performance routes, fallback reasons, scalar differences, omitted-blank counts and stage timings through `content::ContentWorkbook::report()`; these diagnostics are not added to clean Markdown. Legacy exports use the native sparse binary reader.

For clear and password-protected OOXML, `export` skips shared-expression
reconstruction because its document uses saved caches. Original formula metadata
is still validated; translation-only diagnostics are outside this projection.
`extract`, queries, `read-table` and `view` still reconstruct expressions and
report translation limitations. The saved-value reader keeps all input, cell,
metadata, retained-text and time limits; text it never derives consumes no
retained-text budget.

## Reusing an immutable workbook snapshot

`untack session FILE` parses the canonical workbook once. It reads one JSON object per stdin line and immediately writes one JSON response per line. Supported operations are `sheets`, `inspect`, `find`, `read`, `chunks`, `links`, `formula-caches`, and `charts`. Successful response bytes match the corresponding one-shot command when the extraction mode and query options match.

```bash
printf '%s\n' \
  '{"operation":"sheets"}' \
  '{"operation":"inspect","sheet_id":"sheet:1","kinds":["sheet","preview_cell"]}' \
  '{"operation":"find","query":"총사업비"}' \
  '{"operation":"read","sheet_id":"sheet:1","range":"A8:B8","cells_only":true}' \
  '{"operation":"links","sheet_id":"sheet:1","query":"example.invalid"}' \
  | untack session fixtures/synthetic/agent-report.cell
```

`inspect` accepts `preview_cells` (default 5) and `kinds`, an array of exact,
case-sensitive item kinds. Omit `kinds` or send an empty array to include every
kind. Kind order and duplicate entries have no effect.

`find` requires `query` and accepts
`case_sensitive` (default true), `context_radius` (default 1), and
`include_formulas`, `include_annotations`, `normalize_nfc`, and `calendar_dates`
(all default false). Set `normalize_nfc` for the same Unicode matching as
`find --normalize-nfc`, or `calendar_dates` for `find --calendar-dates`.
An optional A1 `range` confines `find` to one worksheet rectangle.
`read` requires either `range` or `defined_name` and accepts `cells_only`.
`defined_name` uses the same saved OOXML name rules as `read --defined-name`.
The session reads the original snapshot, and the selected physical range
shares the same continuation as an explicit read with the same options.
`links` accepts an optional case-sensitive `query` on saved hyperlink fields.
Use `sheet` for an exact name or stable ID, or `sheet_id` for a stable ID
only. Supply one selector for `read` or when using `range` with `find`. You can omit both selectors for `charts`, `formula-caches`, `inspect`, `links`, and unscoped `find`.
Keep the same selector, range, and search modes when resuming a paginated query.
To exchange an inspection continuation with one-shot `inspect`,
match `sheet` to `--sheet` or `sheet_id` to `--sheet-id`. Keep the same kinds,
preview count, and query options.

`inspect`, `find`, `read`, `links`, `formula-caches`, and `charts` accept an `options` object with the documented
`QueryOptions` fields for pagination, visibility, output budget, and expected file hash.
To exchange a hyperlink continuation with the one-shot `links` command, keep
the same workbook bytes, query, and options. Match `sheet` to `--sheet` or
`sheet_id` to `--sheet-id`.
`sheets` accepts `include_hidden` and `max_output_bytes` (defaults true and 65,536).
Use `name_contains` for the same name filter as the one-shot command. Add
`page_size` to page through the matching sheets.
Use `expected_file_hash` to check the session's original workbook hash.
The session rejects unknown top-level fields.

Use a `formula-caches` request to audit saved results in the same snapshot as
your other queries. You can omit `sheet_id` or use `sheet` for a name, and omit
`state` to include every cache state. The response and continuations match the
one-shot command.

```json
{"operation":"formula-caches","sheet_id":"sheet:1","state":"missing","options":{"page_size":20}}
```

The session is an explicit snapshot: every source reference identifies the bytes read when it started. Subsequent file changes/deletion do not alter that snapshot. Start a new session to observe new bytes. Continuations and expected-hash checks use the same snapshot identity.

### Page sheet inventories in a session

Send a positive `page_size` up to the configured `max_response_items`. Send
each page request on its own line. The session returns the
[`untack.sheets.page.v1` envelope](#sheet-discovery).

```json
{"operation":"sheets","page_size":1}
{"operation":"sheets","page_size":1,"continuation":"TOKEN"}
```

Replace `TOKEN` with the first response's `continuation` and repeat until
the token is null. Keep `page_size`, `include_hidden`, and `name_contains`
the same. You can change `max_output_bytes` between pages. One-shot `sheets`
and session requests can share tokens when the workbook bytes and inventory
options match.

### Read saved charts in a session

Start `untack session FILE --charts` to include saved chart data in the
snapshot. In this session, `inspect` includes chart coverage and diagnostics.

```json
{"operation":"charts","sheet_id":"sheet:1","options":{"page_size":10}}
{"operation":"inspect","preview_cells":0}
```

Pass the returned token as `options.continuation` to read the next page. Keep
the same startup mode for `inspect`, all `read` requests (including
`cells_only`), `find` with annotations, and `chunks`. A token from the other
mode returns `changed_request`. Chart responses and continuation tokens work like the
[one-shot chart commands](#read-saved-chart-data).

A `charts` request returns `charts_not_enabled` if the session started without
`--charts`. The session continues to read requests. Start a new session with
`--charts` for chart queries. Chart extraction can affect workbook coverage,
extraction status in other replies, and the session's exit status.

### Page chunks in a session

Keep the session's stdin open. Read each response line before sending the next
request. These requests get a chunk page and read a cell in the same snapshot.

```json
{"operation":"chunks","page_size":50,"max_output_bytes":65536}
{"operation":"read","sheet":"sheet:1","range":"A1","cells_only":true}
```

`chunks` requires a positive `page_size` up to the configured `max_response_items`.
To select one sheet, send its exact `sheet_id` from `sheets` or a chunk record.
A `range` requires `sheet_id`. `include_hidden` defaults to `true`,
`include_pictures` and `with_context` default to `false`, and `chunk_bytes` defaults to 2048.
`max_output_bytes` defaults to the configured
output ceiling. It counts the complete page, including its trailing newline.
Optional `expected_file_hash` checks the snapshot's original workbook hash.
A mismatch returns `changed_input` for that request. The session still accepts
later requests.

Index the `records` in order. If `continuation` is null, the selection is complete.
Otherwise, send the string with the next `chunks` request. Keep the same workbook
bytes, `sheet_id`, `range`, `include_hidden`, `include_pictures`, `with_context`, and `chunk_bytes`. You can change
`page_size` or `max_output_bytes` between requests. The response envelope and
continuations work the same way as in [one-shot pages](#resume-an-index-in-bounded-pages).
A session reuses the current sheet's table hints for the same range and
visibility selection. It can resume within a split value, annotation or
picture field. Earlier cursors can replay records from the beginning.

### Optional disk cache

Use `--cache-dir DIRECTORY` to keep a snapshot between sessions.
This option is available on Unix.
The CLI creates a private directory if it does not exist.
An existing directory must permit access only to its owner.
Do not use a symbolic link for the cache directory.

```bash
untack session book.cell --cache-dir data/session-cache
```

Each cache key includes the executable hash, original input hash, filename, size, extraction limits, and whether chart extraction is enabled.
A changed key requires a new extraction.
The CLI checks the snapshot checksum before it reads the JSON model.
A damaged entry causes a new extraction.
An entry that is not complete also causes a new extraction.

Cached numbers keep the same floating-point values.
Response fields, source hashes, and continuation rules are unchanged.

`--max-cache-bytes` limits each entry, including its header.
The default is 512 MiB. The allowed range is 1 KiB through 8 GiB.
If a snapshot is larger than this limit, the session continues without saving it.
A cache write failure also leaves the extracted snapshot available for queries.
Cache processing uses the extraction time limit.

The CLI does not remove old entries automatically. Remove the cache directory when it is no longer needed.

Cache files contain extracted workbook content.
Use a directory that you trust.
Password sessions bypass all cache reads and writes.
The cache does not create a decrypted file.
Without `--cache-dir`, the CLI uses only the in-memory snapshot.

`--max-requests` defaults to 1,000 and cannot exceed 1,000. `--max-request-bytes` defaults to 65,536 and cannot exceed that value, including newline bytes. Oversized lines/counts stop the process with a stderr error before unbounded allocation.

A request error produces one JSON error object on stdout, then the session reads
the next request. The `max_output_bytes` ceiling in `--limits` covers the error
object and its newline. If the full object exceeds the ceiling, the session keeps
the error code and sends a shorter message. If that object still exceeds the
ceiling, the session stops with an `output_limit` error on stderr.

EOF ends the session. Exit 1 means any request/transport failed; otherwise exit 2 means partial extraction or any truncated response, and exit 0 means all requested responses were complete. There is no overall response array to retain in memory. Each query has its own existing limits; the original canonical model remains resident until exit. Idle stdin has no wall-clock deadline.
