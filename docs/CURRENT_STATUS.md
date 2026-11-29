# Current status

These dated checkpoints record coverage and research results. See [Capabilities](CAPABILITIES.md)
and the [CLI guide](CLI.md) for current behavior.

## Current handoff, 2026-11-23

The only open issue is #35, native formulas in repeated rows.
It needs a genuine Cell8 workbook with a formula on the row that a native
repetition copies. A file containing both records on unrelated rows cannot
establish the formula's origin or its shared, array or data-table membership.
Use the [physical-record inventory](../scripts/README.md#rare-legacy-candidate-inventory)
to screen candidates, then check any hit against the original sheet records.
The [November 22 source search](MISSING_ORIGINAL_SOURCE_FOLLOWUP_20261028.md#native-repeated-row-search-2026-11-22)
includes reproducible examples of genuine native repetitions in embedded
HanCell and a 2013 ITQ workbook. The repeat sources contain no formulas.
The [November 23 ledger](MISSING_ORIGINAL_SOURCE_FOLLOWUP_20261028.md#native-ledger-with-formulas-and-row-repetition-2026-11-23)
contains native repetitions and physical formulas in one worksheet. Its
repeated source row contains zero physical formulas.

The maintainer closed #41 on November 11.
Duplicate table attachments, filter ownership and genuine table-formula and
filter-criteria examples remain unresolved. The closure asks for a new issue if
that work resumes. The private filter-analysis directory mentioned below belongs
to the November 6 checkpoint.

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
#35 and #41 retain their remaining content
and original-evidence requirements.
