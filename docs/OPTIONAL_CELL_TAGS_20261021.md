# Compact HTML cells in Markdown — 2026-10-21

Merged Markdown groups now omit redundant `</td>` end tags. Cell starts,
row/table boundaries, spans and literal content remain explicit. For example:

```html
<tr><td rowspan="2">Group<td>First</tr>
<tr><td>Second</tr>
```

The [HTML optional-tag rules](https://html.spec.whatwg.org/multipage/syntax.html#optional-tags)
permit this at the next cell or the end of its row. The exporter retains
`</tr>` before the newline, preserving whitespace outside the last cell.
These groups remain [GFM HTML blocks](https://github.github.com/gfm/#html-blocks).
Consumers should parse embedded markup as HTML, not XML. Standalone `read-table`
HTML and canonical evidence models are unchanged.
Issue #37 tracks the
change; the [result manifest](OPTIONAL_CELL_TAGS_20261021.json) pins the release,
code and retained checks.

## Original exports and token measurements

All 576 original exports were compared. Of these, 177 contain changed HTML
cells; the other 399 remain byte-identical. The implementation removes exactly
10,576 cell end tags and nothing else. Original source hashes and exit codes
match before and after.

| Measurement | Before | After | Saved |
| --- | ---: | ---: | ---: |
| UTF-8 bytes | 9,866,566 | 9,813,686 | 52,880 |
| `cl100k_base` tokens | 4,934,726 | 4,908,172 | 26,554 |
| `o200k_base` tokens | 4,036,314 | 4,009,779 | 26,535 |

No individual file increases in either tokenizer. The workbook with the most
removed tags loses 1,208 tags: its token counts fall from 15,736 to 12,666 and
from 13,094 to 10,025, respectively. These measurements use tiktoken 0.12.0;
they do not establish savings for every tokenizer or an agent-task accuracy gain.

Every changed export passes both Markdown-it CommonMark/table rendering and
GFM rendering, followed by strict HTML5 tree construction using html5lib 1.1.
The complete trees are identical before and after, including text, whitespace,
attributes, element order and merge spans. The actual release output then
matches each pre-verified candidate byte-for-byte. This is syntax/tree evidence,
not a native spreadsheet visual-rendering oracle.

## Generated layouts, models and limits

An authored XML Spreadsheet workbook exercises 180 sheets, 621 disjoint merges
and 2,697 nonblank cells, including empty cells, literal tag strings, entities,
URLs, Unicode and multiline values. Both renderers produce identical before/
after HTML5 trees, and every source cell's unique text prefix survives once.
Ten controls detect changed cell kinds, removed/extra cells, altered spans and
changed text. The generated input is separate from original-file evidence.

The complete-model comparator covers 1,429 paths, representing 1,420 unique
source hashes. All 1,381 readable models remain byte-identical; two inputs stay
locked, 46 expected exclusions stay rejected, and there are no failures.
Cursor bindings and format coverage do not change.

The public runner passed **746 Rust tests and 24 Python tests**, formatting,
fixtures and documentation links. Seventeen private Rust tests remained ignored.
Existing merge cases now assert the compact syntax; a regression case preserves
literal `</td>` text and succeeds at the exact output-byte limit while rejecting
one byte less. Row/table delimiters and Markdown block separators still count
toward output limits.

## Runtime and reproduction

The original with the most removed tags measures median 12.497 ms before and
12.980 ms after, with peak RSS 9,040 and 8,786 KiB (four warmup pairs, 40
alternating measured pairs). The largest original full export measures
1,257.3 ms before and 1,239.5 ms after, with peak RSS 139,140 and 138,778 KiB
(three warmup pairs, 12 measured pairs). Measurements include process startup
and complete export to `/dev/null`; these small samples make no general speed
claim.

```bash
cargo test -p untack-core --locked --test content_export
python3 scripts/check_project.py
data/research-venv/bin/python data/optional-cell-tags-20261021/evaluate.py
python3 data/optional-cell-tags-20261021/verify_exports.py
data/research-venv/bin/python data/optional-cell-tags-20261021/check_layouts.py
python3 scripts/compare_full_models.py \
  --baseline data/optional-cell-tags-20261021/hancell-before \
  --binary target/release/untack \
  --manifest data/vml-identifiers-20261021/combined-manifest.json \
  --password-files data/full-model-gap-20261020/password-files.json \
  --output data/optional-cell-tags-20261021/full-models
```

Local source workbooks, password files and generated exports remain ignored.
This change improves agent-context size; it does not resolve native formula,
font, table-record or older chart coverage gaps.
