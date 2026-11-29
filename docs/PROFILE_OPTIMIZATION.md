# Profile-guided parser optimization — 2026-10-16

Full parsing now takes **0.257 seconds per decimal MB of compressed input**, versus **0.430 seconds/MB** for the preceding executable in the same benchmark. Across 174 genuine HanCell workbooks, the sum of file medians fell from **17.21 to 10.28 seconds**: **40.3% less time**, or **1.67× throughput**. Excluding the largest workbook still gives a **33.0% reduction**.

These measurements supersede the throughput figures in the historical [performance follow-up](PERFORMANCE_FOLLOWUP.md). [Machine-readable results](PROFILE_OPTIMIZATION_RESULTS.json) preserve individual timings, source/binary identities, CPU samples and validation evidence.

## What the profile found

The profiled input contains 2,121,306 stored cells: 5.93 MB compressed and 49.15 MB expanded. Linux `perf` sampled user CPU at 199 Hz on an optimized build with debug symbols. The baseline recorded 1,160 samples, with no lost samples. Notable self costs were:

| Symbol or group | Baseline sample share |
| --- | ---: |
| libc, including allocation/free and memory operations | 32.76% |
| XML parser body (`parse_xml_impl`) | 7.33% |
| B-tree functions combined | 9.91% |
| Formula metadata validation | 3.28% |
| XML attribute iterator | 2.76% |
| XML attribute duplicate-name checks | 2.16% |
| ZIP inflate functions combined | 1.47% |

These are self samples, not inclusive phase timings. libc samples cannot be assigned to particular callers with this capture. This host's `perf` lacks libelf/libdw support; executable file offsets were mapped through ELF LOAD segments and resolved against `nm` symbols. No inclusive flame graph is claimed.

Inspection found that worksheets were parsed into streamed rows for extraction, then decompressed and parsed again during package feature inventory. The first pass already retained the raw names, namespaces and feature flags needed by that inventory. This redundant pass amplified XML work and short-lived allocations.

## Changes

- Inventory each extracted worksheet from its first parsed document, after extracted features are marked. Track those exact part paths so the package inventory skips only their duplicate parse. Other XML parts, including unlinked worksheets, still receive validation and inventory.
- Look up XML names and namespace URIs before cloning them into inventory sets. Previously every occurrence allocated copies even when the name was already present.
- Keep expanded-name duplicate detection for qualified attributes. Ordinary unqualified attributes rely on the existing quick-xml lexical duplicate check, avoiding an additional allocated tree per cell. Aliased namespace-prefix duplicates still fail.
- Use an iterator for singleton-child lookup instead of allocating a vector. Duplicate children still fail.
- Avoid repeatedly allocating feature names and part paths already present in coverage maps.

ZIP integrity checks, processing-time checks, resource limits, sparse cell storage and canonical output contracts are retained. No dependency or toolchain change was needed.

## Lessons from other projects

**AnyDoc** interns namespace URIs using shared strings and exposes iterator-based child searches. Its XLSX reader also caches resolved number formats. The applicable lesson here was to avoid allocating repeated identities and temporary lookup collections. This change applies that lesson to inventory keys, coverage tracking and singleton lookup; it does not change the public XML names to shared-pointer types. [XML source](https://github.com/firecrawl/anydoc/blob/261fc257d17c3eab0f673be31c408fd9fdc2171a/src/package/xml.rs), [spreadsheet source](https://github.com/firecrawl/anydoc/blob/261fc257d17c3eab0f673be31c408fd9fdc2171a/src/formats/sheet/xlsx.rs).

**Calamine** reads cells through XML events, reuses scratch buffers and can return borrowed shared-string values. This supports reducing intermediate work in the hot path. This project already streams rows; reusing their retained inventory removes an entire redundant traversal without replacing its evidence model. A direct cell-event reader or borrowed string model would be a larger follow-up requiring separate compatibility and lifetime work. [Pinned cell reader](https://github.com/tafia/calamine/blob/0af05f4f6030351e3b8a999ea0810c8618368776/src/xlsx/cells_reader.rs).

**quick-xml** provides borrowed events for in-memory input, which this parser already uses. Switching to reusable read buffers would therefore not remove an existing input-event allocation here. The avoidable allocations were in our own XML nodes, inventories and lookup helpers. [Reader documentation](https://docs.rs/quick-xml/latest/quick_xml/reader/struct.Reader.html).

These projects were inspected as design references, not benchmarked as interchangeable replacements. No upstream source code was copied.

## Measurements

The benchmark used an Intel Core i7-10700 at 2.90 GHz on Linux x86-64. Each binary ran one warm-up and three measured fresh processes per input, sequentially with alternating binary order. No build or test workload from this task ran concurrently. Filesystem caches were not flushed. The command was `sheets`, which performs complete extraction and emits a small inventory; full JSON serialization and table rendering are additional work.

The 174 inputs total 40.03 MB compressed and 153.40 MB expanded. Every inventory matched across binaries and repetitions. All files retained their existing partial-extraction status for unsupported features.

| Input size | Files | Before, seconds/MB | After, seconds/MB |
| --- | ---: | ---: | ---: |
| Under 0.1 MB | 138 | 0.494 | 0.395 |
| 0.1–1 MB | 24 | 0.364 | 0.238 |
| At least 1 MB | 12 | 0.444 | 0.247 |
| All files | 174 | **0.430** | **0.257** |

The aggregate divides the sum of per-file median times by total input MB. The new median individual-file ratio is 0.415 seconds/MB; its 10th–90th percentile interval is 0.036–0.585 seconds/MB. The aggregate rate per expanded MB is 0.067 seconds. These are measurements of `.cell` workbooks, not predictions for arbitrary document formats. Stored cell counts, compression, embedded assets and startup overhead matter more than compressed size alone.

The largest workbook took **3.54 seconds**, versus **7.16 seconds** before: **50.5% less time** in the full-corpus run. Its current samples were 3.60, 3.52 and 3.54 seconds; baseline samples were 7.16, 7.83 and 6.62 seconds. That corresponds to 0.597 seconds per compressed MB after optimization. Variation is preserved in the results rather than removed.

Separate staged experiments help identify which changes matter: removing the second parse reduced the largest-file median from 6.07 to 3.89 seconds; the allocation changes then reduced it from 3.96 to 3.56 seconds in another paired run. Those experiments used separate runs and should not be added together or substituted for the full-corpus comparison.

The final profile recorded 663 samples with no losses. The XML parser body fell from 85 to 37 samples, libc from 380 to 202, and B-tree functions from 115 to 24. Remaining work includes XML node construction/destruction, attribute processing, cell/style handling and formula validation. Sampling shares are diagnostic, not precise estimates of the benefit of further changes.

## Validation and reproduction

The workspace's 217 tests and both private-input tests pass, as do four Python unit tests and 19 grader checks. Complete extraction responses/errors match byte-for-byte across all 21 fixture cases. New regressions cover feature evidence in streamed/discarded branches and validation of unlinked worksheets; existing tests cover duplicate attributes, normalized namespace aliases and resource limits.

Release validation passes 21 fixtures, 526 independent XML facts, 16 scripted workflows, 13 stress scenarios and all 174 corpus files. Fresh-target installation, formatting and whitespace checks pass. The tested executable is installed at `$HOME/.local/bin/hancell`, SHA-256 `f4b30024163d9d6ff671d496f7aa1ec11575b96cbd98696f0bd34856263047da`. The user's existing `heritage.md`, `workbook.json` and `report.html` retain their original hashes.

```bash
cargo test --workspace --locked
cargo test --workspace --locked -- --ignored
cargo build --release --locked
python3 scripts/benchmark_throughput.py --binary target/release/untack \
  --baseline data/profile-optimization/hancell.before \
  --output data/reproduce-profile/throughput
python3 scripts/validate_release.py --binary target/release/untack \
  --mode all --require-genuine --output data/reproduce-profile/release
```

Omit `--baseline` if the earlier local executable is unavailable. Run benchmarks after builds and tests finish. Local builds use the existing `hancell-zig-cc` linker wrapper through `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER`. One MB means 1,000,000 bytes.

For CPU profiling, build in a separate target directory with `CARGO_PROFILE_RELEASE_DEBUG=1` and `CARGO_PROFILE_RELEASE_STRIP=false`, preserve the executable, then run `perf record -e cpu-clock:u -F 199 -- <binary> sheets <input>`. Use `perf report --stdio --no-children` for self costs. The local captures, offset-resolution script and staged experiment results are retained under ignored `data/profile-optimization/`.
