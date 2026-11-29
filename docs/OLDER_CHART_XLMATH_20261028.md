# Additional BIFF4 chart original — 2026-10-28

One newly acquired unchanged workbook adds nine readable charts, 816 retained
chart records and 78 DATALINKs. The current reader resolves all 50 named links
from definitions embedded in the same source. The source contains no REFST or
multiple-area DATALINK and supplies none of the missing names in the prior
170-link ledger. Issue #24
remains open.

This is a separate original-source check, with no production change. The
historical 1,121-source baseline and the 28-source campaign
remain unchanged. The [manifest](OLDER_CHART_XLMATH_20261028.json) pins acquisition,
source checks, current-reader outputs and the independent review. Original
bytes, models and per-file details remain under ignored `data/`.

## Acquisition and source scope

The public [XLMATH20 package](https://archive.org/details/XLMATH20_ZIP) contains
one selected workbook member. The complete 149,084-byte archive matches the
provider's retained size, SHA-1 and MD5; its seven-member directory agrees with
the separately retrieved listing. The selected 174,752-byte member is identical
to the CRC-checked archive member and has SHA-256
`25b1ccefb8ba6d44d12cf0f9af759ecaf8c3935ffc977ba8221f7ca077fc7ae8`.
It was neither executed nor resaved. The archive's DLL/XLL and source-code
members were not run or compiled.

Its hash is absent from 1,151 prior paths in the pinned baseline and separate
campaign manifests. This checks manifest novelty; it does not rerun those
prior inputs. Metadata dates and member timestamps describe provenance without
independently authenticating a producer version. Two other inspected package
families yielded no selected older-chart source; this bounded search does not
claim that public sources are exhausted.

The maintained inventory and separate physical framing reconcile 7,991 records
in fourteen balanced substreams: one global, one macro sheet, three worksheets
and nine charts. The 78 DATALINKs comprise 50 named links with one saved area
and 28 direct links with zero areas. There are no REFST records or links with
more than one area. All 186 physical NAME records have bounded name/token spans;
their exact name bytes match none of the required names in the prior unresolved
ledger. No case folding, path stripping or invented alias is used.

## Reader validation

The existing PR189 CLI, unchanged in production code through PR190, has SHA-256
`5f8baf90914363676278e67859f17ec47c5eef7034f96aa44f13acd99d35f4df`.
Its extract and content-export commands both finish with partial-coverage status
and empty stderr. The model contains four sheets, 5,272 cells, 186 defined names
and the nine charts. All 50 named links carry an expression and a physical
NAME-definition offset; no chart decode error is reported. These checks do not
evaluate formulas or macros, establish cache freshness, or render charts.

An initial command requested an 80 MiB output allowance without raising the
configured limit and was rejected before parsing. That configuration error and
its receipt remain preserved. The corrected commands supply the matching limits
file. This is not a repaired parser defect. Both complete outputs and the
source/executable identities are retained for review.

Independent review passes **35,748 checks**, verifying every retained chart
record, all 78 links, all 50 source-derived named expressions and their physical
definition offsets. It also verifies all 186 full-width NAME flag values in the
model. The frozen acquisition checker’s `flags` field recorded only the low
byte, affecting one NAME; the complete original payload and reader value are
correct. That private reporting limitation is recorded without altering the
frozen evidence or treating it as a reader defect.

The review preserves 36 author files and checks 109 input pins, including the
runtime receipts and initial configuration failure. Export verification covers
the complete retained output hash and receipt, not independent rendering or
content parity. The cell count above is a model observation, not a full
source-cell comparison. No baseline-wide runtime comparison is claimed.

No original carrying the missing REFST/multiple-area case or required companion
definition was found. Existing missing-witness and semantic requirements remain
in force; the additional ordinary chart coverage does not close issue #24.

Production code is unchanged from PR191’s fresh public gate: 1,048 Rust and 47
Python tests passed, with 17 Rust tests ignored. This documentation supplement
adds fresh local-link checks in the 12 maintained guides and the new evidence
report and edited exit-criteria page; it does not claim a new public test run.
