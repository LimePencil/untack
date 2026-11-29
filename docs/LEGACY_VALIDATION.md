# Legacy workbook validation

The current legacy reader was checked against four unchanged, publicly acquired original workbooks: two Cell8 `.cell` files and two BIFF8/Nexcel `.nxl` files. Exact binary and source identities, per-sheet counts, command results, exported artifact hashes, and oracle results are recorded in [LEGACY_VALIDATION_RESULTS.json](LEGACY_VALIDATION_RESULTS.json). The originals and generated exports remain under ignored `data/`.

The final replay used the frozen release CLI with SHA-256 `94178248db9765501b610d0fcd37b610069383c40c5c4a6b40e41f55f13a3487`. All four originals passed after the final 309-test workspace run, including all 16 independent adversarial cases. The JSON report pins the complete production-source snapshot and validator identity used for this replay.

| Original / SHA-256 prefix | Sheets | Stored cells | Populated values | Formulas | Merges |
| --- | ---: | ---: | ---: | ---: | ---: |
| ITQ sample, `16e1a8d7` | 5 | 538 | 360 | 28 | 8 |
| Suncheon form, `c0763e7e` | 3 | 571 | 115 | 56 | 32 |
| Gwangyang form, `7f5384be` | 3 | 571 | 109 | 56 | 32 |
| Experience table, `fd446c1a` | 2 | 3,177 | 3,013 | 1,586 | 0 |

## What was checked

The genuine-file runner exercises the actual CLI `extract`, `export`, and `view` commands. It retains canonical JSON and concise Markdown for every original, plus a complete HTML view of the populated region on every sheet: 13 HTML documents in total. Requested HTML ranges expand to contain intersecting merges. Every command returns exit status `2`, accurately reporting partial workbook extraction while producing usable output.

An independent CFB reader, `olefile`, reads each original Workbook stream. Every extracted cell's record ID, stream offset, exact hexadecimal bytes, and optional packed-cell byte slice must match that stream. Every formula's saved cache bytes and token bytes must also match. Reconstructed formulas preserve an empty original `formula.text`, retain unknown cache freshness, and carry a separate derived expression with the same cell's source reference when supported. Original-file hashes and sizes must match the frozen acquisition manifest.

The `.cell` values have public content checks independent of either binary decoder. The author's published HTML supplies 1,000 expected values; both corresponding workbook regions pass all 2,000 comparisons. Four explicit cell facts from the ITQ companion PDF also pass. The ratio column compares the saved number rounded to the author's two-decimal display; the other numeric columns compare exactly. These checks do not independently verify formula semantics or recalculate results.

Both `.nxl` originals are separately opened with `xlrd` in the research environment. All 224 nonblank coordinates and typed saved values match the production extraction, including formula caches. Sheet names, visibility, and merged ranges also match. Agreement establishes compatibility for these originals; it does not establish universal Nexcel compatibility.

Across the four originals, 4,857 cell records and 1,726 formula token/cache pairs match the source bytes. HTML checks preserve 549 saved strings and all 72 merges; the three Cell8 drawing titles occur in both HTML and Markdown. All 28 ITQ formulas and 1,586 experience-table formulas have reconstructed expressions. Each NXL reconstructs 4 of its 56 formulas; the other 52 retain their saved values and binary evidence.

## Authored regressions

[legacy_adversarial.rs](../crates/untack-core/tests/legacy_adversarial.rs) adds 16 independent public-path cases. They cover both coordinate layouts, signed zero, nonfinite numbers, packed-cell byte provenance, extended first-BOF framing, saved formula cache distinctions, missing and orphan STRING records, Unicode SST continuation, explicitly unsupported Cell8 continuation, duplicate cells, grid bounds, sheet offsets and overlapping substreams, truncation, external workbook reference honesty, metadata and record budgets, repeated format-code allocations, CFB shared sectors and cycles, encryption, unsupported versions, and zero processing time.

Parser and container unit tests add valid rich strings and merges, FAT/DIFAT and directory validation, and malformed drawing-text cases. The complete workspace run includes the 16 independent adversarial tests; exact final validation counts belong in the JSON results and overall implementation report.

## Reproduction

First build the CLI with the repository's normal Rust toolchain. The genuine runner requires the locally retained public originals and research-only `olefile` and `xlrd` packages. In this workspace the existing research environment supplies them:

```bash
cargo build --release -p untack-cli
data/legacy-research/public/venv/bin/python scripts/validate_legacy.py \
  --binary target/release/untack \
  --output data/legacy-review/release
cargo test -p untack-core --test legacy_adversarial
```

The runner checks its binary identity before and after the commands, writes exact stdout/stderr, validates every generated artifact, and fails on any mismatch. Public content expectations are reconstructed by [verify_legacy_public_content.py](../scripts/verify_legacy_public_content.py) from hash-pinned retained HTML/PDF evidence. No downloaded workbook is executed, recalculated, modified, or converted.

## Scope limits

The demonstrated inputs are CFB Workbook streams using Cell8 version `0x1001` or BIFF8 version `0x0600`. Raw V2010-prefixed files, other versions, encrypted workbooks, and complete native rendering remain unsupported. Cell8 SST CONTINUE records are explicitly rejected because their layout is unverified; formula STRING continuation is outside the verified decoder. Unsupported formula tokens retain original evidence and saved results. Drawing geometry, comments, hyperlinks, conditional formatting, external references, and unrecognized HanCell extensions remain partial or unverified. No licensed native HanCell open/save or rendering comparison was available.
