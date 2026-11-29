# List markers inside Markdown tables — 2026-10-21

Markdown export omits redundant list-marker backslashes after the first table
column. Across 648 checked originals, 27 exports lose 3,029 escapes while
preserving their complete parsed HTML trees in both tested renderers. This saves
383 `cl100k_base` tokens and 212 `o200k_base` tokens, with no per-file increase.
The [result manifest](TABLE_LIST_MARKERS_20261021.json) pins the implementation,
release identities and validation artifacts.

## Context and behavior

The additional publisher originals contain many
numbered labels in noninitial table columns. The exporter previously treated
these values like paragraph starts, writing text such as `101\. Station` even
though a preceding pipe keeps it inside a table cell.

The escape helper now receives the column context. In later columns, it leaves
list-like `1.`, `2)`, `-` and `+` prefixes literal. Paragraphs, full-width merged
paragraphs, sheet headings and first-column text retain their existing guards.
All other literal escaping remains in place, including source backslashes,
pipe characters, emphasis, links and HTML markup. Newlines still use `<br>`;
raw HTML tables retain their existing output. No source values, caches,
canonical fields or cursor bindings change.

The public regression checks header/body cells, first-column guards, bare
markers, whitespace, multiline values, source backslashes, separated prose,
model immutability and exact byte budgets. All 38 focused export tests pass.

## Original-file verification

The independent experiment locates tables with markdown-it, splits their
physical pipe delimiters, and removes only eligible marker escapes from later
columns. It operates on retained baseline Markdown rather than Rust structures.
Every actual current export must match this independently transformed text.
For each changed original, both cmark-gfm and markdown-it output is parsed with
html5lib and compared recursively: element names, attributes, text, tails and
child ordering must match exactly, with no normalization.

| Check | Result |
| --- | --- |
| Expanded canonical comparison | 1,453 readable models identical; zero changes or failures across 1,502 paths |
| Remaining inputs | Three locked; 46 expected rejections |
| Established/new clear exports | 27 smaller, 621 byte-identical, all 648 independently checked |
| Markdown bytes | 9,182,097 → 9,179,068 |
| Token savings | 383 cl100k / 212 o200k; no file increases |
| Clear hyperlink originals | Two compacted, 30 byte-identical; all parsed trees preserved |
| Encrypted exports | One compacted by one byte, six byte-identical; zero token delta |

Of the 27 changed clear exports, 25 belong to the established set and two to the
new publisher set. Export sets overlap and their counts should not be summed.
The seven encrypted originals also retain their exit statuses and receipt fields,
apart from the expected output-byte count for the compacted file. Their original
encrypted bytes are unchanged. Equal canonical models can still contain explicit
partial-coverage diagnostics; this is not a new format-support claim.

## Authored controls and performance

Sixty source-authored marker values cover ordinary tables, prose, sparse rows,
full-width merges, vertical merges and mixed spans across six worksheets.
Both renderers preserve the complete baseline tree, and the 60 table rows are
also compared directly with the source text after the table parser's existing
edge-space trimming. Eight corruption controls detect changed text, altered
spans and an unprotected paragraph list marker. Exact-budget success and
one-byte-short atomic-output failure are checked through the CLI.

Alternating complete extraction/export measurements include process startup:

| Workload | Pairs after warmup | Median before / after | Peak RSS median before / after |
| --- | ---: | ---: | ---: |
| Original with many numbered table labels | 30 | 212.604 / 214.337 ms | 38,272 / 37,868 KiB |
| Largest retained Markdown export | 12 | 1,253.649 / 1,262.321 ms | 138,862 / 138,526 KiB |

Both timings are about 1% slower in this run. No speed improvement is claimed;
the benefit is cleaner raw Markdown and modest token savings. Benchmarks ran
after compilation and before the concurrent verification jobs.

The public runner passes 820 Rust tests and 24 Python tests, with 17 private Rust
tests ignored, plus formatting, fixture and documentation-link checks. Private
original comparisons are separate from the public gate. Development-cache
cleanup is recorded in the result manifest; originals and release binaries remain.

Private reproduction scripts are under `data/table-list-markers-20261021/`:
`experiment.py`, `verify_exports.py`, `verify_authored.py`, `verify_links.py`,
`verify_encrypted_exports.py` and `benchmark.py`. The full-model check uses
`scripts/compare_full_models.py` with the expanded manifest under
`data/youngjin-native-20261021/`. Original workbooks are not redistributed.
Issue #92 tracks this change.
