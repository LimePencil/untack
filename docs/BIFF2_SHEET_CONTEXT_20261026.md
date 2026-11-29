# BIFF2 sheet-reference contexts — 2026-10-26

Issue #60 now has a verified BIFF2 decoding path. BIFF3/4 contexts remain open;
their different fields are not inferred from the earlier format.

## Primary evidence

Mark O'Brien's Microsoft-authored *Microsoft Excel Binary File Format*, dated
18-Feb-1988, describes `ptgSheet`, `ptgEndSheet`, `ptgName`, EXTERNSHEET and
EXTERNNAME. The inspected [pinned mirror](https://github.com/mingliangwsu/CropSyst_MicroBasin/blob/ad7f859591dbddf9245e1cdfca8753b555f8cea7/corn/format/excel/original%20docs/excel.txt)
is a copy of that document, not a current Microsoft-hosted publication. Its
SHA-256 is `62c33bb37a30538ad479abd34ac5ab881774bc3db6331776368c2a46ad8da22f`.
The BOF description identifies version 2; this evidence does not specify BIFF3/4.

After a BIFF2 `ptgSheet` token, four reserved bytes precede a two-byte, one-based
EXTERNSHEET index and a reserved zero byte. The matching `ptgEndSheet` has three
reserved bytes. Cell and name references between the pair use the supporting
document; external names select physical EXTERNNAME order within that document,
not the local NAME table. The decoder retains nested contexts and restores the
preceding context at the matching end.

The same document describes the older DDE identity encoding: only the service/topic
separator is translated to byte 3. BIFF2 topics therefore retain literal DOS
punctuation, including drive colons and backslashes. The BIFF8 VirtualPath
character restriction is not applied to these old strings. Derived DDE text is
quoted inert evidence; no service, linked workbook or macro is activated.

## Original witnesses

[OpenOffice's test-document catalog](https://www.openoffice.org/sc/testdocs/)
attributes its BIFF2 and BIFF3 files to Excel 3.0a German. Three downloaded
originals were independently compared byte-for-byte against Apache SVN revision
1939259. Hash-pinned acquisition entries are in
[the acquisition manifest](../fixtures/acquisition.json); binaries remain private.

| Original | SHA-256 |
| --- | --- |
| `formula_import_biff2.xls` | `942fd07037255ece6d3db5773f1b0dcfe3b3a6e90ae82b0b0b6e71b843b0e4e0` |
| `external/externallink_import_biff2.xls` | `aea3f8e80468daeb7198bbd63af575b719b0827c4a9198098b764c76de6b597b` |
| `external/externallink_import_biff3.xls` | `ebec70226f8035063046269b74d7dd396c889c119fe3452d910519b8dca560b0` |

Standalone BIFF2 files do not store a worksheet name. Self references use the
existing extractor-assigned `Sheet 1` label, identified by a source diagnostic;
that label is not claimed as authored text.

The original BIFF2 files exercise self and external references, absolute/relative
coordinates, external names, broken references, array formulas and DDE topics.
The BIFF3 file retains its explicit unresolved wrapper diagnostics. Neither
successful BIFF2 decoding nor matching caches establishes BIFF3/4 field meanings.

## Validation and compatibility

Authored tests cover all operand classes, cell/area/name qualification, self-link
name collisions, nested restoration, every truncated wrapper width, invalid
indices, reserved fields, missing identities, unbalanced scopes, nesting limits,
DDE punctuation, original hashes/records/tokens and unchanged saved caches.
The existing BIFF3/4 guards remain tested.

The independent source check reconstructs 35 cell formulas and four defined names
from physical records in the two BIFF2 originals. It verifies all changed cell
and name fields, six projections of three DDE name diagnostics, and coverage
counts. After those exact changes are accounted for, the full models match.
Across 307 original inputs, 305 complete models are byte-identical and only those
two BIFF2 models change; there are no failures. All 307 Markdown exports remain
byte-identical. Equal partial models do not establish complete format support.

The public runner passed 849 Rust tests and 26 Python tests; 17 private tests
remained explicitly ignored. Formatting, fixtures and documentation links passed.
The public runner and original-file comparison results are recorded in the
[companion manifest](BIFF2_SHEET_CONTEXT_20261026.json). The comparison baseline is
merged main commit `98f656f4678c6cf729ed3759e67aac86f6215491`.

No serialized field is removed. Inspect/read/find continuation bindings now use
`derived_formulas: biff2_sheet_context_v1`: newly reconstructed formulas can add
find matches and change bounded cell projections. Existing cursors require restart.
Source hashes, physical records, formula tokens, caches and stored cells remain
authoritative; reconstructed text is separate derived evidence.

## Remaining issue scope

Issue #60 remains open for the BIFF3/4 layouts, their sheet/name selection rules,
and source-derived checks of the affected originals. The historical 157-cell,
seven-name BIFF4 gap is unchanged. The newly acquired BIFF3 external-link file
also needs that separate implementation. No other open issue is closed by this
change. Historical reports retain their original evidence boundaries.
