# Saved-value export reader — 2026-10-21

Clean Markdown export no longer reconstructs OOXML shared expressions that it
does not display. This fixes a retained-text budget regression introduced with
shared-formula support. A reproduced 311-byte export failed at a 30,000-byte
decoded-text limit because invisible derived expressions consumed that limit;
it now succeeds with its previous exact bytes. Canonical extraction still
reconstructs the expressions and fails that deliberately small budget.
Tracks issue 80;
the [result manifest](SAVED_VALUES_READER_20261021.json) pins the binaries,
implementation, harnesses and measurements.

## Reader boundary

The new `content::extract_saved_values_path/bytes` entry points explicitly select
this projection. Existing `content::extract_path/bytes` and canonical extraction
retain shared reconstruction. CLI `export` uses the new entry points, including
the corresponding `password` APIs for encrypted inputs. In-memory decryption,
original encrypted-file hashes and citations retain their existing handling.

Original formula records, caches and metadata validation remain. Missing-master
diagnostics and malformed-input/resource checks still apply. Translation-only
diagnostics are outside this saved-value projection; use canonical extraction
to assess expression reconstruction. OOXML backend names identify the mode with
`-saved-values`. The existing compact reader can still omit safe blank records.
Legacy readers, evidence queries, HTML `view`, serialized fields and cursor
bindings retain their behavior. No formula is evaluated.

## Verification

- Public checks pass: 814 Rust tests, 24 Python tests, formatting, fixture
  reproduction and documentation links. Seventeen opt-in/private Rust tests
  remain ignored.
- Authored CLI coverage checks the 30 KB regression for clear and encrypted
  workbooks, comparing complete Markdown against canonical saved-value output.
  It also checks that canonical extraction still rejects the same budget.
- Library checks retain original formula records/caches and metadata diagnostics,
  enforce input/cell/time limits, and keep existing content APIs reconstructing
  expressions. Saved-value parity also covers raw number spelling, missing and
  empty caches, errors, dates, merges, text, comments and drawings.
- Agile and Standard encryption tests verify original encrypted source identity,
  recursively check citation hashes, compare saved Markdown, and reject wrong
  passwords through the new API.
- All 1,381 readable canonical models in the 1,429-path corpus comparison are
  byte-identical, with zero changes/failures. Two inputs remain locked and 46
  remain rejected. This does not establish full support for partial models.
- All 576 previously measured original exports are byte-identical: 8,374,418
  bytes and zero token delta. A separate comparison covers all 67 paths that
  gained shared expressions in the preceding batch (66 distinct originals),
  retaining exact Markdown and exit statuses. Those paths are outside the
  576-file set. Seven password-protected originals also retain exact Markdown,
  exit status and file receipts; this set overlaps the shared-formula check.

## Performance and cleanup

Alternating process-level medians include startup and complete output to
`/dev/null`, with GNU time peak RSS. Runs followed warmups and had no other
validation jobs running. Measurements are observations from this machine.

| Workload | Pairs | Before ms | After ms | Before KiB RSS | After KiB RSS |
| --- | --- | --- | --- | --- | --- |
| Markdown, 13,113 shared followers | 30 | 110.774 | 97.602 | 37596 | 28148 |
| Largest Markdown export | 12 | 1231.128 | 1270.750 | 138874 | 138462 |

The shared-formula workload is about 12% faster with 25% lower peak RSS. The
largest export measured about 3% slower; no general export speedup is claimed.
Canonical extraction deliberately retains the cost of reconstructed evidence.

Removed 1,673 development-build files (928.4 MiB) after validation.
Release/baseline binaries, original inputs
and verification evidence are retained. Native formula origins and other legacy
coverage gaps remain separate work.
