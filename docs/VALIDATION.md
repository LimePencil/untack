# Local release validation

Snapshot: **2026-10-15**. Production extraction and deterministic agent workflows pass the recorded local checks. The release-profile scan reads **all 174 retained genuine workbooks**, matching independently audited cell and sheet counts, with **zero parser failures, resource-limit failures, or external timeouts**. All 174 return `partial` because unsupported package features remain visible in coverage; this does not mean supported cells were dropped.

The compact snapshot is [VALIDATION_RESULTS.json](VALIDATION_RESULTS.json). Reproduction uses [validate_release.py](../scripts/validate_release.py). Full per-command measurements, corpus outcomes, and temporary research files remain under ignored `data/`; original genuine binaries are not distributed.

## What was checked

- The required workspace gate passed **105 tests**. Two tests needing private originals were ignored by that general run and independently passed against the retained originals. `cargo fmt --all --check` passed. These final gates were run by the coordinating process after production code froze; the validation script does not invent another run.
- [The independent fixture checker](../scripts/check_fixtures.py) checked **526 original XML facts** across **14 authored synthetic fixtures and seven retained genuine fixtures**. Its oracle is authored input/manual package inspection, not output from the Rust reader or another spreadsheet parser.
- The final production pass checked **791 parser/provenance facts**, **38 library/CLI parity assertions**, **14 independent date/format/arithmetic interpretations**, and the recorded transport/workflow/stress checks. The count is assertions, including repeated checks, rather than a count of unique workbook facts.
- **13 scripted MVP workflows** and **three additional table comparison workflows** passed. Cell/range sources preserve original hashes and sheet identities, and requested cells resolve against actual stored records. There were **4,140 citation assertions**, including repeated source checks. The scripts use declared reference coordinates and labels; they are deterministic tool exercises, not blind model-agent evaluations.
- Pagination recovered every item in order under a **4,096-byte stdout budget**, including the newline. Changed input/request continuations failed explicitly. Unicode windows recovered all **6,000 scalars / 20,000 UTF-8 bytes** of the authored Korean/emoji cell. Nonzero recovery offsets required the original hash. Hidden rows/sheets obeyed the requested policy.
- Lowered input, expanded-byte, entry, XML-node, cell, shared-string, text, and elapsed budgets failed explicitly. Damaged/missing/duplicate/unsafe inputs and a non-OOXML marker failed without canonical stdout. Unsupported errors/formula attributes retained inspectable evidence and diagnostics.

Named `cellStyles` declarations, actual records, and unnamed-style counts are independently checked in original XML. The public schema exports selected direct `cellXfs` and base `cellStyleXfs` records, not named-style definitions or their original declared counts. Those references do not claim fully resolved style inheritance. The production check therefore verifies ingestion compatibility and the exact count-mismatch diagnostic, rather than claiming those omitted definitions are exported. Differential format IDs/codes, global formats, chosen style indices, typed empty string caches, and missing/present-empty numeric cache distinctions are checked against production output.

Date conversion, leading-zero formatting, duration conversion, and aggregation in scripted questions are performed separately over retrieved evidence. The extractor preserves serials, date system, original formats, formulas, and saved results. The scripted calculations do not imply recalculation or fresh formula caches.

## Genuine corpus and memory behavior

The full release scan checks the SHA-256 of every original before extraction and compares extracted sheet/cell counts to the retained independent XML inventory. It reads **4,252,735 stored cell records** in total. Across 174 fresh processes, recorded elapsed processing totaled **23.06 seconds**. Every file exposed unsupported-feature diagnostics; all supported records matched the independent counts.

The largest file, SHA-256 `8ced3ab77562cb1c41ef6e0f0186fb81067536ded7ab9b83d07c4633e50519a4`, contains **2,121,306 cell records**. It completed in **9.66 seconds** under default release budgets, with **1,305,080 KiB peak RSS (about 1.24 GiB)**. An earlier debug-profile review reached the configured 30-second processing limit on this file and returned an explicit resource-limit error. The optimized release result does not establish that every host will fit the time budget.

Sparse parsing avoids allocating worksheet rectangles, including the 17,179,869,184-position controlled range. It still retains the actual cell model. This release is therefore **not a low-memory streaming query engine**: a workbook containing millions of actual records can consume substantial memory even when a bounded `inspect` or `read` response is small. Counted work limits are not hard RSS limits.

Measurements use Linux `wait4` per child process and caller-observed monotonic elapsed time. Commands are polled at 10 ms intervals, so very short measurements include that granularity and process startup. Child peak RSS includes process lifetime, including possible inherited Python memory before `exec`; small-file RSS is not isolated native-reader memory. The temporary Rust probe links Cargo-reported release library artifacts, extracts with default limits, counts all records, and serializes only selected evidence/metadata or a small summary. The corpus pass does not serialize the entire multi-million-cell workbook.

`parser_failure`, `external_timeout`, and `resource_limit` are distinct outcomes. Unexpected parser failures or external watchdog timeouts fail validation. Explicit reader resource-limit outcomes are reported separately and are not silently treated as parser correctness failures. A corpus report says `completed` only after all expected inputs have terminal outcomes.

## Table comparison

This validator's separately measured command sequence compares `inspect` → `find` → `read` with `tables` → `read-table` over the same original range for three authored table tasks. Its baseline used three calls and **51,843–60,170 response bytes** per task; its intervention used two calls and **27,058 bytes**. These numbers describe this script's request options and are separate from [the official table benchmark](TABLE_EVALUATION_RESULTS.json). Original stored cells, hidden records, subtotal/grand-total rows, notes, and source references were retained. Ambiguous regions and conflicting unit labels remained identified as inferences.

These results establish deterministic evidence retention and measured response size for one synthetic table fixture. They do not measure model-agent answer quality or general table-inference accuracy on genuine forms. Blind model-agent evaluation is a separate protocol and result artifact; this script reports that it did not run it.

## Artifact binding and installation

The validator asks Cargo for JSON build-artifact messages and links the exact reported `untack-core` and serde_json libraries. It verifies that the supplied CLI has the build artifact's hash, records source/rlib/probe/CLI/script fingerprints, rejects a source change during the build, and detects source/binary changes during validation. This prevents a new source tree from being labeled as evidence for an old executable.

The retained evaluation executable is the actual Cargo-installed tool at `data/release-validation-installed-final/bin/hancell`, SHA-256 **`812fbc05a21fd7580af24446fc2c3ad396d42830d8f0a6b10d306102f7ca1ef2`**. It is byte-identical to the validated release binary. Installation checks run `--version` and read the authored saved result with its original citation. A separate installation uses a fresh temporary target and cached registry packages in offline mode; the target is removed after verification, while the actual installed artifact and hash are retained. The fresh-target installation has a separate executable fingerprint, `d42d897eba30cb71b197da0875b983dba4715997c3e07b46608367c94ae51f86`; 27 comparisons against the frozen installed tool produced identical exit codes, stdout, and stderr across all 21 fixture extractions and six query/table operations, including a large genuine shared-formula range. The local linker embeds target-specific temporary directories in ELF RUNPATH, so different build targets need not produce byte-identical executables. This verifies a clean build target and installation layout, not a network-empty machine or another operating system.

## Reproduction

Install the pinned Rust toolchain and a platform C linker. There is no CI configuration.

```bash
cargo fmt --all --check
cargo test --workspace --locked
cargo build --release --workspace --locked
python3 scripts/validate_release.py --binary target/release/untack \
  --require-genuine --mode fixtures --output data/release-validation-release-final
python3 scripts/validate_release.py --binary target/release/untack \
  --mode corpus --output data/release-validation-corpus
python3 scripts/validate_release.py --binary target/release/untack \
  --mode install --output data/release-validation-install-final-proof
```

`--mode all --tests --require-genuine` runs all phases together; `--summary PATH` writes that invocation's compact result. Separate phase outputs do not silently reuse a prior report. Missing private genuine inputs are reported as unrun unless `--require-genuine` is supplied. The corpus phase requires the retained `data/corpus/manifest.jsonl` and originals.

The snapshot combines completed, fingerprint-matched local phases. To review the original measurements in this workspace, use `data/release-validation-final/{results,corpus,commands}.json` for the final coherent run and `data/release-validation-final/installed-parity.json` for the additional installation comparison. Each command's raw timing/RSS row is retained; success is not inferred from an exception-catching process's zero exit code.
