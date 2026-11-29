# Compact Markdown table padding — 2026-10-21

Content export removes generated padding around pipe-table cells and delimiter
rows. Every cell delimiter remains, including empty slots. Source whitespace,
escaping, row order, header selection and HTML merge groups are preserved.
Tracked in issue 42.

```markdown
|Name|Value|Note|
|---|---|---|
|A|0||
|B|false|Ready|
```

GFM trims padding between cell contents and pipe delimiters, so generated spaces
are not needed for ordinary cells. See the primary
[GFM table specification](https://github.github.com/gfm/#tables-extension-).
The exporter retains a single protective space when escaped output ends in a
backslash: GFM's table splitter can otherwise consume the following pipe even
when the backslash is doubled. The source-derived fixture caught this case;
the original-only comparisons did not exercise it.

The output-size preflight now uses one byte per slot as its lower bound.
Keeping the old two-byte minimum would reject compact documents that actually
fit. A 100-by-100 diagonal regression fits its exact 10,814-byte limit and fails
one byte below it. Other writes, including protective spaces, still use the
ordinary exact budget checks.

This changes content-only export. Canonical extraction, query cursors,
`read-table` Markdown/HTML and native format interpretation are unaffected.
It does not establish better downstream agent answers; tokenizer counts
measure context size only.

## Validation and measurements

The [result manifest](TABLE_PADDING_20261021.json) pins source and executable
identities, original export comparisons, generated source checks, public checks
and performance samples.

The initial four-variant experiment compared removing left padding, right
padding, both around nonempty cells, and all generated padding. The last option
gave the greatest aggregate savings. The final implementation adds the
backslash-delimiter guard identified by generated source tests.

Across 576 hash-verified originals, 528 exports become smaller and 48 remain
byte-identical. Both `cmarkgfm` and `markdown-it-py` with its table extension
produce byte-identical before/after HTML for every changed document.

| Corpus metric | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Markdown bytes | 9,813,686 | 8,576,168 | 1,237,518 (12.61%) |
| `cl100k_base` tokens | 4,908,172 | 4,396,261 | 511,911 (10.43%) |
| `o200k_base` tokens | 4,009,779 | 3,515,298 | 494,481 (12.33%) |

No original increases under `cl100k_base`. Eight increase under `o200k_base`,
by 48 tokens in total and at most 21 in one file. Aggregate savings do not
promise savings for every document or tokenizer.

The source-derived grid check covers two sheets, 402 stored rows, 40 columns
and 13,847 rendered empty slots, including the generated header. Both renderers
recover every expected position and value. Five mutations per renderer detect
changed values, lost empty slots, unescaped pipes, lost zero values and removal
of the backslash guard. A separate check covers 9,288 source values: all 95
printable ASCII characters, all 9,025 ordered pairs, and 168 strings targeting
backslash/pipe/whitespace/Unicode boundaries. Both renderers preserve every
value and produce identical before/after HTML.
Expected rendered values follow GFM's boundary-whitespace trimming; the public
Rust regression separately checks that source spaces and tabs remain in the
raw Markdown.

The public runner passes 755 Rust tests and 24 Python tests, with 17 private
tests ignored; formatting, fixtures and maintained documentation links pass.
The complete 1,429-path / 1,420-unique-hash comparison retains 1,381 byte-identical
readable canonical models, two locked inputs and 46 rejected inputs, with no
failures. Full native-format support remains unproven.

On the largest export, twelve alternating pairs after three warmups gave median
wall times 1,237.05 → 1,236.19 ms. On the selected sparse original, sixty pairs
after five warmups gave 67.84 → 67.60 ms. These samples include process startup
and complete stdout export to `/dev/null`; they show no material runtime change.
The manifest retains individual measurements and peak RSS. Neither result is a
general speed or memory guarantee.

Original inputs and local outputs remain under ignored `data/`. Reproduction
with the retained corpus and baseline executable:

```bash
data/research-venv/bin/python data/table-padding-20261021/verify_exports.py
data/research-venv/bin/python data/table-padding-20261021/check_grid.py
data/research-venv/bin/python data/table-padding-20261021/check_punctuation.py
python3 scripts/check_project.py
```
