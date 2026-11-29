# Isolated literal tildes — 2026-10-21

Markdown export leaves a lone tilde literal within its complete inline context.
For example, a saved date range now reads `2020~2026` without an unnecessary
backslash. Across 702 retained original exports, 69 lose 206 backslashes,
saving 184 `cl100k_base` / 187 `o200k_base` tokens with no per-file increase.
The [result manifest](SINGLE_TILDES_20261021.json) records executable identities,
validation artifacts and measurements.

## Behavior and boundaries

A tilde needs another tilde to form strikethrough. The renderer scans the suffix
at the first tilde and omits its escape only when no second tilde exists in the
same inline context. Ordinary text without a tilde needs no additional scan.
Sheet headings, ordinary paragraphs and individual Markdown table cells each
supply their own context. Covered values in a full-width merged paragraph are
counted together because generated `<br>` separators do not end that context.

Pairs and runs retain their escapes, even if a more aggressive delimiter analysis
might shorten them. Source backslashes and literal controls retain their existing
handling. URL trigger guards remain necessary to preserve existing parsed text
and link behavior. Raw HTML table output does not change. Canonical evidence,
source hashes, formulas, cursor bindings and reader coverage do not change.

The two public regressions cover headings, header/body cells, multiline text,
backslashes, URLs, control characters, covered merge values, model immutability
and exact output-byte limits. All 40 focused export tests pass.

## Independent verification

The experiment operates on retained Markdown, independently of the Rust model.
It identifies complete headings, paragraphs and table cells using markdown-it,
and removes an escape only when that context contains exactly one tilde.
Every actual CLI export must equal this independent transformation.
For each changed original, both cmark-gfm and markdown-it render the result with
strikethrough enabled. html5lib parses each output; complete recursive trees must
match, including element names, attributes, text, tails and child order, with
no normalization.

| Check | Result |
| --- | --- |
| Expanded canonical comparison | 1,507 readable models identical; zero changes or failures across 1,557 paths |
| Remaining inputs | Three locked; 47 expected rejections |
| Clear original exports | 69 smaller, 633 byte-identical; all 702 independently checked |
| Markdown bytes | 9,429,806 → 9,429,600 |
| Token savings | 184 cl100k / 187 o200k; no file increases |
| Clear hyperlink originals | All 32 outputs and complete parsed trees identical |
| Encrypted original exports | All seven outputs, exit statuses and receipts identical |

Equal canonical models may retain explicit partial-coverage diagnostics; this is
not a new format-support claim. Export sets overlap and counts are not additive.
The joint model comparison includes the newly acquired NEO publisher originals
and the separately classified share-metadata artifact.

## Authored cases and timing

A source-authored XML Spreadsheet contains 160 values across six worksheets:
prose, tables, sparse rows, full-width merges and HTML spans. Cases include
whitespace, CRLF, Unicode, pipes, backslashes, tilde runs and URL/email text.
Both parsers preserve complete baseline trees, and all 160 table rows are
compared directly with their source text after the table parser's existing
edge-space trimming. Eight negative controls detect changed text, changed spans
and newly activated strikethrough. The CLI succeeds at the exact output-byte
limit and leaves a preexisting destination untouched one byte below it.

A separate authored OOXML package retains values underneath merged anchors.
Nine pairs exercise tildes across covered values, including whitespace,
backslashes, line breaks and URLs. Both complete trees match the baseline;
four negative controls detect content changes or unguarded cross-value
strikethrough. These authored checks are distinct from original-file coverage.

Alternating complete extraction/export measurements include process startup:

| Workload | Pairs after warmup | Median before / after | Peak RSS median before / after |
| --- | ---: | ---: | ---: |
| Original with many literal tildes | 30 | 3,301.908 / 3,229.191 ms | 46,630 / 46,258 KiB |
| Largest retained Markdown export | 12 | 1,320.964 / 1,307.346 ms | 138,668 / 138,432 KiB |

These medians are about 2.2% and 1% lower in this run. This is a small
presentation change, not an established extraction-speed improvement.
Benchmarks ran after release compilation and before the full verification jobs.

## Validation and reproduction

The public runner passes 827 Rust tests and 24 Python tests, with 17 private Rust
tests ignored, plus formatting, fixture and documentation-link checks. Original
comparisons are separate from the public gate. Development-cache cleanup removes
1,194 files / 893.2 MiB; originals and retained release binaries remain.

Private reproduction scripts include `experiment.py`, `verify_exports.py`,
`verify_authored.py`, `verify_merged.py`, `verify_links.py`,
`verify_encrypted_exports.py` and
`benchmark.py`. `scripts/compare_full_models.py` uses the expanded manifest under
`data/youngjin-neo-20261021/`. The updated 702-export baseline is retained as
`data/single-tildes-20261021/export-manifest.json`.

Issue #98 tracks this
change. Private reproduction scripts and artifacts are under
`data/single-tildes-20261021/`; originals are not redistributed.
