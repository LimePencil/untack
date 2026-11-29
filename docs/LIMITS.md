# Resource budgets

`untack_core::limits::Limits` supplies bounded defaults for package parsing, sparse extraction, and responses. Library callers may provide an explicit configuration. Partial JSON configuration retains defaults, while unknown keys are rejected so a typo cannot silently ignore a requested budget. Zero means no allowance, never unlimited; output bytes, response items, and content-chunk characters must be positive for a usable request.

These are limits on counted work and retained data, rather than a hard process RSS guarantee. XML trees, Rust collections, allocation overhead, and repeated strings consume additional memory. Extraction checks record/string budgets incrementally before expanding shared strings or retaining another record. Range requests filter sparse stored records and never walk or allocate the full rectangle between distant cells.

| Field | Default | Counted resource |
| --- | ---: | --- |
| `max_input_bytes` | 64 MiB | Original input bytes read, before ZIP/CFB initialization |
| `max_zip_entries` | 4,096 | Actual ZIP entries or live CFB directory objects |
| `max_binary_records` | 2,000,000 | Physical records in a legacy Workbook stream |
| `max_expanded_bytes` | 256 MiB | Total actual uncompressed package bytes |
| `max_part_bytes` | 64 MiB | One actual uncompressed package part |
| `max_xml_part_bytes` | 32 MiB | One XML part's source bytes |
| `max_xml_name_bytes` | 4,096 bytes | One XML QName, local/prefix name, namespace URI, or namespace declaration name/URI |
| `max_xml_depth` | 128 | Nested XML element depth |
| `max_xml_nodes` | 2,000,000 | Total element records encountered in one XML parse, including discarded streamed rows |
| `max_xml_retained_bytes` | 64 MiB | Retained XML names/attributes/text plus modeled structure and inventory accounting per parse |
| `max_sheets` | 256 | Workbook sheets |
| `max_shared_strings` | 1,000,000 | Actual shared-string records |
| `max_shared_string_bytes` | 64 MiB | Retained decoded shared-string text |
| `max_cells` | 3,000,000 | Actual stored cell records across the workbook |
| `max_metadata_items` | 2,000,000 | Retained metadata objects, including number formats, style records, rules, pivots, drawing, rich text and extensions |
| `max_string_bytes` | 8 MiB | One retained scalar string |
| `max_decoded_text_bytes` | 128 MiB | Aggregate retained model text, including raw/typed/formula copies and metadata |
| `max_processing_millis` | 30,000 | Cooperative elapsed work, separately for extraction and a query request |
| `max_encryption_iterations` | 1,000,000 | Password derivation rounds, checked before the noninterruptible hash loop |
| `max_output_bytes` | 8 MiB | Entire serialized output response or canonical extraction |
| `max_response_items` | 1,000 | Items returned in one bounded response page |
| `max_preview_chars` | 256 | Inspect text-window ceiling when cell previews are enabled |
| `max_content_chunk_chars` | 65,536 | Unicode scalar characters in one recoverable text window |

Metadata object counts are independent of cell and retained-text budgets: a workbook with few cells can still exceed `max_metadata_items` through nested rules, cache rows, drawing records or extension trees. These collections also consume string/text and output budgets.

OOXML counts each retained worksheet row record, column range, merge, hyperlink, and classic comment. Comment records with no stored cell at their anchor also consume one metadata item.

Explicit-password extraction validates input/container sizes and derivation rounds before cryptography. The dependency's key-derivation loop is noninterruptible; elapsed time is checked before and after it, with `max_encryption_iterations` bounding its uninterrupted work. Decryption and extraction share the password wrapper's elapsed allowance. Decrypted data is retained in memory and remains subject to the reader budgets; these limits do not imply an RSS cap. The CLI separately caps password-file input at 4096 UTF-8 bytes.

One MiB is 1,048,576 bytes. String/data budgets count UTF-8 bytes; preview/window positions count Unicode scalar characters. JSON escaping and envelope metadata also consume output bytes. Request-specific limits may reduce these ceilings but must not silently raise them.

Legacy CFB extraction reuses these budgets: original bytes use `max_input_bytes`; live directory objects, including the root storage, use `max_zip_entries`; each user stream, directory stream, mini FAT, and root mini stream uses `max_part_bytes`; declared user-stream sizes together use `max_expanded_bytes`. FAT/DIFAT locations and every normal/mini-sector chain are checked against actual input bounds, cycles, shared allocations, and declared lengths. Unused directory slots do not allocate model entries. All live streams are checked even when their contents remain unsupported. Directory paths have string/text limits; retained binary hexadecimal evidence counts UTF-8 bytes and is checked before encoding. Multi-cell records retain local byte slices rather than duplicating a full physical record for every cell. No worksheet dimensions produce a dense grid.

The query defaults request 100 page items, 256 text characters, and 32 elements/entries per nested array/object window. Array/object-window requests share the `max_response_items` ceiling. Text/array/object windows expose current and original paths plus offsets so repeated requests can recover their full contents. Per-original-path collection offsets allow independent recovery of nested vectors/maps; any nonzero global or per-path offset requires the expected original file hash.

With `inspect --preview-cells` greater than zero, `--text-limit` must fit both `max_preview_chars` and `max_content_chunk_chars`; exceeding either produces `invalid_limit`. This is an enforced request limit, not silent clipping to a different requested window. `--preview-cells 0` disables the preview ceiling, including when `max_preview_chars` is zero, while ordinary text-window limits still apply. `read` and `find` use `max_content_chunk_chars` independently of the preview ceiling.

`sheets` defaults to a 64 KiB JSON-plus-newline budget and returns the full selected sheet inventory or fails with `output_limit`. It has no page or preview limit. `read-table` defaults to 128 KiB for its complete encoded envelope. With `--output PATH`, the UTF-8 document and JSON receipt must each fit the configured output limit before changing the destination; the unused full JSON envelope is not built or budgeted. Row, column, cell, and merge checks still apply. See [TABLES.md](TABLES.md) for row, column, cell, and merge constraints.

`read-table --formula-view saved-values` retains full formula records in HTML details or Markdown notes. For each displayed formula cell, the saved-result text plus serialized original `Formula` must fit `--max-cell-bytes` (4,096 by default) before markup escaping. The complete escaped document, citations, and formula evidence remain subject to `--max-output-bytes`; stdout envelopes and direct-export receipts also obey that limit. A short saved number does not allow a long formula record to bypass those bounds.

Input/entry/expanded budgets are checked against declared metadata before decompression and against actual data while reading. A misleading ZIP size or worksheet dimension does not establish a safe allocation size. XML rejects unsupported external entities/DTDs and counts decoded retained data so entity processing cannot evade source-byte budgets. The retained-model text budget counts each owned copy, including repeated shared-string references and formula cache/raw duplication. It also covers names, comments, hyperlink metadata, and number-format metadata. Aggregate counters use checked arithmetic.

Native compressed-row expansion checks cell and row counts before copying.
Each copied cell or row metadata item consumes a conservative serialized-size
bound from `max_decoded_text_bytes`, including structural bytes; copied nested
objects and array items consume `max_metadata_items`. Counting streams into a
size accumulator without building intermediate JSON. Time checks run during
expansion. Repetition records cannot evade limits by storing a large interval
in eight bytes.

Native table evidence charges each physical record to the metadata budget, full
record hex and opaque tails to the decoded-text budget, and decoded strings to
both scalar and aggregate text budgets. String lengths are checked before
allocation, with checked byte offsets and per-record time checks. Table ranges
do not allocate cells or a dense grid. Named property aliases charge each
retained string copy to the same scalar and aggregate text limits before cloning.
Framed formula sections and reconstructed expression objects also consume metadata
budget; token/auxiliary hex, method/value strings and diagnostics consume text
budget. The shared formula reader additionally bounds token bytes, stack depth,
array values and expression size. Configured extraction-limit errors propagate;
an unsupported expression keeps its framed source bytes and an explanation.

Native table associations index global records once and charge every derived
association and each retained source-record index to `max_metadata_items`.
Repeated references charge their copied index lists before allocation; source
ID counts cannot multiply output without consuming budget. Method strings use
decoded-text limits, and indexing/copy loops check time. Derived ranges do not
change observed cell bounds or allocate worksheet cells.

Binary filter evidence charges each physical record and each retained operand
to `max_metadata_items`. Complete record hex, operand hex, trailing bytes,
stream names and decoded scalar text consume decoded-text budgets. String
counts are checked before allocation and bounded by the record; per-record
time checks also apply. Declared filter column counts never allocate columns.

The XML-name ceiling bounds metadata keys and the original JSON pointers used for recoverable object/text windows. It applies to names and namespace URIs, rather than arbitrary attribute values; those retain the separate scalar/aggregate budgets. An expanded attribute-map key can combine a bounded namespace URI and local name. Oversized names fail explicitly before being retained instead of being shortened into an ambiguous key.

The elapsed budget is cooperative. Package/XML/extraction loops check elapsed time against an extraction start. Each inspect/find/read request separately starts its own query deadline, including visibility-index construction and preview eligibility scans; extraction plus query is not promised to finish within one shared 30-second wall-clock interval. Hidden-row and merged hidden-column indexes avoid rescanning all visibility records for every cell. The checks do not interrupt a blocking OS read or promise termination at an exact instant. A slower machine can therefore reject a large otherwise supported file; this is a visible resource-limit outcome. Canonical serialization and sheet-inventory encoding have exact output-byte bounds; they do not independently enforce this query deadline. CLI operational errors go to stderr, with a non-success exit code.

Extraction limit failures report the resource, allowed count, and observed count through `LimitError`; query budget/deadline errors carry explicit query error codes. Extraction returns partial content only when the omitted scope and coverage can be described reliably. It must otherwise fail explicitly. Request truncation is separate: deterministic continuation and text/collection windows recover omitted response content using the unchanged original file hash. Canonical extraction does not silently truncate the workbook.

## Initial measurement basis

The retained 174-file corpus provides the initial sizing evidence, rather than a claim of universal support or permission to redistribute those workbooks. The fixture agent measured maxima of 5,932,536 compressed bytes, 49,151,936 expanded bytes, 2,121,306 explicit cell records, 45 entries, and 29 sheets. The largest selected genuine representative has 414,731 cells and 11,744,203 expanded bytes. Defaults include measured headroom, and the cell ceiling was raised to 3,000,000 after checking the corpus's largest file.

The independent streaming XML measurements in [fixtures/measurements.json](../fixtures/measurements.json) found maxima of 11,618,358 XML-part bytes, 50,943 shared-string records, 2,578,353 shared-string-part XML bytes, 1,354,841 decoded shared-string UTF-8 bytes, and 2,480 bytes in one string. Those measurements do not expand shared strings once for every cell reference; extraction counts its own retained copies separately.

A targeted standard-library XML-name scan of the seven pinned genuine fixtures on 2026-10-15 found a maximum of 26 UTF-8 bytes in an element/attribute local name or namespace prefix and 73 bytes in a namespace URI. This scan checked expanded names and namespace declarations, rather than original lexical QName spelling; the separate 4,096-byte QName/name/URI budget provides headroom without leaving metadata keys unbounded.

The initial budgets remain provisional. Stress behavior and extraction timings are recorded with fixture/validation results. A file fitting these observed size maxima may still exceed XML-node, decoded-text, elapsed, or output budgets. In particular, acceptance into the retained corpus does not imply extraction under all defaults. Inspect/find/read are the practical path for workbooks whose full canonical JSON exceeds the output budget.

The automated stress corpus covers misleading dimensions, isolated far-away cells, long strings, repeated shared-string references, excessive XML nesting/nodes, damaged/missing package parts, and changed-input continuation. Tests lower budgets to exercise explicit failures without creating uncontrolled allocations. No CI configuration is required; run the documented local checks before publishing changes.

## Retained-model improvement — 2026-10-16

Optional formula payloads now allocate only for formula-bearing cells, while duplicate-cell detection retains addresses for one row at a time. Duplicate-row and cell-containment checks preserve cross-row validation. Shared strings retain a second decoded projection only when it differs from the source text; both retained copies count toward the shared-string budget. The full sparse cell model is still retained; this is not a streaming query or a hard RSS cap. See [the recorded memory measurements](NEXT_IMPROVEMENTS_RESULTS.json) and `scripts/benchmark_memory.py` for isolated-process before/after RSS measurements.

For new runs, `benchmark_memory.py` uses GNU time on Linux to measure the CLI process's peak RSS in KiB. It verifies the binary, workbook and inventory across repetitions before writing a report.

Table preview merge closure is capped at `max_scanned_cells` merge visits per candidate, in addition to existing cell/merge scan and candidate limits. Preview bounds remain sparse and do not allocate a coordinate rectangle. Cells-only read scope and table presentation summaries count against their complete response/receipt byte budgets.

The JSON-lines `session` command retains one canonical workbook and reuses it for at most 1,000 queries. Each request line is capped at 65,536 bytes, each response uses existing output/query limits, and requests are processed and flushed individually. This reduces repeated parsing, not the memory required for a single canonical snapshot. File changes do not invalidate an existing session: it intentionally describes the original hash until restarted. See [the session contract](CLI.md#reusing-an-immutable-workbook-snapshot).

Content export indexes retained merge rectangles sparsely. `max_metadata_items`
bounds retained merges per sheet, and a zero `max_processing_millis` permits no
export work. `max_output_bytes` bounds emitted Markdown and retained content
text, with a minimum-size check for unmerged table groups. That check uses
each body's last populated column rather than the original grid width, because
GFM supplies trailing empty cells from the header. Sparse row lookups and one
width per emitted row avoid scanning those omitted suffixes. It is not charged
for a row-by-column merge grid. Output limits are not a hard process RSS cap.
