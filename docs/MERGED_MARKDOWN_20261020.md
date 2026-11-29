# Compact merged-sheet export — 2026-10-20

A merge no longer forces every populated row in a sheet into HTML. Export now
uses HTML for connected row groups that require spans and Markdown for other
rows. A vertical span stays inside one HTML group. Full-width merged rows that
occupy one retained row become paragraphs, including any values beneath the
anchor. A merge that collapses to one retained slot needs no HTML.

Column positions remain aligned to the sheet's retained columns. Later Markdown
groups use empty headers so a continuation data row does not become a header.
Blank lines separate HTML groups from following Markdown. Literal hyphen rules
and indented paragraphs remain text, and control-character quoting retains the
whole original string.

## Original workbook measurements

The comparison checked the 17 original spreadsheet inputs in
`fixtures/acquisition.json` plus the large school workbook used by the earlier
export reports. No measured file increased in either tokenizer.

| Measurement | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Combined UTF-8 bytes | 713,021 | 672,735 | 5.65% |
| Combined `cl100k_base` tokens | 344,293 | 326,446 | 5.18% |
| Combined `o200k_base` tokens | 266,674 | 248,405 | 6.85% |
| School workbook UTF-8 bytes | 54,018 | 46,639 | 13.66% |
| School workbook `cl100k_base` tokens | 24,001 | 21,027 | 12.39% |
| School workbook `o200k_base` tokens | 20,280 | 17,220 | 15.09% |

Token counts use tiktoken 0.12.0 with the named encodings. They do not predict
every agent model's tokenizer or task accuracy. Short HTML groups can increase
the number of separate tables even while total markup shrinks: the school
workbook has 89 HTML groups instead of 27 whole-sheet HTML tables.

## Runtime sample

Four release processes per binary exported the school workbook, alternating
which binary ran first. Median elapsed time was 3.300 seconds before and 3.385
seconds after (2.6% higher in this sample). Median peak RSS was 46,314 KiB before
and 46,270 KiB after. These few trials do not establish a speed improvement or
a general performance bound. Each output matched its recorded export hash.

## Content and geometry checks

Markdown-it 4.0.0 rendered both exports with table support. A separate HTML
parser compared sheet headings, paragraph text, cell order, column positions,
and row/column spans. It rejected overlaps and spans crossing a group boundary.
Generated empty headers were excluded. A full-width row with one cell was
allowed to become a paragraph. Surrounding cell/paragraph whitespace was
trimmed for comparison; exact whitespace and visual layout equivalence are not
claimed. All 18 comparisons and extraction exit-status comparisons passed.

Six negative controls rejected altered text, an oversized rowspan, a changed
colspan, a missing cell, reordered cells, and a duplicated cell. A positive
control accepted the intended full-width-row-to-paragraph transformation.

The public runner passed 699 Rust tests and 22 Python tests, plus formatting,
fixtures, and maintained-document links. Seventeen private Rust tests were
skipped. New cases cover connecting vertical spans, covered values, compacted
merges, later headerless groups, literal paragraphs, control characters, and
exact output-byte limits.

The [result record](MERGED_MARKDOWN_20261020.json) pins both binaries, per-file
measurements, the comparison scripts, and the runtime sample. Local exports and
raw evidence remain under ignored `data/merged-bands-20261020/`. Original inputs
are unchanged and are not redistributed. This change does not extend parser
format coverage or resolve the remaining native binary layouts.
