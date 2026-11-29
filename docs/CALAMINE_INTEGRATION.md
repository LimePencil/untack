# Calamine content integration — 2026-10-16

Complete Markdown exports are **1.31× faster** across all 174 genuine OOXML HanCell workbooks: **23.8% less elapsed time**, with identical Markdown bytes and exit statuses. The largest workbook exports **2.37× faster**, with peak RSS falling from **554.64 MiB to 28.72 MiB**. These are integrated CLI measurements; the separate [reader comparison](READER_COMPARISON.md) measures saved-value inventories.

| Measurement | Previous executable | Integrated executable |
| --- | ---: | ---: |
| Sum of 174 per-file median export times | 10.910 s | 8.312 s |
| Time per decimal MB of compressed input | 0.273 s/MB | 0.208 s/MB |
| Largest workbook median export time | 3.887 s | 1.642 s |
| Largest workbook median peak RSS | 554.64 MiB | 28.72 MiB |
| Highest per-file median peak RSS across the corpus | 554.64 MiB | 176.42 MiB |

`export` now uses a content projection that removes safely omittable blank records before constructing the workbook model. Canonical parsing retains metadata, original numeric spellings, formula-cache presence, errors, comments, links, merges, drawing text, and inherited date/time interpretation. Calamine 0.36.1 supplies saved scalar values where they agree with that lexical interpretation. The main speed and memory gains come from safe blank compaction; metadata and lexical/cache validation remain necessary. Evidence commands retain the canonical extraction path.

The reader routes from actual worksheet records. It inspects at most the first 4,096 cells before choosing the full canonical path when fewer than half are safely removable blanks. Completed scans keep compaction when they remove at least 4,096 records or 25% of the sheet. Calamine scalar verification runs when at least 4,096 records and 50% of the sheet are removed. Other compacted sheets retain canonical scalar parsing. These rules use no input hashes.

The final census used calamine on **34/581 sheets in four workbooks**, compacted with canonical values on 165 sheets, and chose canonical paths for the remaining sheets. Five worksheets required XML compatibility fallback. Across the corpus it omitted **2,728,284 blank records** and retained 1,524,451 cell records. Calamine adopted 3,269 matching scalar values and reported zero mismatches. The largest workbook retained **1,112 of 2,121,306 stored cells**; its 54,215-byte Markdown still hashes to `caadca275fbf0fcf583a1692aac8f4041ee4573ead819f438bb697cf59f0d030`.

Gains vary by input. Of the observed three-run file medians, 50 improved, 123 increased, and one tied. The largest absolute regression was **76.9 ms (+7.5%)** on the dense `15eeb07b…` workbook; the largest relative regression was 47.4% on a small file, from 5.88 to 8.67 ms. Excluding the largest workbook, summed medians fell from 7.023 to 6.670 seconds. An earlier unconditional scalar-verification version made two dense workbooks 30.8–51.1% slower; that evidence motivated the density routing and remains preserved separately.

The corpus totals **40,030,595 compressed bytes**. Measurements used one warm-up followed by three fresh processes per executable/input, deterministic shuffled input order, rotating executable order, and warm filesystem caches. Builds and other workspace validation were paused. Wall time includes startup, extraction, Markdown rendering, stdout writes, exit, and the same GNU `time` wrapper overhead for both versions. GNU `time` measures the export child's peak RSS in Linux KiB, avoiding Python-controller memory inheritance. Input inspection, hashing, and report writing happen outside the timer. Host: Intel Core i7-10700, Linux x86-64 under WSL2; Python 3.14.4, pinned Rust 1.99.0.

Largest-workbook stage probes, collected separately after CLI timing, measured median content extraction at 1.594 seconds and rendering at 0.00071 seconds. Within extraction, compact scanning took 1.075 seconds, calamine scalar reading 0.361 seconds, and package validation 0.064 seconds. These internal stage timings exclude full Markdown stdout writes.

All **174/174** final exports match the preserved executable byte for byte, totaling **10,746,860 Markdown bytes**, with unchanged exit status 2. All 1,392 warm-up/measured benchmark exports also matched their golden hashes and statuses. Validation passed 23 independent content/routing regressions, five benchmark-runner checks, 309 workspace tests, both private-input tests, and release checks covering 21 fixtures, 174 corpus inputs, 16 workflows, and 13 stress cases. Four genuine legacy-file replays also passed; legacy files were outside this OOXML benchmark. Content regressions include exact numeric text, absent/empty/error caches, covered merge values, comment/link-only cells, drawing text, inherited formats, namespace handling, unsafe allocation hints, invalid dimensions, and validation after a sampled dense prefix.

The installed and benchmarked executable SHA-256 is `94178248db9765501b610d0fcd37b610069383c40c5c4a6b40e41f55f13a3487`; the preserved previous executable is `6192e9a96f4bde7d0327bb492ee652f6b20aac7e5f16cda6f0979f72e1f46c4b`. [Machine-readable results](CALAMINE_INTEGRATION_RESULTS.json) include timings, identities, routes, and per-file regressions. Full golden documents, raw runs, census reports, stage probes, and earlier snapshots remain under ignored `data/calamine-integration-validation/`.

Reproduce with the preserved local corpus and executable snapshots:

```bash
python3 scripts/benchmark_content_export.py \
  --baseline data/calamine-integration-validation/hancell.baseline \
  --candidate data/calamine-integration-validation/hancell.final.v3 \
  --golden data/calamine-integration-validation/baseline/manifest.json \
  --output data/calamine-integration-validation/reproduce
python3 scripts/validate_calamine_exports.py \
  --binary data/calamine-integration-validation/hancell.final.v3 \
  --reference data/calamine-integration-validation/baseline \
  --output data/calamine-integration-validation/reproduce-parity
```
