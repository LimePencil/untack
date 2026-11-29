# Reader comparison — 2026-10-16

Current work and remaining limitations: [2026-10-19 status](CURRENT_STATUS.md). This document retains its historical plan or measurement snapshot.

This is the saved-value reader baseline, measured before integration. The later [production export comparison](CALAMINE_INTEGRATION.md) measures complete Markdown output with metadata and validation.

Calamine is the strongest candidate for accelerating saved-value extraction. Across all 174 genuine HanCell workbooks, it took **1.30 seconds** in summed file medians versus **11.30 seconds** for our parser: **8.69× faster**. Its populated cell coordinates and normalized scalar values matched ours on every file: **500,914 cells**. This is agreement between readers, not independent proof that all workbook features are preserved.

Openpyxl read **28/174 files** without modification. The other 146 failed during stylesheet loading: 144 rejected unnamed `cellStyle` records, and two raised an index error while resolving named-style `xfId` references. Failed reads are excluded from speed averages. Original files and library implementations were not patched.

## Largest workbook

Input: `8ced3ab77562cb1c41ef6e0f0186fb81067536ded7ab9b83d07c4633e50519a4.cell`, 5,932,536 bytes (5.93 decimal MB), 29 sheets, 2,121,306 stored cells, 1,022 populated values.

| Reader | Median process time | Time per compressed MB | Median peak RSS |
| --- | ---: | ---: | ---: |
| Our parser | 3.863 s | 0.651 s/MB | 551.44 MiB |
| Calamine streaming | 0.324 s | 0.055 s/MB | 3.29 MiB |
| openpyxl read-only | 9.600 s | 1.618 s/MB | 44.64 MiB |

Calamine was **11.9× faster** than our parser on this file. Our parser was **2.5× faster** than openpyxl. These memory figures include each adapter's populated-value inventory; they are not library-only allocation measurements. Calamine's highest median peak RSS across the full corpus was 50.03 MiB on a different, densely populated file, so its largest-file RSS is not a general memory bound.

All three recovered the same populated coordinates. Calamine matched every normalized value. Openpyxl differed at sheet `8.학부모위원 당선자 확정 공고 및 통지`, D16: Excel serial 60 became Python's 1900-02-28 and converted back to serial 59. This is the unrepresentable Excel 1900 leap-day case, not a missing cell. The other 27 successfully read files matched all compared values.

## Corpus throughput

All 174 inputs total **40.03 MB compressed**. Our parser averaged **0.282 s/MB** and calamine **0.032 s/MB**, including fresh-process startup. Their in-process parse-and-inventory rates were 0.275 and 0.027 s/MB respectively. The rate divides the sum of per-file median times by the sum of input bytes; it is not a prediction for every 1 MB file.

The following comparison uses only the **same 28 files** readable by all three, totaling 25.40 MB. It avoids comparing openpyxl's successful subset against the entire corpus.

| Reader | Sum of file medians | Process time per MB | In-process time per MB |
| --- | ---: | ---: | ---: |
| Our parser | 5.574 s | 0.219 s/MB | 0.218 s/MB |
| Calamine streaming | 0.466 s | 0.018 s/MB | 0.017 s/MB |
| openpyxl read-only | 15.464 s | 0.609 s/MB | 0.464 s/MB |

Python startup and imports are included in process time but excluded from the inner timer. This distinction particularly affects small files.

## Scope and method

- Calamine 0.36.1, openpyxl 3.1.5, CPython 3.13.15. Rust uses the repository's pinned 1.99.0 toolchain and optimized release profile. Host: Intel Core i7-10700, Linux x86-64.
- One unmeasured warm-up with a value audit, then three measured fresh processes per input/reader. Sequential execution, rotating reader order, deterministic shuffled file order, filesystem caches not flushed. No build or test workload from this task ran concurrently with the corpus benchmark.
- **Our parser:** calls the actual production `extract_path` with default limits, then enumerates saved values. This retains the full workbook evidence model and performs package validation and metadata extraction.
- **Calamine:** calls `worksheet_cells_reader(...).next_cell()` for every sheet, visiting all returned cell records. This measures its sparse streaming API, not its dense range API or pandas.
- **Openpyxl:** `load_workbook(..., read_only=True, data_only=True, keep_links=False)`, followed by complete iteration of every worksheet. A binary file handle bypasses the `.cell` filename-extension check. `reset_dimensions()` prevents producer dimension hints from truncating iteration. This follows the documented [read-only mode and dimension handling](https://openpyxl.readthedocs.io/en/stable/optimized.html).
- All adapters build a temporary per-sheet inventory of populated scalar values and report small JSON summaries. Wall time includes startup, parsing, inventory work, serialization, teardown and process exit. Inner time includes parsing and inventory work, but excludes imports and final JSON serialization. Peak RSS comes from each child process's own Linux `VmHWM`.
- Every measured run's sheet inventory was checked against its warm-up. Untimed per-cell audits compare sheet names, coordinates, scalar kinds and values; numbers are normalized to f64, date/time objects to numeric serials, and whitespace-only strings are excluded. This does **not** test exact numeric lexical spelling, formula expressions, missing-versus-empty caches, comments, links, merged regions, drawing text, style interpretation or validation parity.
- No formulas are recalculated. No Markdown/HTML rendering is timed. Calamine and openpyxl adapters do less work than our full extraction pipeline, so these are saved-value reading baselines, not interchangeable whole-product benchmarks.

## Recommended next step

Prototype a calamine-backed saved-value path while retaining the metadata extraction needed for merged tables, drawing text, comments and hyperlinks. Measure that combined path and run the existing content/feature checks before replacing the production parser. The current results justify the prototype, but do not imply that all calamine speed or memory gains survive adding equivalent metadata and validation.

The large workbook has millions of stored records and only 1,022 populated values. Streaming without retaining those empty records is a plausible source of the memory improvement; this benchmark does not isolate individual costs. Openpyxl is a weaker default for this corpus given its measured speed and stylesheet failures.

## Reproduction and artifacts

```bash
uv venv data/reader-comparison/venv
uv pip install --python data/reader-comparison/venv/bin/python openpyxl==3.1.5
CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=$HOME/.local/bin/hancell-zig-cc \
  $HOME/.cargo/bin/cargo build --release --locked \
  -p untack-core --example compare_readers
python3 scripts/compare_readers.py --output data/reader-comparison/reproduce
```

The linker override is specific to this workspace; other hosts can use their normal Rust linker. The Python environment is isolated under ignored `data/`; production dependencies and installed CLI were unchanged.

[Machine-readable results](READER_COMPARISON_RESULTS.json) contain per-file timings, failures, comparison summaries, source/binary identities and audit hashes. Full raw results and per-cell value audits are under `data/reader-comparison/corpus/`. The earlier single-file pilot is retained separately and is not mixed into the reported corpus measurements.

Adapters: `crates/untack-core/examples/compare_readers.rs`, `scripts/openpyxl_reader_probe.py`. Runner: `scripts/compare_readers.py`. Validation for this benchmark consisted of the optimized example build, Python syntax checks, all 174 inputs with three measured repetitions per reader, inventory stability checks, full populated-value comparisons, formatting and whitespace checks. No production parser changes were made in this task.
