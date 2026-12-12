# Code structure

The workspace contains a read-only extraction library (`untack-core`) and its
command-line interface (`untack-cli`). Readers preserve stored evidence; query
and export layers project that evidence without recalculation. See
[capabilities](CAPABILITIES.md) for supported inputs and [the schema](SCHEMA.md)
for the public evidence contract.

## Data flow

```text
original bytes → workbook detection and optional decryption, or explicit CSV/TSV
              → sparse reader → Workbook evidence model
                              → bounded evidence queries → JSON
                              → retrieval passages and citations → JSON Lines
                              → table discovery/rendering → Markdown/HTML
                              → content export → concise Markdown
```

Password-aware entry points preserve the original encrypted input hash. A
session retains one immutable workbook model for repeated queries. Content-only
export can use a compact or streaming reader instead of retaining the entire
canonical model; those paths have their own coverage and parity checks.
The explicit saved-value entry points skip OOXML formula text decoding and
shared-expression reconstruction. Both modes validate original formula
metadata. Canonical extraction and regular content APIs still derive formula
text.

## Core library

Paths below are relative to [crates/untack-core/src](../crates/untack-core/src/).

| Location | Responsibility |
| --- | --- |
| `lib.rs` | Public module surface. Preserve existing import paths when moving implementation files. |
| `package.rs`, `xml.rs` | Package detection, ZIP relationships, validation, namespace-aware XML and bounded streaming. |
| `package/zip_directory.rs` | ZIP and ZIP64 directory validation before loading package parts. |
| `extract/mod.rs` | Canonical extraction entry points, workbook parsing and orchestration. |
| `extract/delimited.rs` | Explicit UTF-8 CSV and TSV readers. Charge both copies of each decoded field, retaining only the needed cells on inventory and range reads. |
| `extract/worksheet.rs` | Worksheet, row and cell decoding, including saved values, styles and comments. |
| `extract/inventory.rs` | Package and XML feature coverage, including unsupported records and parts. |
| `extract/` helpers | XML readers for number formats, string evidence, validation, pivots, drawing text, extensions, cell metadata and XML Spreadsheet input. |
| `images.rs`, `legacy/images.rs` | Picture format sniffing, picture numbering and reading picture bytes (never fetching links); BIFF8/Cell8 OfficeArt picture store and shapes. OOXML pictures are read in `extract/drawing_text.rs`. |
| `legacy/` | CFB containers and native/older BIFF record readers, formulas, strings and saved feature metadata. Dialect-specific validation stays with its reader. |
| `legacy/worksheet.rs`, `legacy/older/worksheet.rs` | Dialect-specific worksheet records, saved cell values and per-sheet evidence. |
| `legacy/formula.rs`, `legacy/formula/references.rs` | Bounded formula reconstruction and dialect-specific coordinate decoding. Callers supply verified origins; reference helpers do not infer repeated-formula membership. |
| `legacy/formula/functions.rs` | Static function/command names and accepted arities, separate from token validation and rendering. |
| `legacy/formula/names.rs` | Canonical NAME and inert DDE spelling, scope qualification and dialect-specific reference-name checks; existing formula import paths remain available. |
| `legacy/formula/repeat_controls.rs` | Shared branch and offset checks for repeated-row eligibility and native table token text; ordinary formula acceptance stays unchanged. |
| `legacy/formula/repeat_grammar.rs` | Finite token, attribute, function and reference-syntax rules for repeated text; the parent decoder retains eligibility updates, parsing and resource accounting. |
| `legacy/formula/repeat_names.rs` | Physical NAME provenance and a bounded definition-byte profile, separate from expression rendering; also counts potential builtin link visitors without scope filtering. |
| `legacy/formula/repeat_links.rs` | Once-per-globals local-3D/NameX admission and borrowed physical link targets; reuses the loader vector while retaining raw rows through sheet parsing. |
| `legacy/native_table_formulas.rs` | Bounded native section framing and raw evidence; the shared formula reader separately projects token text with bounded absolute references without assigning a worksheet or formula origin. |
| `encryption.rs`, `password.rs` | Bounded decryption and password-aware library entry points. |
| `model/mod.rs`, `model/` helpers | Serializable evidence types and provenance, including chart data when requested. Public types are available through `untack_core::model`. |
| `query/mod.rs` | Public query types and entry points for inspection, search, range reads, and charts. |
| `query/types.rs` | Requests, responses, windows, source identities and query errors. |
| `query/cursor.rs` | Request hashing and continuation validation/encoding. |
| `query/pagination.rs`, `query/projection.rs` | Exact output budgets, pages, text/array windows and bounded field projections. |
| `query/selection.rs` | Sparse ordering, sheet resolution, visibility and range selection. |
| `query/metadata.rs` | Ordered metadata emission with source identities and feature-specific filtering. |
| `query/operations.rs` | Inspection, literal search, range reads, and chart queries. |
| `tables.rs`, `tables/html.rs`, `date_display.rs` | Table API and evidence-preserving rendering in Markdown and HTML, with calendar display. |
| `tables/inference.rs` | Sparse table discovery, tentative headers, and sourced context. |
| `content.rs` | Content-only projection and adaptive export reader selection. |
| `content/compact.rs` | Bounded worksheet scan and removal of simple blank records for content export. |
| `chunks.rs`, `chunks/` | Build cited JSON Lines passages. Native sessions and compact snapshots share the same record writer, byte accounting and resume positions for cell values, annotations and pictures. |
| `spreadsheet.rs` | Compact saved-content snapshots for repeated sparse reads and cited passages. Each open snapshot owns at most one active chunk stream. The WASI reactor exposes these operations through `spreadsheet.mjs`. |
| `export.rs`, `export/merges.rs` | Content rendering and sparse merge sweeps. |
| `limits.rs`, `address.rs` | Resource ceilings and checked cell/range coordinates. |

One-shot `chunks` on unencrypted OOXML can omit eligible styled blanks
from the passage model. Every blank still counts toward the cell limit
and each copy of a custom number format counts toward the text limit.
With context enabled, the reader retains every cell until it has exceeded
the per-sheet table discovery limit. Only then can it omit blanks in later
rows. Sessions retain all stored cells for evidence queries.

Paged extraction remembers the next source ordinal and UTF-8 byte offset,
including a row label when it needs repeating. Only the current sheet's
inferred context is retained. A CLI continuation binds the input and
selection and can be replayed in a new process. A compact stream belongs
to one snapshot and has no portable continuation.

Readers have distinct accounting needs. Do not merge their budgets merely
because counters look similar: retained text, raw records, streamed metadata
and time checks must still be charged at the same points.

## CLI

Paths are relative to [crates/untack-cli/src](../crates/untack-cli/src/).

| File | Responsibility |
| --- | --- |
| `main.rs` | Parse arguments, write final output/errors and return the exit code. |
| `args.rs` | Clap command/flag definitions and query option construction. |
| `commands.rs` | Dispatch commands, select readers and translate results into command output. |
| `input.rs` | Bounded limits-file and password-file loading. |
| `output.rs` | Atomic document writes and output receipts. |
| `session.rs` | Bounded JSON-lines transport using one immutable snapshot. |
| `sheets.rs` | Complete bounded sheet inventory. |
| `images.rs` | Picture listing and saving for `images`. |

Untack omits decorative font, DXF, and table-style decoders.
Chart readers preserve saved chart data when requested.
Number-format resolution and text/phonetic run framing remain content concerns.

## Change and verification boundaries

Keep JSON field names, public Rust paths, CLI flags, source hashes, saved formula
results, item ordering and cursor compatibility stable during structural changes.
A file move does not justify a schema or cursor-version change. Feature additions
that alter metadata order need explicit compatibility decisions.

Tests live beside private helpers where internal behavior matters and in each
crate's `tests/` directory for public API/CLI behavior. Query checks cover exact
budgets, Unicode windows, visibility, metadata pagination and continuation. CLI
checks cover errors, passwords, output receipts, rendering and sessions. Parser
checks distinguish authored fixtures from private original-file evidence.

Start with [development checks](DEVELOPMENT.md) and the [script guide](../scripts/README.md).
Dated audit reports and JSON manifests describe frozen builds; their counts and
source hashes must not be updated to imply that a later refactor ran those checks.
