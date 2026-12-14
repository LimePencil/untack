# Untack maintenance scripts

Run scripts from the repository root. Public checks use Python's standard
library and the pinned Rust toolchain. Research comparisons may need
[requirements-research.txt](requirements-research.txt), retained original files,
or historical executable baselines. Scripts that default to a built Untack CLI
look for `target/debug/untack` or `target/release/untack` according to the
script. Use `--binary` to select a different build. See
[development setup](../docs/DEVELOPMENT.md).

| Task | Entry points | Inputs and scope |
| --- | --- | --- |
| Routine validation | `check_project.py` | Formatting, workspace tests, Python tests, fixture regeneration/oracles and maintained documentation links. `--private` explicitly adds local corpus checks. |
| Documentation links | `check_docs.py` | Checks local file targets in maintained guides; ignores external URLs, heading fragments and optional private evidence links. Historical reports are excluded. |
| Authored fixtures | `generate_fixtures.py`, `generate_followup_fixtures.py`, `check_fixtures.py` | Use `--check` on generators to verify committed bytes without rewriting fixtures. |
| Original acquisition | `acquire_fixtures.py` | `--check` validates local availability/hashes; `--fetch ID` explicitly downloads a pinned original. |
| Release archives | `package_release.py`, `stage_release.py` | Package one build, or validate all five downloaded artifacts and stage the archives with `SHA256SUMS`. See the [release procedure](../docs/DEVELOPMENT.md#prepare-release-archives). |
| Release validation | `validate_release.py` | Fixture facts, CLI workflows, resource stress, original corpus and installation modes. Consult `--help` for mode/input requirements. |
| Full-model comparison | `compare_full_models.py` | Compare complete extraction responses from two binaries. Check source hashes and exit status. Keep changed responses for review. |
| Native source proof | `verify_native_sources.py` | Checks native comment text/run framing against original bytes; historical FONT associations are no longer projected. |
| Independent saved-value checks | `verify_saved_originals.py` | Check saved BIFF8 values with xlrd. Compare formula cache and token bytes with original records. |
| Legacy validation | `validate_legacy.py`, `evaluate_legacy_corpus.py` | Check original values, tokens, and caches. The corpus evaluator uses the independent decoder in `legacy_record_oracle.py`. |
| Rare legacy candidates | `inventory_legacy_witnesses.py` | Bounded physical-record inventory for native table formula flags/filter criteria and repeat source formulas. Hash-pinned manifests or explicit local paths; candidates require review. |
| Feature audits | `audit_*.py`, `verify_*.py` | Targeted rule, codepage, extension, content and source-evidence checks. Inputs differ by audit; these are not interchangeable full-release gates. |
| Retrieval evaluation | `evaluate_retrieval.py` | Compare passage text with and without sheet names in a lexical index. Verify the expected source cells with Untack. See the [retrieval evaluation](../docs/RETRIEVAL.md). |
| Table evaluation | `measure_table_tasks.py`, `measure_genuine_tables.py`, `measure_table_holdout.py`, `verify_table_usability.py` | Fixed labeled tasks and boundaries. Adapted examples are regression evidence, not untouched holdouts. |
| Performance | `benchmark_*.py` | Throughput, export, session and memory comparisons. Use `benchmark_paged_session.py` to compare full session continuation chains from two builds. |
| Agent evaluation | `prepare_evaluation.py`, `prepare_current_evaluation.py`, `eval_command.py`, `score_evaluation.py` | Freeze tasks, log commands and score submissions. Preparation does not run an agent. |
| Harness tests | `test_*.py` | Run by the public check entry point. Some grader checks are standalone rather than unittest-discovered. |

Keep new local results under ignored `data/` with explicit executable/input
identities. Do not overwrite historical result manifests to report a new run.
Versioned schemas in new research reports use the `untack.` prefix. Archived
reports retain their recorded schema tags.
The [documentation index](../docs/README.md) links the evidence reports that
explain each research batch's prerequisites and interpretation.

### Benchmark session pages

Build both Untack revisions in release mode on the same machine. Save the
first [session request](../docs/CLI.md#reusing-an-immutable-workbook-snapshot)
in a JSON file. The benchmark follows each continuation and requires identical
response bytes and process exit codes from both binaries.

```bash
mkdir -p data/paging
printf '%s\n' '{"operation":"chunks","page_size":3,"chunk_bytes":512}' > data/paging/request.json
python3 scripts/benchmark_paged_session.py --baseline /path/to/baseline/untack \
  --candidate /path/to/candidate/untack --input fixtures/synthetic/settlement.cell \
  --request data/paging/request.json > data/paging/paired.json
```

For `chunks` and `sheets`, put `page_size` at the top level. For `charts`,
`find`, `formula-caches`, `inspect`, `links`, and `read`, put it in `options`.
Both binaries must support the requested operation and its paging options.
The benchmark enables chart extraction for `charts` requests.
The benchmark verifies complete item pagination and contiguous page indexes
when the response reports them. Text, array, and object windows retain the
offsets and limits in the original request.
Select an input that produces enough pages to exercise the behavior under test.
The Linux benchmark uses GNU time for process CPU and peak RSS. It warms up
both builds, alternates run order, and records every sample plus the median.

For larger reproducible cases, generate local workbooks and first requests.
Set `BASE` and `NEW` to the two release executables.

```bash
python3 scripts/generate_paging_inputs.py --output data/paging
for request in context plain read wide; do
  input=dense
  if [ "$request" = wide ]; then input=wide; fi
  python3 scripts/benchmark_paged_session.py --baseline "$BASE" --candidate "$NEW" \
    --input "data/paging/$input.xlsx" --request "data/paging/$request.json" \
    --repetitions 3 > "data/paging/$request-results.json"
done
```

The dense sheet has 5,000 data rows and 16 columns. Compare contextual and
plain chunks, then read one column in ten-cell pages. The wide search matches
all 24,000 cells with a zero context radius. To exercise one-shot rendering
of 16,000 vertical merges, use the generated output limit for both builds.
Both commands should exit successfully and produce identical, nonempty JSON
Lines output. Increase the chunk size to 512 to test fewer records.

```bash
"$NEW" chunks data/paging/groups.xlsx --with-context --chunk-bytes 32 \
  --limits data/paging/limits.json --max-output-bytes 64000000 > data/paging/new.jsonl &&
"$BASE" chunks data/paging/groups.xlsx --with-context --chunk-bytes 32 \
  --limits data/paging/limits.json --max-output-bytes 64000000 > data/paging/base.jsonl &&
test -s data/paging/base.jsonl &&
cmp data/paging/base.jsonl data/paging/new.jsonl
```

### Validate a packaged release

Extract a native archive that matches the current checkout's Cargo build
target. Pass its CLI path and Cargo profile to the validator.

```bash
python3 scripts/validate_release.py --mode fixtures --profile release \
  --binary data/extracted-release/untack --output data/release-validation
```

Fixture and corpus modes compare the supplied executable's SHA-256 with the
current checkout's Cargo build before using the executable and library probe.
When `--profile` is omitted, the validator selects the `release` profile for a
binary in a directory named `release` and the `dev` profile otherwise.

### Rare legacy candidate inventory

With the research dependencies installed, run:

```bash
data/research-venv/bin/python scripts/inventory_legacy_witnesses.py \
  --manifest data/originals-manifest.json > data/witness-inventory.jsonl
```

The manifest must contain a nonempty `files` array of `path` and lowercase
`sha256` fields. Relative manifest paths resolve from the repository root.
Alternatively, pass local file paths directly; their input hashes are reported
without claiming acquisition provenance. CFB input requires `olefile`; raw BIFF
input uses only the standard library. No SDK, application, formula or macro is
executed. Files are read once into bounded snapshots and never rewritten.

The JSONL report has one line per input and a final `summary` line.
`unique_scanned_sources` counts distinct file hashes from successful scans.
`unique_source_counts` sums the record, substream, and candidate counts for
those files. `unique_scanned_streams` and `unique_stream_counts` use the
workbook stream hash for those totals. Files with different outer hashes
contribute once to the stream totals when their workbook stream bytes match.
For raw BIFF inputs, the file bytes are the stream bytes.
Input statuses distinguish `scanned`, `locked`, `unsupported` and
`error`. Exit status 1 means an error; status 0 can still include locked or
unsupported inputs. Neither those exclusions nor malformed data prove absence.
An output-limit failure emits no final summary; do not treat a partial JSONL
file as a completed run. Missing counter keys mean zero for the specified scan
scope, not universal feature absence.

The default limits are 64 MiB each for input, selected stream and total output,
one million records per file, 64 nested substreams, 128 samples per file,
4,096 files and a 4 MiB manifest. `--help` lists overrides. Sample truncation is
explicit and does not truncate counters. Record/input/stream/depth exhaustion
discards that file's partial observations and reports an error. CFB library
recursion failures also report a per-file error and allow the batch to continue.
Only stream objects qualify as `Workbook` / `Book` candidates; same-named
storages are ignored.

The scan uses physical BOF/EOF scopes. Native table IDs are `B005` definition,
`B00B` column, `B00D` finalizer and worksheet `B00A` reference.
A column's nonzero flag after its six strings is a formula **candidate**, not
a validated expression. Native `B008`/`B009` records are filter candidates with
their scope retained; they do not establish table association or matching rows.

Repeat candidates join a native repetition's first row to a physical FORMULA
record in the same worksheet. The report distinguishes whether its example
formula precedes the repeat. It does not expand destination rows, follow chains
of repeated intervals, resolve overwrites or establish shared/array membership.
Font/style/chart candidate decoding and its obsolete model-change oracles were
removed for agent-context scope. The remaining rule audits compare data validation.
Historical results and reports are unchanged.



### Nested original acquisition

`acquire_fixtures.py` also accepts `archive_chain`, an ordered list of
`{"sha256": "...", "member": "..."}` selections, with at most four layers.
Each layer is hash-checked before selection; each selected member is limited to
64 MiB and the download to 256 MiB. The final original hash remains mandatory.
A nonempty chain cannot be combined with the older `archive_sha256` selector.
`download_referer` optionally visits an explicit public source page before the
download, retaining anonymous cookies only within that acquisition.
[The teaching-example catalog](../fixtures/education_2014.json) exercises both
options. `--check` remains local-only and `--fetch ID` remains explicit.
