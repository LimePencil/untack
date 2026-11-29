# Compact literal angle escapes — 2026-10-21

Content-only Markdown now spells literal angle brackets as `\<` and `\>`.
Merged HTML table groups retain `&lt;` and `&gt;`. This reduces formatting cost
without treating saved text as HTML. See issue 61
and the [pinned results](ANGLE_ESCAPES_20261021.json).

[CommonMark punctuation escapes](https://spec.commonmark.org/0.31.2/#backslash-escapes)
permit the shorter spelling. The existing URL guard prevents autolinks from
consuming escape characters; headings, paragraphs and pipe-table cells retain
literal text. Canonical evidence, query cursors and evidence-oriented range
renderers are unchanged.

## Measurements and preservation

Across 576 original exports, 37 become smaller and 539 stay byte-identical.
Both cmark-gfm and markdown-it produce identical complete HTML for every pair.
No individual file increases its token count in either measured encoding.

| Metric | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| UTF-8 bytes | 8,390,986 | 8,390,752 | 234 |
| `cl100k_base` tokens | 4,327,470 | 4,327,350 | 120 |
| `o200k_base` tokens | 3,446,476 | 3,446,350 | 126 |

These savings are modest and do not measure agent answer accuracy. Actual
release exports must match an independent transformation of the preceding
verified Markdown exactly: replace only angle entities outside generated HTML
table blocks. Source hashes are checked before and after export. The renderer
comparison rejects all 74 deliberate corruptions of changed original outputs.

A separate set of 39 authored XML workbooks checks headings, paragraphs,
Markdown cells and merged HTML cells. Cases include tag/comment-like text,
URL boundaries, literal entities, Unicode, indentation, newlines and one to six
backslashes. Parsed blocks are compared with source-derived expectations in
both renderers; Markdown table edge whitespace follows its existing trimming
rules. All 78 corrupted-heading controls are rejected. Exact stdout budgets
succeed; one-byte-smaller budgets fail without overwriting an existing output
file. An authored 60,000-angle workload also preserves rendered HTML while
shrinking from 420,013 to 300,013 bytes.

The complete 1,429-path comparison retains 1,381 byte-identical models, with
zero changes or failures, two locked inputs and 46 rejected inputs. The public
runner passes 788 Rust tests and 24 Python tests; 17 opt-in/private Rust tests
remain ignored. Formatting, fixture and maintained-document links pass.

## Performance and cleanup

Alternating process-level medians include warmups, parsing and complete output
to `/dev/null`. The measurements do not establish a general speed improvement.

| Workload | Measured pairs | Before ms | After ms |
| --- | --- | --- | --- |
| Authored 60,000 angles | 100 | 13.080 | 13.459 |
| Largest original export | 12 | 1237.872 | 1242.348 |

Removed 1,187 development-build files (858.7 MiB). Release/baseline binaries,
originals and verification artifacts remain. Source and executable hashes,
full timing data identities and validation results are pinned in the manifest.
