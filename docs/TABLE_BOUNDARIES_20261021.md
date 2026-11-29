# Compact Markdown table boundaries — 2026-10-21

Content exports omit optional table boundary pipes and trailing empty body
cells. The header and separator retain the full width, interior empty cells
keep their separators, and GFM supplies the omitted empty suffix. This reduces
context size without changing saved values, header selection or rendered
geometry. Tracked in issue 48.

## Output behavior

For a three-column table, these body rows preserve the shown positions:

```markdown
First|Middle|Last
---|---|---
|left only
||middle only
left||right
```

Outer pipes are optional and body rows with fewer cells are padded to the
header's width under the
[GFM table specification](https://github.github.com/gfm/#tables-extension-).
The exporter always keeps at least one structural pipe per row. A single
emitted value therefore uses `|value`, even when the original table is wider.
Leading empty cells retain their boundary; leading spaces/tabs retain a guard
against indented code. Strings containing literal controls already use a
quoted representation, so their source indentation is inside those quotes.

Original spaces/tabs and escaped source pipes remain intact. Terminal
backslashes keep their protective spaces. Empty synthetic headers retain every
column, so unheaded data is not promoted to header content. HTML merge groups,
prose, line breaks, sheet order, comments and links use the same presentation.
Consumers should parse GFM tables rather than infer width from a body's pipe
count. Canonical extraction and evidence queries remain available when original
coordinates or missing-versus-empty distinctions matter.

The renderer finds each row's last value with a sparse lookup and retains one
width per row. It does not visit the omitted suffix. The output-size lower
bound uses those widths; using the full grid would wrongly reject compact
sparse output. Exact final-byte checks remain in place.

## Verification

The [result manifest](TABLE_BOUNDARIES_20261021.json) pins executable identities,
source hashes, generated controls, corpus comparisons, token counts and timing.

Three prototypes were compared on the same 576 original exports:

| Form | Bytes saved | `cl100k_base` saved | `o200k_base` saved |
| --- | ---: | ---: | ---: |
| Omit optional trailing boundary only | 17,700 | 1,634 | 1,672 |
| Omit both optional boundaries | 73,360 | 57,148 | 57,221 |
| Boundaries plus trailing empty body cells | 169,856 | 63,640 | 63,555 |

The final release matches the independently applied compact transformation.
Of 576 originals, 528 exports become smaller and 48 remain byte-identical.
Total bytes fall from 8,576,168 to 8,406,312 (1.98%).
Tokens fall from 4,396,261 to 4,332,621 in `cl100k_base` (1.45%) and from
3,515,298 to 3,451,743 in `o200k_base` (1.81%).
No original increases in token count in either encoding.

For every changed original, cmark-gfm and Markdown-it with its table extension
each produce byte-identical HTML before and after the change. This includes
empty cell positions, row counts and markup. It does not claim that a parser
without GFM tables will render these documents correctly.

Generated source checks supplement that comparison:

- 9,339 distinct punctuation, backslash/pipe, whitespace, block-like, Unicode,
  URL and multiline values exercise 18,798 first/last-cell positions. Both
  renderers recover the expected values across 9,460 rows, with literal line
  breaks checked separately from boundary spaces/tabs. Four deliberate
  mutations per renderer fail the expected-grid check.
- Two sparse/headerless sheets have 402 source rows, 40 columns and 14,415
  empty rendered slots. Both renderers recover all 403 rows, including the
  synthetic header. Five mutations per renderer are detected. Markdown shrinks
  from 28,976 to 23,314 bytes with identical HTML.
- A 1,000-column authored header followed by 1,000 one-value rows retains
  999,000 implicit trailing empty positions. Actual exports match independently
  constructed rows: 1,011,907 → 11,903 bytes. This is an authored stress case,
  not an original-corpus token saving.

Rust regressions cover exact strings, source whitespace, controls, empty
boundary/interior cells, backslashes and literal pipes. The 100-by-100 diagonal
case fits its exact 5,762-byte budget; one byte less fails. The wide sparse case
also fits its actual budget without a false full-grid lower bound.
The public gate passes 770 Rust tests and 24 Python tests, with 17 private Rust
tests left ignored. Formatting, fixture and documentation-link checks pass.

The full comparison covers 1,429 paths / 1,420 source hashes. All 1,381 readable
canonical models are byte-identical; the same two inputs remain locked and
46 remain rejected. There are no failures. Query ordering and cursor bindings
are unchanged. This output improvement adds no native format capability and
does not establish complete format support or agent-task accuracy.

## Timing

Alternating process-level measurements include startup, extraction and complete
Markdown export to `/dev/null`:

| Workload | Warmup pairs | Measured pairs | Median before | Median after |
| --- | ---: | ---: | ---: | ---: |
| Largest original | 3 | 12 | 1,225.19 ms | 1,245.86 ms |
| Sparse original selected by byte reduction | 5 | 60 | 78.13 ms | 79.50 ms |
| Authored wide sparse table | 3 | 30 | 32.07 ms | 11.86 ms |

The original-file medians are about 1.7% higher in this sample. The authored
case is about 63% faster because the renderer skips its empty suffixes.
These measurements do not establish a general runtime or memory improvement.
