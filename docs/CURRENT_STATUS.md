# Current status

These dated checkpoints record coverage and research results. See [Capabilities](CAPABILITIES.md)
and the [CLI guide](CLI.md) for current behavior.

## Native repeated-row formulas, updated 2026-11-30

The repeated-row formula issue closed on November 25. Untack preserves saved
results and cites the physical source formula for active Cell8 row repeats.
It reconstructs supported ordinary, shared, and array formula text. It reports
array and data-table membership within saved ranges when the source links and
coverage checks pass. Repeated shared-formula membership remains unknown, and
repeated data-table expressions remain unavailable. See the exact limits under
[bounded native formula support](CAPABILITIES.md#bounded-native-formula-support).

The [HanCell round-trip fixtures](../fixtures/hancell/README.md#repeated-formula-context)
exercise this behavior with authored workbooks. The original-workbook search has
yet to find an independently published Cell8 workbook with a physical formula
on an active repetition source row.
Use the [physical-record inventory](../scripts/README.md#rare-legacy-candidate-inventory)
to screen candidate files and confirm any hit against the original sheet records.
The [November 22 source search](MISSING_ORIGINAL_SOURCE_FOLLOWUP_20261028.md#native-repeated-row-search-2026-11-22)
includes reproducible examples of genuine native repetitions in embedded
HanCell and a 2013 ITQ workbook. The repeat sources contain no formulas.
The [November 23 ledger](MISSING_ORIGINAL_SOURCE_FOLLOWUP_20261028.md#native-ledger-with-formulas-and-row-repetition-2026-11-23)
contains native repetitions and physical formulas in one worksheet. Its
repeated source row contains zero physical formulas.

## Table and filter research, 2026-11-23

The maintainer closed the native table and filter investigation on November 11.
Duplicate table attachments, filter ownership, and genuine examples of table
formulas and filter criteria remain unresolved.

## Public formula questions, 2026-11-23

The [public formula questions](FORMULA_CONTEXT.md) exercise sheet visibility
and original formula text through `find` and `read`. All six answers included
the required facts and citations. The [CLI guide](CLI.md#cite-a-formula-and-its-saved-result)
shows how to retrieve the same evidence.

## Latest generic XML cleanup — 2026-11-05

The agent-context audit found visual formatting still reachable through generic
XML evidence. SpreadsheetML font/fill/border/alignment and tab-color nodes,
plus XF visual references/application flags, are now omitted there as in typed
number-format projections. DrawingML generic evidence also omits text-box/group
presentation, bullet font/color/size, spacing/tab stops and visual paragraph
attributes. Text, bullet characters/numbering markers, list levels, reading
direction, number formats, protection and foreign names remain. Mixed-text
positions are remapped around removed children; source-element identities stay
original. Strict and recognized pre-release vocabularies use the same policy.

Microsoft's [XF reference](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.cellformat?view=openxml-2.8.1),
[paragraph properties](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.drawing.paragraphproperties?view=openxml-3.0.1)
and [text-body properties](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.drawing.bodyproperties?view=openxml-3.0.1)
distinguish these presentation fields from retained content. The cleanup does
not infer applied layout or list appearance. Metadata cursors advance to
`features_v55`; formula bindings and the table v11 method are unchanged.
The public suite passes **990 Rust tests** (15 private tests ignored), **43
Python tests**, 19 grader checks and 395 fixture facts. Receipts are in ignored
`data/xml-decoration-followup-20261105/`. The release build and independent
16-case CLI campaign pass: 15 models lose only specified visual fields, one
foreign-namespace control stays identical, and all 16 saved-value exports are
identical. Original hashes and exit statuses remain exact.
The separate XML/package regression covers all 426 pinned XLSX entries and ten
XML/beta-package entries. Across 872 comparisons, all 403 successful/partial
saved-value exports are byte-identical; 402 full models are identical and
`poi/style-alternate-content.xlsx` changes only by the specified visual-field
removals. Re-extraction of that fixture reproduces both comparison hashes.
The 33 rejected inputs retain identical stdout/stderr for both operations.
All source hashes and exit statuses are unchanged. These are manifest entries,
including published authored fixtures, not distinct genuine-original counts.
Generated build files are cleaned; the app disk-cache feature remains.
