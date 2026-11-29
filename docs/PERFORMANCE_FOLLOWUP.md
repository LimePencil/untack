# Further fixes and processing time — 2026-10-16

The current measured rate is **0.47 seconds per decimal MB of compressed workbook input**, about **2.11 MB/s**, across 174 genuine `.cell` files. This is full parsing through the `sheets` command, including process startup, source hashing, package/XML processing, model construction, inventory encoding and process teardown. It is a local measurement rather than a universal prediction for a 1 MB document.

[Machine-readable results](PERFORMANCE_RESULTS.json) retain binary/source identities, per-file sizes and medians, aggregate results, validation counts and raw-artifact hashes. Previous reports remain historical snapshots.

## Fixes

**Control-character exports.** Decoded NUL was emitted as `&#0;` in HTML. The [HTML parsing standard](https://html.spec.whatwg.org/multipage/parsing.html#numeric-character-reference-end-state) replaces that reference with U+FFFD, losing the visible original value. Literal values containing C0 controls other than tab, newline and carriage return now use a visible JSON-quoted spelling, such as `text: "left\u0000right"`, in both HTML and Markdown. Original stored text, decoded values, formula/cache records and citations remain unchanged. The escaped spelling counts toward output limits.

A synthetic original package containing `left_x0000_right` reproduces the earlier replacement through an HTML parser. The new export round-trips to the original decoded string in both evidence and saved-values views, including formula text results. The Rust regression additionally covers other C0 controls, unchanged workbook evidence and cell-budget failures.

**Redundant parser work.** Ordinary strings no longer build unused decoded copies; repeated references clone a decoded shared-string projection only when one exists. Shared/inline strings without an escape prefix skip the extra projection pass. Explicit cell styles without base inheritance skip row/column/default resolution because those defaults cannot override them. Existing rich-run, escape, style-precedence and resource-budget behavior is preserved.

**Timing evaluation.** The new `scripts/benchmark_throughput.py` uses high-resolution wall-clock timing around each process, with hashing, ZIP inspection, JSON decoding and report writing outside that interval. It avoids the 10 ms polling granularity of the general release validator. Statistics use decimal MB, explicitly count failures, distinguish compressed/expanded bytes and report size bands. Hand-calculated regression tests verify weighting, percentiles and failure handling.

## Timing results

The benchmark used an Intel Core i7-10700 at 2.90 GHz, Linux x86-64, with 16 logical CPUs available. Each binary ran one warm-up and three measured fresh processes per input. Binary order alternated, runs were sequential, and no build/test workload was launched concurrently by this task. OS caches were not flushed. This is a warmed-filesystem benchmark; process startup is still included.

The 174 files total **40.03 MB compressed**, or **153.40 MB expanded**. All measured parses succeeded, retaining partial extraction status for unsupported workbook features. All inventory responses matched across binaries and repetitions. There were 522 measured runs per binary, plus warm-ups.

| Input size | Files | Aggregate seconds per compressed MB |
| --- | ---: | ---: |
| Under 0.1 MB | 138 | 0.620 |
| 0.1–1 MB | 24 | 0.454 |
| At least 1 MB | 12 | 0.464 |
| All files | 174 | **0.474** |

The aggregate divides the sum of per-file median times by the sum of original input sizes. It is not an unweighted average of individual ratios. The median individual-file ratio is **0.579 seconds/MB**, and its 10th–90th percentile range is **0.043–0.972 seconds/MB**. Small-file startup overhead, stored cell counts, ZIP compression and embedded assets make a single linear size estimate imprecise.

The largest workbook is **5.93 MB compressed**, **49.15 MB expanded**, with **2,121,306 stored cells**. Its median elapsed time is **6.81 seconds**, or **1.15 seconds per compressed MB**. Its three measured times were 8.66, 6.81 and 6.78 seconds; raw variation is retained rather than silently removed. The corpus-wide rate per expanded MB is **0.124 seconds**.

The baseline aggregate was **0.471 seconds/MB**, versus **0.474 seconds/MB** after these changes: a **0.7% increase** in the sum of file medians. These runs show **no clear end-to-end speed improvement** from removing redundant parser work. The largest workbook's baseline median was 6.83 seconds. Three repetitions on one host do not establish a statistically reliable speed difference. Full JSON serialization or table rendering is additional work and was not timed by this benchmark.

## Correctness and release checks

- **215 workspace tests** and **2 private-input tests** passed.
- **4 Python unit tests**, including the new benchmark statistics checks, and **19 existing grader checks** passed.
- Canonical extraction comparisons match byte-for-byte for all **21 fixture cases**: 15 successful JSON responses and 6 matching error responses.
- Release validation passes **21 fixtures**, **526 independent XML facts**, **16 scripted workflows**, **13 stress scenarios**, and **174/174 corpus files**.
- Fresh-target installation, formatting and whitespace checks pass. Clippy was unavailable in the pinned local toolchain; no toolchain component or dependency was installed.
- The user's existing `heritage.md`, `workbook.json` and `report.html` retain their original hashes.

The tested executable is installed at `$HOME/.local/bin/hancell`, SHA-256 `eeeff4af9f3a97173c48ca42b5779bf5634a94dfe883411dbd848853d7f93571`. Its predecessor and raw evaluation files are retained under ignored `data/performance-followup/`. No new model-agent trial was run; this report evaluates parser, export and performance behavior.

## Reproduction

```bash
cargo test --workspace --locked
cargo test --workspace --locked -- --ignored
python3 -m unittest discover -s scripts -p 'test_*.py'
python3 scripts/test_evaluation_scoring.py
cargo build --release --locked

# Run sequentially, after build/test activity finishes.
python3 scripts/benchmark_throughput.py --binary target/release/untack \
  --baseline data/performance-followup/hancell.before \
  --output data/reproduce-performance/throughput

python3 scripts/validate_release.py --binary target/release/untack \
  --mode all --require-genuine --output data/reproduce-performance/release
```

Omit `--baseline` to measure only one executable. Genuine corpus inputs are private local files referenced by `data/corpus/manifest.jsonl`; the script verifies their original hashes. Local Rust builds use the existing `hancell-zig-cc` wrapper through `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER`. All performance numbers above use **1 MB = 1,000,000 bytes**.
