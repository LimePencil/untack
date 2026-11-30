# HanCell-authored fixtures

These small test documents were created from blank workbooks with ordinary
HanCell commands. All cell contents, the comment, the link, and the picture
are project-authored test data.

HanCell 2020 version 11.0.0.2527 saved the native fixture with the
`xlCell8` format and the OOXML fixture with the `xlCell9` format. Both
files use HanCell's `.cell` extension.

The Ledger sheet contains a merged title, a six-column header, and three
dated line items. The quantities are 2, 3, and -1. The unit prices are
4.50, 2.00, and 2.50. The line totals are 9.00, 6.00, and -2.50, and
the grand total is 12.50. Row 5 and column D are hidden. A second sheet,
Private Notes, is also hidden.

The ledger includes a comment at B4, an example link at B14, a named
range over E4:E6, and a small embedded PNG. Its formulas in E10 and F10
save a division error and an empty string, respectively.

Run the end-to-end checks with
`cargo test -p untack-cli --locked --test hancell_saved_workflow`.

## Orders table and dates

HanCell 2020 saved the Orders 2026 worksheet in native Cell8, OOXML, and
BIFF8. Each save contains four orders in B4:F8, a validation rule targeting
D5:D8, and a grand total of 30.50 at F10. The workbook uses the 1904 date
system. C5 has saved serial 1.5 and displays 1904-01-02 12:00 in HanCell.

The native save also links five table columns and a filter record to B4:F8.
The CLI checks extract and inspect evidence, suggested table boundaries and
headers, range citations, and normalized dates in table and Markdown output.

## Pivot tables and sparse grid

HanCell 2020 saved both examples as native Cell8 and OOXML. The Pilot Source
data contains eight sales rows. The RevenueByRegion pivot at B3:C8 reports
305 for East, 105 for North, 45 for South, and 455 overall. The tests check the
pivot link and each saved value against the source range.

The Distant Cells sheet writes ten stored cells from A1 to XFD1048576. It
contains Korean and supplementary Unicode, multiline text, a merged note,
a Boolean, numeric values, and formulas. The last cell saves 1064960. The
tests read the full grid sparsely and verify that one-record retrieval pages
preserve the same UTF-8 citation spans as unpaged chunks.

## Linked reports

HanCell authored `linked-report-native.cell`, `linked-report-ooxml.cell`,
and `linked-report-biff8.xls` with separate, same-format source workbooks.
The report saves 23, 46, 42, 7, 18, and 26 at B2:B7. Its formulas use
external cells and ranges, a local sheet reference, and the workbook name
`LocalRate`.

HanCell reopened each report twice after changing the source value from
23 to 101. With the source present, HanCell displayed 101, 202, and 120
for B2:B4. With the source absent, HanCell displayed the original six
saved values. Each fixture is the report saved before the source changed.
Untack reads those saved values and the recorded source identity from the
report alone.

## Nexcel workbook

HanCell saved `mixed-nexcel.nxl` with the `xlNexcel1` format option.
The saved Workbook stream is BIFF8. All four sheets use the 1904 date
system and contain numbers, Boolean values, leading-zero text, Korean
and supplementary Unicode text, formula errors, and empty formula
results. The reopened workbook supplied the expected values for the
command-line checks.

## Long Unicode text

In `long-text-native.cell`, HanCell stores three long strings containing
Korean text and supplementary Unicode characters. It saved a `LEN`
formula beside each string and reopened the document with the same values.
B4 contains 24,574 Unicode scalar values and its saved `LEN` result is
32,765 UTF-16 code units. The command-line check recovers B4 through
bounded windows while retaining its file and cell citation. HanCell also
saved and reopened equivalent OOXML and BIFF8 workbooks during verification.

## Escaped formula literals

HanCell 2020 version 11.0.0.2527 saved `escapes-ooxml.cell` and reopened
it in a fresh process. The workbook contains literal escape spellings,
Unicode, and an array formula. The reader retains the saved XML spelling
and cites the decoded expression.

`formula-escapes-shared-control.xlsx` comes from the same save. The three
formula records at C14:C16 were edited into a shared group before HanCell
reopened the control. HanCell returned the expected relative references
and literal underscore sequences for each row.

HanCell also saved `escaped-defined-name-ooxml.cell` and reopened it in a fresh
process. It displays the workbook name `Rate_x0041_` while the XML encodes it
as `Rate_x005F_x0041_`. The CLI checks the displayed name and its original
attribute, and ties the name to the formula read at Index!B6.

## Visibility, links and notes

`visibility-links-native.cell` contains visible, hidden and very-hidden
sheets, plus a hidden row and column in the visible sheet. It contains
a real Cell8 URL hyperlink record, a note on a stored blank, workbook-
and worksheet-scoped names, and formulas referencing the two hidden
sheets. A fresh HanCell process reopened the input. Untack retrieves
one visible match out of five and keeps the exact URL and note citations.
Equivalent BIFF8 and OOXML saves were also checked. HanCell saved the
very-hidden sheet as hidden in OOXML.

## Shared pivot cache

`pivot-shared-cache-native.cell` contains two pivot reports over one
24-row order cache. The first report has row, column and page fields plus
two totals. The second report groups values by status. HanCell saved the
reports after a source edit and reopened the workbook with source cell F2
at 9999.5, cache row one at 3.75, and both report totals still at 435.0.
Untack retains both the source and the saved report values, with the
original cache rows and links. Fresh BIFF8 and OOXML reopens agreed.

## Validation criteria

HanCell opened an authored OOXML validation template and saved
`validation-criteria-native.cell` and `validation-criteria-biff8.xls`.
A fresh application process verified all eight rule targets and thirteen
operands. The samples cover integers, decimals, comma-separated and
range-based lists, dates, times, text length, and a relative custom rule.
The BIFF8 list separates its items with NUL bytes. Both binary saves
retain the rule record and original operand bytes.

## CSV import

HanCell imported a UTF-8 CSV and saved `csv-import-native.cell`,
`csv-import-ooxml.cell`, and `csv-import-biff8.xls`. Fresh HanCell processes
reopened all three workbooks with the same 22 typed values and four probed
missing cells. HanCell converted `000042` to the number 42 and stored the
two date fields as serials. Quoted punctuation, a two-line Korean note,
and the two Unicode spellings of café kept their original text.

Untack found the six headers at A1:F1 and kept the saved types and cell
citations. It matched the two Unicode spellings at their respective source
cells with literal search. All three Markdown exports were byte-identical.

## Repeated formula groups

The array and two-input data-table workbooks started as blank documents in
HanCell 2020 version 11.0.0.2527. The test setup replaced saved follower rows
with a Cell8 repetition record. HanCell reopened those inputs, performed a
full recalculation, and saved the two committed documents in Cell8 format.
The final saves retain the group headers, physical source formulas, and
repetition records.

- In `array-vertical-outside.cell`, the saved array covers C6:C8 and repeats
  C6 through C9. HanCell reports array membership through C8 and displays
  1 in all four cells.
- In `table-outside.cell`, the two-input table covers E21:F22 and repeats
  row 21 through row 23. HanCell reports `TABLE(J1,J2)` in the table cells.
  All three rows display the saved results 42 and 43 in E and F.

Run the extraction checks with
`cargo test -p untack-core --locked --test hancell_repeated_groups`.

## Repeated formula context

HanCell 2020 first saved a workbook with 21 formulas in row 6 of Formula
Context. It included relative and absolute references, other sheets, array
constants, and number, text, Boolean, and error results. The test setup added
one or two native repetition records to this save before opening it in HanCell.
It adjusted later sheet offsets as required. HanCell then recalculated and
saved the workbooks below.

| File | HanCell operation | Saved repetition | C6 through C9 |
| --- | --- | --- | --- |
| `formula-repeated.cell` | Change an unrelated cell, then rebuild | 6–9 | 6, 6, 6, 6 |
| `formula-copied.cell` | Copy C8:W8 to C10:W10, then rebuild | 6–9 | 6, 6, 6, 6 |
| `formula-edited.cell` | Set C7 to `=ROW()+1000` and E7 to `=A4`, then rebuild | 8–9 | 6, 1007, 8, 8 |
| `formula-chained.cell` | Open a file with intervals 6–7 and 7–9, then rebuild | 7–9 | 6, 7, 7, 7 |

In the copy, C10 saves 10 and E10 saves 91 from A4. F10 retains its absolute
reference to A2 and saves 10. In the chained case, HanCell writes a physical
row 7 formula and repeats it to rows 8 and 9.

Additional local controls changed precedents, edited the physical source,
copied directly from row 6, and deleted source and repeated rows. Across ten
saves, Untack returned 861 saved results that matched HanCell after a full
rebuild. An independent record walk verified physical formula citations and
cache bytes for 462 repeated cells.

An additional eight controls inserted rows, cut cells, or cleared contents.
In `formula-cleared-repeat.cell`, clearing row 8 left a repeat across rows
6–7 and a physical row 9. HanCell saved `ROW()` in C9 with the value 6 and
later displayed 9 after a fresh reopen. Six detached formulas changed on
reopen. Untack keeps the saved values and each cell's physical citation.

HanCell also copied formulas from row 8 into a separate workbook.
`formula-transferred-range.cell` saves `ROW()` as 12 and the moved
relative reference as `A6` with value 116 from the destination workbook.
`formula-transferred-sheet.cell` saves a whole-sheet copy with the
row 6–9 repeat intact. All four `ROW()` values are 6, with one physical
source record. Both saves retain references to the source workbook.
The corresponding OOXML sheet copy recalculates six values on reopen.
Untack returns the values originally written in its worksheet XML.

The long-chain control adds repeat records for rows 6–1000 and 1000–2000
to a workbook first saved by HanCell. Its single physical `ROW()` formula
for this block stores 6 at C6. HanCell displays 1000 from C1000 onward
when it opens the control. After an edit to H4096, HanCell's native save
writes a physical formula at C1000 and shortens the first repeat to row
999. Untack follows each file's actual repeat records and saved caches.

These round trips provide authored evidence for saved results and physical
formula citations in repeated Cell8 rows. The search for an independently
published workbook with a formula on an active repetition source row is
documented in the [current status](../../docs/CURRENT_STATUS.md#native-repeated-row-formulas-updated-2026-11-30).

Run the extraction checks with
`cargo test -p untack-core --locked --test hancell_formula_context`.

## Shared formula display

The shared controls started from the same Formula Context workbook. The setup
added native shared headers and exact links to the physical source formulas,
then used HanCell 2020 to recalculate and save each workbook.

- `shared-references.cell` has a saved shared formula range E6:E8 and a native
  row repeat through E9. HanCell displays A2, A3, A4, A5 from E6 through E9,
  with a saved value of 10 at each cell. The sample includes all four
  reference flag combinations, ROW, COLUMN, and a relative range inside SUM.
- `shared-edited.cell` comes from editing C7 and E7. E9 repeats the physical
  E8 formula, which links to the group anchored at E6. HanCell displays A5
  at E9 and saves 91.
- `shared-physical.cell` has four physical linked formulas and saved results
  10, 27, 91, 201 in E6:E9 after a full recalculation.

Run the shared display checks with
`cargo test -p untack-core --locked --test hancell_shared_repeat`.

## Edited array members

HanCell 2020 created three vertical arrays in C6:E8. Column C multiplies
F2:F4 by 2 and saves 4, 6, and 8 before editing.

- `array-edit-physical.cell` saves an ordinary formula with result 100 in
  C7 after a direct edit. The C6:C8 ARRAY header and the links at C6 and
  C8 remain in the file.
- `array-edit-repeated.cell` started from a loader control with a row repeat
  through row 9. After writing 100.5 in C7, HanCell saves C6 and C8 as array
  members, C7 as a number, and a row-8 repetition through row 9.

The regression keeps the explicit replacements and rejects incomplete
coverage at an empty or repeated ordinary cell. Direct HanCell controls also
saved text and Boolean replacements at C7.

## Replaced array anchors

HanCell removed the C6:C8 ARRAY header when C6 was replaced by `=100` or
100.5. The saved PtgExp followers still point to C6 and retain their prior
results. Both files reopen in HanCell without active array membership in
column C. Full recalculation of the formula replacement yields 100 at
its followers. The scalar replacement causes a formula error there.

Untack retains the values from the original saves, the unlinked source
coordinates, and the independently stored replacement. The test checks
the saved evidence before HanCell recalculates the files.

## Edited data-table members

HanCell created a two-input what-if table spanning E21:F22. Editing E22
saves an ordinary formula with result 965 in `table-edit-formula.cell`
and a numeric value of 999 in `table-edit-value.cell`. The other three
saved cells remain linked to the original TABLE header. Their values
are 42, 43, and 53.

## Replaced data-table anchors

HanCell saved 888 or the ordinary formula `=930+12` at E21 in
`table-anchor-value.cell` and `table-anchor-formula.cell`. Both saves omit
the TABLE header and retain PtgTbl links from F21, E22, and F22 to E21.
Their retained result values are 43, 52, and 53. HanCell displayed these
saved results when reopening the scalar case. The regression checks the
saved bytes and values without invoking recalculation.

## Repeated array expressions

HanCell saved three different arrays in C6:E8 and copied them to C14:E16.
Both sets use compressed rows. The expressions multiply an absolute range,
sum an absolute range, and add two absolute references. The displayed
expressions are the same within each group before and after the copy.
The saved values for those groups are 4, 9, and 7 in each repeated row.
The first repetition extends through row 9 beyond the declared groups.

`array-typed-results.cell` uses a second authored repeat control with
division, comparison and conditional arrays. HanCell reopened the control,
copied the ranges to C14:E16, saved the workbook, and reopened it again.
The repeated rows retain the physical source row's division error, Boolean
false and text `Hold`. Row 9 displays the same formulas in HanCell and
`HasArray` is false.

`array-sparse-saved.cell` and `array-sparse-literal.cell` start from a
companion authored control whose repeat records were inactive. HanCell
copied the arrays, reopened the copy, and saved both fixtures. The second
save assigns 99 to C7. The saved workbooks have six physical `FORMULA` and
`ARRAY` anchor pairs and no row repetition records. HanCell reports
`HasArray` for every position inside the six declared ranges. The positions
without a saved formula or literal reopen empty.

`formula-inactive-repeat.cell` is an authored loader control. Its original
row 6 repetition record was moved after the physical row 13 records.
HanCell opened it with the original 21 source-row formulas and empty
destinations. HanCell removed the inactive record on saving, and a second
open retained the same cells. Untack preserves the original raw record
as diagnostic evidence and reports the same stored cells.

## One-input data tables

The row-input table in `table-row-native.cell` reads J1 and saves 10 and
15 at E21:F21. The column-input table in `table-column-native.cell` reads
J2 and saves 28 and 35 at E21:E22. HanCell reopened both native files and
equivalent OOXML and BIFF8 saves with the same results.

## Deleted sheet references

HanCell saved `deleted-sheet-native.cell` after deleting a referenced
worksheet. On reopen it displayed `#REF!A2` and `SUM(#REF!$A$2:$B$4)`,
preserving the saved cell coordinates and absolute flags. Its binary file
contains a local link whose two sheet endpoints are both `ffff`. The
equivalent BIFF8 save retains the coordinates. HanCell writes the shorter
`#REF!` syntax in its OOXML save.

`deleted-sheet-repeat.cell` is the HanCell resave of a loader control that
repeats row 6 through row 9. The repeat retains exact formula-source records
and number, Boolean and error caches.

## Sheet span formulas

HanCell 2020 version 11.0.0.2527 authored `spans-native.cell` and
`spans-biff8.xls`. A fresh reopen showed reverse and forward spans between
`West Team` and `East's 한글`, using both individual cells and areas. In Report
A2:A8, the saved results are 0, 43, 0, 110, 0, 59 and 43. Untack preserves
the saved endpoint order, reference coordinates, results and physical formula
citations.

For `spans-repeat-rebuilt.cell`, HanCell rebuilt and resaved an authored
loader control with a B002 interval covering rows 8–10. A fresh reopen
preserved each span expression and its saved source-row result. HanCell also
copied A9:D9 to row 12 before saving `spans-repeat-copied.cell`. The copied
relative references in A12 changed to A4, its saved result became 0, and the
repeated A9:A10 cells retained their A1 references and saved result 43.
Untack cites the physical row 8 formulas for the repeated cells and the
physical row 12 formulas for the copied cells.

## Binary IFERROR

HanCell 2020 version 11.0.0.2527 saved `formula-lab-native.cell` and
`formula-lab-biff8.xls` from an authored workbook. A fresh HanCell process
reopened each file and reported `=IFERROR(1/0,"recover")` at Formula Lab D28
with the text result `recover`. Both saves use the fixed two-argument value
token `41e001`. Untack reconstructs the expression from that token and
keeps the original formula and cache bytes as evidence.

The authored `deleted-sheet-repeat.cell` control also preserves this fixed
token in a HanCell resave. A fresh HanCell process reopened I6:J9 with
`IFERROR(#REF!A2,7)` and `IFERROR(SUM(#REF!A2:B4),8)`, including the
original coordinates and saved results 7 and 8 on each repeated row.

HanCell reopened an authored loader control with a B002 repeated interval on
rows 6–9. For `iferror-repeat-rebuilt.cell`, HanCell recalculated and resaved
the control. For `iferror-repeat-copied.cell`, HanCell also copied the D:H
formulas from row 8 to row 12 before saving. It preserved the interval and
wrote `_xlfn.IFERROR` NAME calls in both files. Fresh reopens reported the
same formulas and number, text and boolean results across the original
interval. The row 12 copy used the row 10 references and returned 12 at D12.
Untack retains the saved `_xlfn.` prefix and sources the repeated formulas
from the physical row 6 records.

For `iferror-repeat-nested.cell`, HanCell rebuilt and resaved a separate
loader control with two IFERROR calls in each row 6 formula. The calls appear
inside IF, CHOOSE, SUM and another IFERROR. A fresh reopen reported the same
expressions and saved results in rows 6–9. Untack retains both saved calls and
cites the row 6 formula records.

`iferror-repeat-unsorted.cell` is a HanCell resave of the same loader control
with sort keys added outside rows 6–9. The repeated interval still points to
row 6 and D6:D9 all reopen with the row 6 formula and result 6.
`iferror-repeat-sorted-ascending.cell` and
`iferror-repeat-sorted-descending.cell` were saved after sorting A5:H10 in
HanCell. Each save has four physical formula rows and no B002 interval for the
sorted rows. The ascending save refers to A5/B5 across D5:D8 and returns the
individual results 5–8. The descending save refers to A7/B7 across D7:D10 and
returns 7–10. Untack cites each physical record and reads the corresponding
saved result after sorting.

## Saved function aliases

HanCell 2020 version 11.0.0.2527 entered `SUMIFS` at D2 and `MINIFS` at
D3 on the Alias Check sheet and wrote `function-alias-native.cell`,
`function-alias-ooxml.cell`, and `function-alias-biff8.xls`. A fresh
reopen of the native save showed `SUMIFS` at both addresses. Both physical
formulas share the same token bytes and use the first saved NAME,
`_xlfn.SUMIFS`. Their separate caches
remain 12 at D2 and `#NAME?` at D3. The OOXML and BIFF8 saves reopened with
distinct formula names and the same two cached results.

## Date systems and time formats

`dates-1900-native.cell` and `dates-1904-native.cell` store the same
numbers with calendar, clock and elapsed-hour formats. HanCell reopened
both calendars and equivalent OOXML and BIFF8 saves. The fixtures include
serials around each epoch, February 1900 and February 1904, fractional days,
and negative values. The checks compare normalized dates and time units,
retain the original numeric values, and identify the fictitious Excel
1900 leap day in the Markdown output.

HanCell 2020 version 11.0.0.2527 saved and reopened
`calendar-midnight-native.cell` with date-time serials immediately before
midnight. In column C, B6's serial appears as February 28 at 23:59:59.999
and B7's serial rounds to February 29 at 00:00:00.000. Untack rounds B7
on the Gregorian calendar to March 1 and retains its original serial.
B8 stores a value on serial day 60 and retains the fictitious-day marker.

HanCell 2020 version 11.0.0.2527 saved the timing workbook as
`timings-native.cell`, `timings-ooxml.cell`, and `timings-biff8.xls`. Fresh
HanCell processes reopened each file. Columns C and D contain the same
numeric serial as a literal and as a formula result. The fixtures cover
clock minutes and seconds, elapsed units, millisecond formats, and negative
serials. Untack checks the displayed units and preserves the underlying
serial as cell and chunk evidence.

## AM/PM time formats

HanCell 2020 version 11.0.0.2527 authored `meridiem-native.cell`,
`meridiem-ooxml.cell` and `meridiem-biff8.xls`. Fresh reopens show midnight,
noon, and fractional seconds using saved AM/PM formats. HanCell wrote the
space before AM/PM as either a backslash escape or a quoted space. A compact
format places AM/PM directly after the clock. Untack recognizes these
formats in Markdown and chunk text and retains the original format code,
number, and formula cache in the model.

## Ranking filters and rich notes

`filter-top-native.cell` saves a worksheet request for the top two scores.
HanCell shows three rows after reopening because two scores tie at the cutoff.
`filter-bottom-biff8.xls` saves a bottom 40 percent request and shows two
rows after reopening. Untack exposes the request in the worksheet record and
reads the workbook's saved row visibility.

The two binary saves and `filter-notes-ooxml.cell` contain the same Unicode
text in a rich-text cell and a plain cell. HanCell saved five runs for the
rich-text cell and a two-run note. The reader retains each cell's text,
the comment author and text, and the Unicode character spans.

## Filtered rows and blank criteria

HanCell saved and reopened `filters-native.cell`, `filters-ooxml.cell`, and
`filters-biff8.xls`. Each workbook contains eight worksheet filters
covering Unicode, wildcards, blank and nonblank criteria, numeric comparisons,
and combinations of predicates. A manually hidden row sits outside the
filtered range. The CLI checks the saved visible rows and the original
binary blank and nonblank operand codes.

## Sheet identities after renaming and moving

HanCell 2020 version 11.0.0.2527 moved `Renamed value 한글` ahead of
`First ledger`, hid a separate sheet named `sheet1`, and saved
`sheet-identity-native.cell` and `sheet-identity-ooxml.cell`. A fresh
HanCell reopen showed 73 at A1 on the first sheet and 37 at A1 on the
hidden sheet. Untack assigns ID `sheet1` to the first native sheet and
ID `sheet4` to the hidden sheet.

The OOXML save keeps an escaped underscore in the formula reference to
`Rate's _x0041_ 🚀` and saves 257 at First ledger C1. HanCell's fresh
reopen shows the original sheet name in the formula. Untack retains the
stored formula and exposes the decoded spelling for formula search.
