# Literal Markdown preservation — 2026-10-20

Content export now preserves cells containing only a list marker, such as
`1.`, `1)`, `-`, or `+`. Previously these became empty list items when rendered
as prose or isolated full-width merged rows. The escaping check recognized
whitespace after the marker but missed the end-of-line case.
Issue #15 tracks this
fix. The [result manifest](LITERAL_MARKDOWN_20261020.json) pins tested source,
executables, harnesses, and results.

## Output changes

The exporter escapes bare list markers, leaves closing brackets unescaped
because opening brackets are always protected, and avoids doubling backslashes
before ordinary text. Backslashes adjacent to ASCII punctuation, converted
line breaks, or the end of a value remain escaped. Tildes stay protected:
GFM supports both single- and double-tilde strikethrough.
See the primary specifications for
[list items](https://spec.commonmark.org/0.31.2/#list-items),
[backslash escapes](https://spec.commonmark.org/0.31.2/#backslash-escapes), and
[GFM strikethrough](https://github.github.com/gfm/#strikethrough-extension-).

The renderer also removes redundant generated blank lines between prose
blocks and sheets. It keeps one blank line between blocks; original cell
line breaks remain `<br>`. HTML merge geometry, source cells, saved values,
query responses, and canonical extraction are not changed by this patch.

## Validation

The public runner passed 723 Rust tests and 22 Python tests, plus formatting,
fixtures, and maintained-document links. Seventeen private Rust tests were
skipped. Three new public regression tests cover bare markers in prose and
full-width rows, required versus redundant escapes, and sheet separation.
Existing exact-output and output-limit tests pass with the new spelling.

A separate private check authors an XML Spreadsheet workbook from 18,400
unique strings. It includes punctuation sequences of lengths one through
three, 4,000 deterministic random sequences, and selected Unicode, link-like,
backslash, line-break, and list-marker cases. Each string appears in prose,
table, and full-width merged-row contexts. Expected visible text comes from
the authored strings, with line-ending normalization and outer whitespace
trimming; it is not derived from either export.

Both `cmarkgfm` 2025.10.22 and `markdown-it-py` with tables recover every one
of the 73,605 expected content items, including sheet names and sentinels.
The baseline loses 16 values and creates 32 unintended list/container tags.
The updated output has no unintended structural tags. Three deliberate
mutations—unescaping a marker, changing a value, and enabling a literal
link—are detected. The generated fixture uses an explicit 512 MiB XML retained
budget and 128 MiB output budget; those are private check settings, not new
defaults.

The original-file comparison checks 461 hash-verified inputs: 174 modern,
285 native, and two additional files. For every input, the before/after GFM
HTML is byte-identical, exit codes match, and the independent parser confirms
ordered text and valid table geometry. It also verifies source hashes before
and after extraction. Markdown spelling changes in 380 files; 81 stay identical.
The original corpus contains no demonstrated bare-marker failure in these
rendered contexts; the source-derived cases establish that regression.

| Corpus metric | Before | After |
| --- | ---: | ---: |
| Markdown bytes | 9,982,907 | 9,981,874 |
| `cl100k_base` tokens | 5,073,697 | 5,073,607 |
| `o200k_base` tokens | 4,180,349 | 4,180,263 |
| HTML tables | 414 | 414 |

The token reduction is approximately 0.002%, so this is principally a
correctness fix. Nine files increase under `cl100k_base` and seventeen under
`o200k_base`; fewer characters do not guarantee fewer tokens in every file.
No agent-answer improvement is inferred from these counts.

For the largest original export (3,549,569 baseline output bytes), twelve
alternating measurement pairs after three warmup pairs gave median full-export
times of 1,228.856 ms before and 1,231.639 ms after. Median peak RSS was
139,140 KiB and 138,860 KiB respectively. This local check includes startup
and stdout serialization discarded by `/dev/null`; it shows no material
speed or memory change in this case, not a cross-platform performance claim.

With the retained private inputs and research environment:

```bash
data/research-venv/bin/python data/literal-markdown-20261020/check_literals.py
data/research-venv/bin/python data/literal-markdown-20261020/compare.py
data/research-venv/bin/python data/literal-markdown-20261020/benchmark.py
```

Original workbooks, generated fixtures, and individual exports remain under
ignored `data/`. These checks cover the stated cases and parser versions;
they do not establish identical behavior in every Markdown dialect.
