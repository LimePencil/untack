# Repeated hyperlink export text — 2026-10-21

Clean Markdown now emits an exact saved value or hyperlink detail once per
anchor. Previously, adding a comment could cause an already-visible URL to be
appended again. Multiple hyperlink records at one cell could also repeat their
labels and targets. Different destinations, multiline values and whitespace
differences remain distinct, in their original order. Canonical evidence keeps
all link records and ranges. Tracks
issue 84; the
[manifest](HYPERLINK_DEDUP_20261021.json) pins builds and measurements.

The exporter compares link fields against the saved value independently of
comments and retains a set of borrowed detail strings per anchor. This avoids
cloning the growing combined cell text for every link. The set does not span
different cells or sheets, and arbitrary repeated source text is not deduplicated.
Output and processing limits still apply.

## Original and authored checks

- A fresh census covers all 1,374 readable clear-original paths. It finds 525
  hyperlink records across 32 paths and one repeated-detail candidate. All 32
  hyperlink-bearing originals were exported with both releases; only that
  candidate changes.
- The original `external_image.xls` has two HLINK records anchored at D21,
  covering D21 and D21:F21. They share a display label but have different
  destinations. Independent xlrd 2.0.2 reading confirms both records after
  physical range bounds are checked. The new Markdown removes only the second
  label and retains the cell value and both URLs, saving 30 bytes and nine tokens
  in each measured encoding.
- Both cmark-gfm and markdown-it, followed by HTML5 parsing, retain the affected
  cell's attributes and expected text sequence; every other cell is unchanged.
  Eight deliberate text/destination corruptions are rejected. Exact Markdown
  comparison permits only the source-verified duplicate-label removal.
- Authored XML and OOXML reproduce a commented URL and repeated links. Three
  source-derived paragraph checks pass in both renderers, along with six exact
  output-budget checks. A 1,000-link input shrinks from 42,009 to 51 bytes while
  retaining its unique label, destination and tooltip. This is a stress case,
  not measured original-file prevalence.
- Rust tests additionally cover nonconsecutive records, separate anchors,
  different targets, whitespace differences, missing cells, multiline details,
  unchanged input models and output limits. The public gate passes 818 Rust
  tests, 24 Python tests, formatting, fixtures and documentation links; 17
  opt-in/private Rust tests remain ignored.
- All 1,381 readable canonical models in the 1,429-path comparison are identical,
  with zero changes/failures, two locked inputs and 46 rejected inputs. The
  established 576-export set remains byte-identical at 8,374,418 bytes. Seven
  encrypted original exports and receipts are also identical. These sets overlap;
  the changed original is outside the established 576-export set.

The reader does not decide which of two overlapping links is active, follow
their targets, or rewrite canonical records. Query bindings remain unchanged.

## Other experiment

Removing the generated newline after `<table>` preserves the tested parsed
tables and saves 415 bytes across 177 originals, but saves zero tokens in both
`cl100k_base` and `o200k_base`. That formatting change was not implemented.

## Performance and cleanup

The manifest records alternating process-level measurements for the authored
repeated-link case and largest original Markdown export. Timings include startup
and complete output to `/dev/null`, with GNU time peak RSS after warmups and no
other validation jobs running. These are machine-specific observations.

| Workload | Pairs | Before ms | After ms | Before KiB RSS | After KiB RSS |
| --- | --- | --- | --- | --- | --- |
| Authored 1,000 repeated links | 30 | 6.055 | 5.888 | 8578 | 8152 |
| Largest original Markdown export | 12 | 1245.694 | 1229.265 | 138868 | 138520 |

The small timing differences do not establish a general speedup. Removed 1,187
development-build files (880.1 MiB) after validation. Original inputs,
release/baseline executables and validation evidence are retained.
