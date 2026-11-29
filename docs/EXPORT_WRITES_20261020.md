# Batched literal text writes — 2026-10-20

Content export copies each uninterrupted literal text span in one write instead
of checking the byte limit and appending once per Unicode character. Markdown
and HTML escaping, CRLF normalization, literal control quoting and output
limits retain their previous behavior.
Issue #23 tracks the
change; the [result manifest](EXPORT_WRITES_20261020.json) pins the source,
executables and private evidence.

On a rejected literal span, the writer locates the first complete UTF-8
character that crosses the limit. This preserves the previous `actual` value
in limit diagnostics. Backslash escapes retain their two-write accounting.
No truncated document is returned.

## Validation

The public runner passed 732 Rust tests and 22 Python tests, plus formatting,
fixture checks and documentation links. Seventeen private Rust tests remained
ignored. The new regression checks exact UTF-8 failure counts and an exact
successful output budget.

Private checks, run separately:

- All 461 hash-verified original exports are byte-identical, including exit
  codes: 174 modern, 285 native and two additional inputs. Their Markdown
  still totals 9,820,646 bytes. Token usage is unchanged.
- All 18,400 authored literal strings retain their expected visible text in
  prose, Markdown tables and full-width merged rows. Both `cmarkgfm` and
  `markdown-it-py` recover all 73,605 expected content items without unintended
  structural tags. Before/after Markdown is identical; all three deliberate
  corruptions are detected.
- A separate library probe compares 116,503 output-budget cases across 310
  strings and four layouts, including HTML rowspans. Complete successful
  results and limit errors are byte-identical.

This patch changes only content rendering. Canonical extraction and query
models were not changed or separately revalidated against the full-model
corpus in this batch.

## Performance

An isolated release-library benchmark constructs the workbook before timing,
then renders it 100 times per sample. Each case has one long cell. Twelve
alternating measured pairs follow three warmup pairs; output allocation is
included, while parsing and process startup are excluded.

| Text case | Before, ms/export | After, ms/export | Reduction |
| --- | ---: | ---: | ---: |
| Plain ASCII | 1.936 | 0.892 | 53.9% |
| Mixed Unicode | 2.708 | 1.347 | 50.2% |
| Frequent escapes and line breaks | 3.726 | 2.935 | 21.2% |

On the largest original export, a separate twelve-pair full-command benchmark
gave medians of 1,234.7 ms before and 1,246.6 ms after, including parsing,
startup and serialization to `/dev/null`. Median peak RSS was 139,014 KiB
and 138,740 KiB. This approximately 1% time increase shows no material
end-to-end improvement in that case. The isolated gains do not establish
equivalent gains for typical short cells or across platforms.

With the retained private inputs and baseline executable:

```bash
python3 data/export-chunks-20261020/compare_exports.py
data/research-venv/bin/python data/export-chunks-20261020/check_literals.py
python3 data/export-chunks-20261020/benchmark.py
python3 data/export-chunks-20261020/benchmark_renderer.py
```

The renderer benchmark and limit probe require separately compiled baseline
and updated library harnesses. Their sources, binary hashes and measured
results are pinned in the manifest. Original workbooks, harness outputs and
baseline binaries remain under ignored `data/`.
