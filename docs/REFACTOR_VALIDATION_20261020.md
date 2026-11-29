# Structure and documentation refactor — 2026-10-20

The work on `refactor/structure-and-documentation` reorganizes implementation
files and current documentation while preserving the reader and CLI contracts.
The [result manifest](REFACTOR_VALIDATION_20261020.json) records the baseline,
implementation commit, executable identities and hashes of local validation
artifacts under `data/refactor-20261020/`.

## Changes

- Extraction and evidence-model helpers now live in conventional `extract/`
  and `model/` modules. Public Rust import paths remain stable.
- Query types, cursors, pagination, projections, selection, metadata and
  operations have separate modules. Cursor versions and ordering are unchanged.
- CLI arguments, input handling and command dispatch are separated from the
  small startup/output entry point.
- Current guides describe actual format/password/feature support and resource
  limits. Historical status/capability pages were preserved verbatim under dated
  filenames at this checkpoint; those duplicate pages were subsequently removed
  during documentation cleanup. Historical result manifests retain their original
  findings.
- The public runner checks maintained local documentation links. The private
  runner explicitly selects its two HanCell witness tests; other ignored
  research jobs require separate setup and may write historical projections.
- Source fingerprints in the table-task tool now include nested Rust modules.

The initial checkpoint commit preserves pre-existing source/docs work separately
from the refactor. The five pre-existing generated documents remain untracked
and were verified byte-identical to their saved baseline.

## Verification

| Check | Result |
| --- | --- |
| Public Rust suite | 675 passed; 17 ignored |
| Python harness | 18 unit tests and 19 grader checks passed |
| Authored fixtures | Modern and legacy fixture bytes reproduce exactly |
| CLI before/after comparison | 126/126 cases match stdout, stderr and exit status; baseline continuation tokens accepted unchanged |
| Explicit HanCell witness tests | 2/2 passed, including the largest retained workbook |
| Release gate | 21 fixtures, 526 independent XML facts, 16 workflows, 13 stress scenarios and 3 table comparisons passed |
| Modern original corpus | 174/174 accepted with matching source hashes and cell/sheet counts; all retain partial extraction status |
| Legacy originals | Four original-file checks and 284 expansion workbooks passed; one non-workbook sidecar correctly rejected |
| Legacy independent evidence | 2,004 published-content comparisons, 31,664 expansion saved values and 2,904 cache/token checks passed |
| Table holdout regression | 57/57 expected headers, no false headers across six workbooks/eight regions |
| Installation | Fresh-target offline installation and installed executable checks passed |
| Maintained documentation | Local file links passed in 12 guides |
| Separate code review | GPT-6.1 Sol review found no actionable functional/API regression |

The final release executable was used for CLI parity and original-file gates.
The separate reviewer inspected the refactor; it did not independently repeat
all reported tests. Existing table holdout labels are regression evidence, not
a newly collected untouched sample.

## Baseline findings and limits

The baseline had formatting failures in two Rust files and a session test that
expected status 0 even when the default inspect page truncated 101 items to
100. Formatting was corrected, and the session test now verifies its aggregate
status against the individual commands as well as comparing response bytes.
No session runtime behavior was changed for that correction.

An initial blanket ignored-test invocation stopped because encrypted-original
tests require environment credentials. The private runner now names its intended
witness suite instead of indiscriminately running research tests. The failed
attempt remains in the local logs. Other credential-dependent or artifact-writing
ignored tests were not all rerun.

The historical 1,266-file coverage campaign, fuzz campaign, model-agent accuracy
evaluation and performance benchmarks were not repeated. These structural checks
do not establish new format support, rendering fidelity, calculation semantics
or performance improvements. Historical measurements remain separate.
