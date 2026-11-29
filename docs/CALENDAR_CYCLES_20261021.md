# Gregorian cycle date rendering — 2026-10-21

Date presentation now computes the calendar year using Gregorian cycles instead
of subtracting one year at a time from year 1. Complete export of 100,000 authored
modern-date cells is about 29% faster in this run; the corresponding late-year
workload is about 66% faster. All 717 checked original Markdown exports remain
byte-identical. The [result manifest](CALENDAR_CYCLES_20261021.json) pins the
implementation, release identities, verification artifacts and measurements.

## Change and behavior

The previous conversion performed roughly 2,000 iterations for each modern date
and up to 9,999 for a supported late date. The new helper decomposes the zero-based
day count into 400-year, century, four-year and single-year groups. The terminal
century and year counts are capped at three so the last leap day stays within
its enclosing cycle. Month selection remains a bounded twelve-month scan.
No date cache or additional per-workbook allocation is introduced.

The existing serial validation, 1900/1904 epochs, fictitious 1900 leap-day marker,
rounding, date/time formatting, raw fallback and source evidence remain unchanged.
The shared helper serves clean Markdown and evidence-bearing table presentation.
This does not recognize additional format codes, recalculate formulas or alter
canonical fields, resource accounting or cursor bindings.

## Verification

A public regression enumerates every day of years 1 through 9999 using sequential
Gregorian year lengths, independently of the inverse cycle arithmetic. All
3,652,059 year/day pairs match. Existing tests continue to cover both spreadsheet
epochs, the fictitious leap day, invalid/out-of-range values, custom formats,
fractional seconds, rollover and exact evidence budgets.

Separate authored OOXML inputs contain 4,032 rows / 12,096 numeric cells across
the 1900 and 1904 epochs. Python's `datetime` supplies independent calendar dates;
explicit spreadsheet-specific checks cover serial 60 and rounding boundaries.
Both Markdown parsers recover the expected date, datetime and raw-value columns.
Eight negative controls detect changed dates or dropped rows. Both complete
canonical models are byte-identical between releases.

Eight pairs of Markdown/HTML table responses cover evidence and saved-value
formula views. All responses are identical. Eight CLI budget checks verify exact
limit success, unchanged failure diagnostics one byte below the limit and atomic
preservation of an existing destination. The two benchmark workbooks receive a
separate source-XML/Python-datetime comparison of all 200,000 saved numeric dates,
with identical before/after output bytes.

| Original-file check | Result |
| --- | --- |
| Complete canonical comparison | 1,522 readable models identical across 1,572 paths; zero changes or failures |
| Remaining inputs | Three locked; 47 expected rejections |
| Retained clear Markdown | All 717 byte-identical, totaling 9,581,071 bytes |
| Encrypted exports | All seven Markdown outputs, exit statuses and receipts identical |
| Context-token change | Zero for every identical output |

The full comparison includes the newly acquired teaching examples. Equal models
may retain partial-coverage diagnostics; these checks do not establish universal
format support. Export sets overlap and their counts should not be added.

## Performance

Measurements alternate the two release binaries after warmup, include process
startup, extraction and complete export, and run before the verification jobs.

| Workload | Pairs | Median before / after | Peak RSS median before / after |
| --- | ---: | ---: | ---: |
| 100,000 authored modern dates | 12 | 963.896 / 686.776 ms | 117,998 / 117,342 KiB |
| 100,000 authored late-year dates | 12 | 2,055.372 / 698.380 ms | 117,952 / 117,378 KiB |
| Original with 1,252 numeric date-format cells | 20 | 398.201 / 387.258 ms | 61,696 / 61,208 KiB |
| Largest retained Markdown export | 12 | 1,530.348 / 1,551.913 ms | 139,036 / 138,468 KiB |

The original numeric-date workload is about 2.7% faster; the largest export is
about 1.4% slower in this run. Source XML inspection shows that the largest
export's date-looking labels are stored as strings, so it is a control rather
than a workload for this numeric conversion. Authored speedups must not be
presented as a general corpus-wide improvement. The benefit is reduced processing
time for numeric date presentation, not shorter agent context.

## Reproduction and limits

The public runner passes 828 Rust tests and 26 Python tests, with 17 private Rust
tests ignored, plus formatting, fixture and documentation-link checks. Private
checks remain separate. Development-cache cleanup removes 1,186 files / 843.0 MiB;
originals and retained release binaries remain. Artifacts and scripts are under
`data/calendar-cycles-20261021/`, including `make_sources.py`, `verify_authored.py`,
`verify_workloads.py`, `verify_exports.py`, `verify_encrypted_exports.py`,
`census_dates.py` and `benchmark.py`. The full-model runner uses the manifest under
`data/education-native-20261021/`. The unchanged 717-export baseline remains there.

Issue #102 tracks this change.
Original workbooks are not redistributed. Existing native-format gaps remain open.
