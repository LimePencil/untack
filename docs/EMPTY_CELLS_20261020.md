# Compact empty Markdown cells — 2026-10-20

Content export now writes an empty Markdown table slot as ` |` instead of
`  |`. Nonempty values retain their surrounding spaces. The same change applies
to generated empty headers. Every delimiter and column position remains present;
this removes padding rather than workbook content.
Issue #19 tracks the change.
The [result manifest](EMPTY_CELLS_20261020.json) pins the tested source,
executables and verification artifacts.

For example:

```markdown
| Name | Count | Note |
| --- | --- | --- |
| A | | Ready |
| B | 0 | |
```

GFM trims padding between cell content and its delimiters; empty cells do not
need two spaces. See the primary [GFM table specification](https://github.github.com/gfm/#tables-extension-).
The exporter still uses spaced nonempty values for readability. HTML merge
groups, paragraph rendering, literal escaping and header selection are unchanged.
Canonical evidence, native readers and query cursors are unaffected.

The preflight output-size lower bound also changes from three to two bytes per
table slot. Otherwise the shorter output could be rejected before rendering
despite fitting its configured limit. A 100-by-100 diagonal regression now fits
its exact 21,214-byte budget and fails at one byte less.

## Measurements

The private comparison reopened 461 hash-verified originals: 174 modern,
285 native and two additional workbooks. Of their Markdown exports, 347 become
smaller and 114 remain byte-identical. All exit codes match. Every before/after
GFM HTML document is byte-identical; an independent Markdown parser also
confirms ordered content and valid table geometry.

| Corpus metric | Before | After | Reduction |
| --- | ---: | ---: | ---: |
| Markdown bytes | 9,981,874 | 9,820,646 | 161,228 (1.62%) |
| `cl100k_base` tokens | 5,073,607 | 4,912,379 | 161,228 (3.18%) |
| `o200k_base` tokens | 4,180,263 | 4,019,035 | 161,228 (3.86%) |
| HTML tables | 414 | 414 | 0 |

No original increases in token count under either tokenizer. These are measured
context-size savings, not a claim about downstream agent-answer quality.

On the largest original export, twelve alternating measured pairs after three
warmup pairs gave median full-export times of 1,237.403 ms before and
1,241.051 ms after. Median peak RSS was 139,298 KiB and 138,834 KiB respectively.
This local measurement includes startup and stdout serialization discarded by
`/dev/null`; it shows no material speed or memory change, not a speedup.

## Validation

The public runner passed 730 Rust tests and 22 Python tests, plus formatting,
fixture checks and maintained-document links. Seventeen private Rust tests
remained ignored. Existing output expectations now use the shorter empty slots;
the new regression covers the exact sparse-output limit.

A separate authored XML Spreadsheet contains 201 rows and 40 retained columns,
with 6,908 empty cells, numeric zero, false, literal punctuation and multiline
text. Both `cmarkgfm` and `markdown-it-py` recover every source value in its
expected row and column. Before/after HTML is identical in both parsers. Removing
an empty slot or changing a value is detected by each source comparison.
That fixture shrinks from 41,161 to 34,253 bytes.

Original hashes are checked before and after extraction, and executable hashes
are checked before and after each campaign. Original workbooks, generated
fixtures and raw per-file results remain under ignored `data/`.

With the retained private inputs and baseline executable:

```bash
data/research-venv/bin/python data/empty-cells-20261020/check_grid.py
data/research-venv/bin/python data/empty-cells-20261020/compare.py
data/research-venv/bin/python data/empty-cells-20261020/benchmark.py
```
