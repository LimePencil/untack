# Compact Markdown table separators — 2026-10-21

Content export now uses one hyphen per table delimiter cell: `-|-` instead of
`---|---`. The complete column count, headers, body text and merged-cell HTML
are preserved. This reduces repeated formatting tokens in agent context.
See issue 54 and the
[pinned result manifest](TABLE_SEPARATORS_20261021.json).

The [GFM table specification](https://github.github.com/gfm/#tables-extension-)
allows hyphen delimiter cells, including its single-hyphen alignment example.
Both cmark-gfm and markdown-it's CommonMark table extension accept the shorter
unaligned cells. This is the existing GFM content-export contract; arbitrary
Markdown dialect compatibility is not claimed. Evidence-oriented range
renderers retain their own output format.

## Measured output

Across 576 original exports, 528 become smaller and 48 remain byte-identical.
The change shortens 7,663 delimiter cells in 1,256 rows.

| Metric | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| UTF-8 bytes | 8,406,312 | 8,390,986 | 15,326 |
| `cl100k_base` tokens | 4,332,621 | 4,327,470 | 5,151 |
| `o200k_base` tokens | 3,451,743 | 3,446,476 | 5,267 |

No file increases its token count in either encoding. Both renderers produce
identical complete HTML for all 576 pairs, and all 1,056 deliberate separator
mutations change the parsed result. This measures formatting cost, not agent
answer accuracy.

## Preservation checks

Actual release exports are compared against the 576 source-identified outputs
from the preceding table-boundary campaign. The allowed transformation is
restricted to generated all-hyphen separator rows. Every exported file must
match that transformation exactly, with source hashes checked before and after.
Both renderers must then produce byte-identical complete HTML. Removing the
first separator cell's hyphen supplies a negative control in each changed file.

A separate authored XML Spreadsheet contains 21 tables across widths 2, 3, 4,
10, 100, 1,000 and 16,384. Each width exercises a textual header, an empty
synthetic header over numeric data, and an omitted trailing body suffix.
Literal hyphens, pipe-like strings and backslashes remain source text. Parsed
rows/cells are checked against the authored grids in both renderers. The exact
output-byte limit succeeds; a limit one byte shorter fails without creating an
output file.

Existing public export tests cover exact budgets, headerless tables, literal
source `---` values, sparse suffixes, preserved indentation, Unicode, merged
HTML and immutable source models. Only expected generated separators and their
byte counts change. Full-model comparisons cover the separately retained
canonical evidence. No cursor change is needed.

The 1,429-path complete-model comparison retains 1,381 byte-identical models,
with zero changes or failures, two locked inputs and 46 rejected inputs.

The public runner passes 780 Rust tests and 24 Python tests; 17 opt-in Rust
tests remain ignored. Formatting, fixture and maintained-link checks pass.

## Performance and cleanup

Alternating process-level timings include reading and serialization. The
21-table authored workload changes from 653.01 to 649.69 ms median over 20
measured pairs. The largest original export changes from 1261.26 to 1265.95 ms
over 12 pairs, an increase of about 0.37%. These results do not establish a
general speed improvement. The authored workload uses a 512 MiB XML-retention
limit in both binaries; the original export uses default limits.

Development build cache cleanup removes 857.8 MiB. Release/baseline binaries,
originals, authored fixtures, exports and detailed validation evidence remain.

The complete measurements, executable/source identities, public checks and
cleanup record are stored in the companion manifest. Original workbooks and
local reports remain under ignored `data/`.
