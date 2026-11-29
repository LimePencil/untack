# Literal URLs and compact identifiers — 2026-10-21

GFM's automatic URL recognition treated Markdown escape backslashes as saved
URL characters. An original path such as `sub07_02_04` became visible as
`sub07\_02\_04`, with `%5C` added to the generated link destination.
The exporter now preserves the original address text.
Issue #30 tracks the
fix; the [result manifest](LITERAL_URLS_20261021.json) pins all measurements.

Single underscores between letters/digits and hashes after a letter/digit
remain literal, making identifiers such as `customer_name` and `C#` easier
to read. Word-edge underscores, underscore runs and heading delimiters
retain their protection. This follows
[CommonMark's delimiter rules](https://spec.commonmark.org/0.31.2/#emphasis-and-strong-emphasis)
and [heading rules](https://spec.commonmark.org/0.31.2/#atx-headings).

When a URL-like run contains characters that still need escaping, the exporter
escapes its `://` or `www.` trigger. That address renders as ordinary text,
preventing GFM's autolink parser from bypassing the escapes. Simple URLs can
remain automatic links. The lookahead caches each whitespace-delimited run
so repeated URL triggers cannot cause quadratic scanning. HTML span groups
continue to use HTML escaping; canonical hyperlink metadata is unchanged.
See the [GFM autolink and escape rules](https://github.github.com/gfm/#autolinks-extension-).

## Original-file verification

All **576 original exports** preserve byte-identical CommonMark-with-tables
HTML, ordered content and valid table geometry. GFM visible content now agrees
with that content for every file. Sixty Markdown files change; 46 contain
corrected GFM text. A separate ZIP/ElementTree checker verifies all **132
corrected text items** against unchanged original XML strings and hyperlink
relationships, including multi-line combinations. All 132 deliberate text
changes fail the source check. Original hashes are checked before and after.

| Measure | Before | After |
| --- | ---: | ---: |
| Markdown bytes | 9,867,197 | 9,866,424 |
| `cl100k_base` tokens | 4,934,677 | 4,934,662 |
| `o200k_base` tokens | 4,037,151 | 4,036,267 |
| HTML tables | 415 | 415 |

The net reductions are **773 bytes, 15 `cl100k_base` tokens and 884
`o200k_base` tokens**. Twelve files increase in the first tokenizer and six in
the second because literal protection can add escapes. This is primarily a
text-correctness fix, with modest aggregate savings; it is not a measured
agent-answer quality improvement.

The complete-model comparison checks **1,429 paths / 1,420 unique hashes**:
all 1,381 readable responses are byte-identical, with zero changes or failures.
The same two unavailable-password inputs remain locked and the 46 expected
exclusions remain rejected. Extraction metadata and cursor bindings are
unchanged. This export change adds no new native-format interpretation.

## Authored cases and checks

Both `cmarkgfm` and `markdown-it-py` recover the expected source text for
18,529 distinct strings in prose, tables and full-width merged rows.
Additional checks cover 105 URL cases in HTML rowspans and 12 sheet headings.
Together they verify 74,461 ordered content items and reject three deliberate
content/markup mutations. The previous exporter fails the GFM URL cases;
its CommonMark text agrees with the source expectations.

Public regressions cover Unicode identifiers, protected delimiters, URL
punctuation, repeated URL triggers, independent runs and exact output-byte
limits. The public runner passes **736 Rust and 22 Python tests**, formatting,
fixture checks and documentation links. Seventeen private Rust tests remain
ignored. Release builds pass with the existing linker deprecation warning.

The result manifest records a bounded largest-export timing/RSS comparison
with three warmup pairs and 12 alternating measured pairs. Its scope includes
process startup and parsing. Median time is 1,244.8 ms before and 1,246.2 ms
after; median peak RSS is 138,862 and 138,616 KiB respectively. This shows
no material regression in the measured case and no general throughput gain.

```bash
python3 scripts/check_project.py
data/research-venv/bin/python data/identifier-markdown-20261021/check_literals.py
data/research-venv/bin/python data/identifier-markdown-20261021/compare.py
data/research-venv/bin/python data/identifier-markdown-20261021/verify_sources.py
python3 scripts/compare_full_models.py \
  --baseline data/identifier-markdown-20261021/hancell-before \
  --binary target/release/untack \
  --manifest data/vml-identifiers-20261021/combined-manifest.json \
  --password-files data/full-model-gap-20261020/password-files.json \
  --output data/identifier-markdown-20261021/full-models
```

Private originals, passwords and generated exports remain under ignored
`data/`. The source check is a separate implementation, not an independently
staffed evaluation or a spreadsheet visual oracle. Native string extensions,
unresolved FONT fields, older chart associations and vendor semantics remain
subject to the existing coverage limits.
