# Snapshot memory — 2026-10-20

The largest workbook in the local corpus uses 39.5% less peak memory in this check.
It contains 2,121,306 stored cells.

| Measurement | Before | After |
| --- | ---: | ---: |
| Median peak RSS | 1,115,656 KiB | 675,176 KiB |
| Complete model differences across 1,266 readable paths | — | 0 |

Each binary ran in three different processes on the same host.
The `sheets` command built the complete canonical model.
All six inventory responses were identical.
These measurements do not give a memory limit for other workbooks.

## Change

`StoredCell.rich_text` now uses `Option<Box<RichText>>`.
Cells allocate a `RichText` structure only when rich-text evidence is present.
The previous type reserved space inside every cell, including plain numeric cells.
The JSON fields and values did not change.

Rust callers that construct this field must put each `RichText` value in a `Box`.
Field access through a reference continues to use automatic dereferencing.
Public import paths did not change.
Extraction limits still count the same stored evidence.

## Checks

The workspace tests passed.
The full-model check found identical responses for all 1,266 readable paths.
The two locked inputs and 46 excluded inputs kept their previous results.
The [result record](SNAPSHOT_MEMORY_20261020.json) gives the binary and input hashes.

An earlier test shared source-hash allocations.
That test did not reduce peak memory. The final code does not include that change.

Use `scripts/benchmark_memory.py` to repeat the RSS measurement.
Use `scripts/compare_full_models.py` to compare complete extracted models.
Local measurements are under `data/memory-gap-20261020/`.
