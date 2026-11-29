# Compact columns within separated content blocks — 2026-10-20

Content export now removes empty columns within blocks separated by empty
source rows. Previously, every row used the entire sheet's retained column
set, leaving many empty cells when different parts of a sheet used different
columns. The school workbook falls from 46,639 to 39,184 bytes and from
89 to 43 HTML tables.

The partition sweep keeps any retained vertical merge together, including
chains of spans across multiple empty rows. Consecutive blocks with identical
column sets stay together, avoiding new headers for ordinary tables with
spacer rows. Comments and hyperlinks count as content. Later blocks never
promote text rows into headers. Covered values remain in reading order;
merges that become full-width within a block can use the existing paragraph
presentation.

These breaks do not assert independent semantic tables. A sparse table with
spacer rows can become several blocks. Column positions are local to each
block; original alignment remains available through `read` and `read-table`.
Canonical extraction, evidence APIs, cursors, and native-format coverage are
unchanged.

## Original-workbook results

The before/after check reopened 461 distinct original files with verified
source hashes: 174 modern, 285 native Cell, and two additional legacy files.
Export status was unchanged for every input. Of the outputs, 322 changed and
139 remained byte-identical.

| Measurement | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| UTF-8 bytes | 10,079,035 | 9,982,907 | 0.95% |
| `cl100k_base` tokens | 5,118,745 | 5,073,697 | 0.88% |
| `o200k_base` tokens | 4,225,520 | 4,180,349 | 1.07% |
| HTML tables | 485 | 414 | 14.64% |

For the school workbook alone, token counts fall from 21,027 to 17,593
(`cl100k_base`, 16.33%) and from 17,220 to 13,759 (`o200k_base`, 20.10%).
Twelve originals increase by at most 10 tokens each because separate blocks
can require extra empty headers. These measurements use tiktoken 0.12.0;
they do not establish downstream model accuracy.

## Content and layout verification

An independent Markdown parser (`markdown-it-py` 4.0.0, CommonMark plus tables)
and HTML parser checked every before/after output. Ordered sheet headings and
nonempty cell/paragraph text matched, including repeated values and line
breaks; outer whitespace was normalized for this comparison. Every table had
consistent row widths, nonoverlapping spans, and no spans beyond its final
row. The comparison intentionally permits different grouping and omitted
empty columns; it does not assert unchanged cross-block alignment.

A separate oracle reread the school workbook's original ZIP/XML, reconstructed
the content coordinates and merge geometry, and checked all 29 sheets and
1,022 populated cells against the new rendered rows. It rejected 56 controls
with missing rows or altered spans. Drawing paragraphs remain after the cell
content; their text is included in the full before/after comparison.

New Rust cases cover local columns and empty slots, later headers, merge chains
across gaps, comment-only rows, covered values, and exact output limits. A
1,000-cell sparse authored workbook now produces 4,009 bytes instead of a
3,012,014-byte sheet-wide grid. The existing adjacent-row
diagonal limit case still rejects genuinely oversized output.

The public runner passed 710 Rust tests and 22 Python tests, plus formatting,
fixtures, and maintained-document links. Seventeen private Rust tests were
skipped. An authored CLI check also confirmed success at the exact output
limit and preservation of an existing destination at one byte below it.

In six alternating trials of the authored sparse workbook, median end-to-end
export time fell from 0.047 to 0.014 seconds and peak RSS from 11,946 to
8,510 KiB. These are small local-process measurements, not general performance
guarantees.

For the final release's six alternating school-workbook trials, median time
was 3.315 seconds before and 3.360 seconds after (1.4% higher). Trial ranges
overlapped: 3.20–3.53 seconds before and 3.29–3.44 seconds after. Median peak
RSS was 46,664 versus 46,064 KiB. This does not establish a school-workbook
speed improvement.

The [result record](BLOCK_EXPORT_20261020.json) pins binaries, manifests,
comparison results, the XML oracle, public checks, and paired timing runs.
Private originals and generated reports remain under ignored
`data/block-export-20261020/`; historical measurements are unchanged.

With the retained originals and research environment, repeat the private checks:

```bash
data/research-venv/bin/python data/block-export-20261020/compare.py
data/research-venv/bin/python data/block-export-20261020/audit_school.py
python3 data/block-export-20261020/benchmark.py
```
