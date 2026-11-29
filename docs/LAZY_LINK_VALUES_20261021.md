# Deferred hyperlink value comparisons — 2026-10-21

Repeated hyperlinks no longer copy and format the complete saved cell value
when their details have already been seen. An authored 500 KB cell with 10,000
repeated links exports about 4.2 times as fast in the measured workload, with
identical output. The [result manifest](LAZY_LINK_VALUES_20261021.json) pins the
implementation, executables, checks and measurements.

## Change

The [earlier deduplication](HYPERLINK_DEDUP_20261021.md) keeps link details once
per anchor, but still computes `cell_text` before checking the seen-detail set.
For a long saved string, each repeated record therefore copies the entire value
even when it contributes no text. The authored workload performs about 5 GB of
these redundant copies to produce a 500,055-byte export.

The exporter now checks whether a detail is new and differs from the current
combined cell text before obtaining the saved value. When needed, the value is
computed at most once for that hyperlink record, including the missing-cell
case. It is not retained across records. Saved formula caches, display
formatting, comment handling, exact-detail equality, input order and per-anchor
deduplication remain unchanged. Resource checks and canonical evidence are
unchanged; this does not alter cursor bindings or token counts.

The public regression case combines an empty link, a detail matching the whole
commented cell, and 1,000 repeated links. It verifies saved formula precision,
separate saved-value comparison after comments, model immutability and exact
output limits. The focused content-export suite passes all 37 tests.

## Original and authored checks

The complete 1,429-path comparison reports 1,381 identical readable canonical
models, zero changes and zero failures. Two inputs remain locked and 46 retain
their expected rejection. Equal partial models do not establish full support.

All 576 established Markdown exports remain byte-identical: 8,374,418 bytes and
zero token change. A separate comparison covers all 32 clear originals previously
inventoried as containing hyperlinks; every export and exit status is identical.
Seven encrypted original exports and their receipts also match. These sets
overlap and should not be added together as a unique-file count.

The large authored XLSX is independently checked from its XML: one 500,000-byte
saved string and 10,000 repeated links produce precisely the expected cell text
and three distinct details. Both tested Markdown parsers preserve that content.
The exact output budget succeeds; a budget one byte smaller leaves the output
destination unchanged.

A deterministic fidelity probe also checks 5,795 authored values in prose and
two-column tables with cmark-gfm and markdown-it, parsing their HTML with
html5lib. Source text and complete export hashes match both releases with no
errors. These bounded random and adversarial samples exclude leading/trailing
ASCII whitespace and unsupported XML controls; they do not prove every possible
Markdown input safe.

## Performance and limits

Measurements alternate baseline and current complete extraction/export commands,
include process startup, and send output to `/dev/null`. They ran after builds
finished and before the concurrent corpus checks.

| Workload | Pairs after warmup | Median before / after | Median peak RSS before / after |
| --- | ---: | ---: | ---: |
| Authored large cell, 10,000 repeated links | 30 | 181.150 / 42.831 ms | 21,904 / 21,608 KiB |
| Largest retained Markdown export | 12 | 1,237.211 / 1,234.573 ms | 138,860 / 138,482 KiB |

The authored workload improves about 76%; the largest original is essentially
unchanged. This is a targeted allocation improvement, not a general extraction
speedup. New, distinct link details can still require saved-value computation.
No output compaction or new format coverage is claimed.

The public runner passes 819 Rust tests and 24 Python tests, with 17 private Rust
tests ignored, plus formatting, fixture and maintained-link checks. Private
original comparisons are separate from that public gate. Build-cache cleanup
is recorded in the result manifest; originals and release executables remain.

Private reproduction scripts live in `data/lazy-link-values-20261021/`:
`author.py`, `verify_authored.py`, `verify_links.py`, `verify_exports.py`,
`verify_encrypted_exports.py`, and `benchmark.py`. The full-model comparison
uses `scripts/compare_full_models.py`; fidelity probes are under
`data/markdown-fidelity-20261021/`. Originals and generated local outputs are
not committed. Issue #88
tracks the change.
