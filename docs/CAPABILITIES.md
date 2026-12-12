# Implemented capability matrix

This matrix describes saved-content extraction, not native spreadsheet rendering or calculation. Content detection is independent of filename suffix. Per-document `coverage`, `extraction_status` and diagnostics remain authoritative; successful acceptance can still mean partial interpreted coverage.

| Input | Implemented scope | Boundary |
| --- | --- | --- |
| OOXML spreadsheets | Standard and Strict SpreadsheetML, plus a narrow pre-release projection; sparse cells, saved values and sourced metadata | Unsupported/vendor semantics remain explicit; no blanket compatibility claim for all ZIP spreadsheet formats |
| HanCell Cell8 binary | Native CFB reader for the verified Cell8 generation (`0x1001`) | Other HanCell binary generations require verified layouts |
| Excel BIFF2–8 / Nexcel | Raw older BIFF streams, CFB workbook streams, BIFF4W embedded worksheets and verified compatibility recoveries | Unresolved tokens/layouts retain bytes and diagnostics; external workspace references do not open other files |
| Excel 2002/2003 XML Spreadsheet | Content-detected saved cells, formulas and supported metadata | Other XML/ODF documents are not implied to be supported |
| [UTF-8 CSV and TSV](CLI.md#csv-and-tsv) | One visible sheet of literal strings, quoted multiline fields and original-byte SHA-256 | Explicit delimiter selection. No type or formula inference, encoding detection or password handling |
| Password-to-open | Explicit-password BIFF XOR, RC4, RC4 CryptoAPI, OOXML Standard AES and Agile AES; in-memory decryption | The native HanCell `HCellCrypto` scheme is recognized and remains locked; supported password sessions decrypt once at startup |

| Stored feature / operation | Current behavior | Interpretation limit |
| --- | --- | --- |
| Scalar values and strings | Sparse cells, original lexicals, typed projections, text runs and phonetics, code-page decoding and source evidence | Missing cells, explicit blanks, empty strings and missing formula caches remain distinct; native source associations do not resolve all style meanings or extension fields |
| Formulas | Original expressions/tokens, saved caches, shared/array/data-table metadata, derived binary expressions and OOXML shared-follower expressions | No recalculation or freshness claim; unsupported shared-reference syntax, unresolved older identities and invalid rule formulas remain explicit |
| Calculation identifiers | Physical global BIFF8 RecalcId and HanCell hclCalcId values, with distinct namespaces, duplicates and exact source records; bounded inspect/read metadata | No effective identifier selection, recalculation or cache freshness claim; OOXML attributes remain separate lexical evidence |
| Sheets and workbook metadata | Original order, identity, visibility, declared/observed bounds, names, number formats, merges, comments, hyperlinks and external references | No fetching links; source records and effective projections are separate; exact native display is unsupported |
| Producer metadata | OOXML extended properties; root CFB SummaryInformation application and verified native Cell8 producer version | Producer identity is separate from file format/version; other OLE properties and unsupported encodings remain uninterpreted |
| Document properties | OOXML core title, creator, description, and creation and modification timestamp text with source part | Other core properties and non-OOXML document properties are outside this projection |
| Validation and pivots | Saved validation targets, prompts and expressions; pivot definitions and saved cache rows/grouping for supported layouts | No validation enforcement or refresh; unverified pivot and OLAP payloads remain partial |
| Binary AutoFilters | BIFF8/Cell8 saved filter mode, column counts, flags, scalar criteria and complete source records. Verified worksheet filters cite their saved range and criterion columns. Native table dispatch context and Top N parameters are retained | Criteria are never executed. Ambiguous ranges, unknown record fields, and effective thresholds remain uninterpreted |
| Native tables | Saved records and ID associations, bounded formula sections, verified custom-totals role and unbound token expressions with ordinary Ref/Area operands, saved dollar flags and bounded range/intersection/union text, gated initial physical Name/NameX identities and local sheet-qualified references, error references, fully absolute RefN/AreaN and bounded IF/CHOOSE control text | Relative offset references and external/add-in names, first-section role, worksheet origins and effective ownership remain unresolved; no generated cells or calculated results |
| Drawing text | Supported DrawingML and native text with source identity and verified cell anchors | Shape styling and geometry are outside this extraction scope |
| Saved chart data | `charts` pages through cited titles, series, category labels, and cached values in supported OOXML and native Cell8 charts | Coverage depends on the stored layout. Chart styling, rendering and cache refresh are outside the extraction scope |
| Pictures | Worksheet pictures in DrawingML and BIFF8/Cell8 OfficeArt drawings: anchor, name, alternative text, format, pixel size, hidden flag, hash and a way to save the stored bytes (`images`) | No crop, rotation, geometry or rendering; linked pictures are listed, never fetched; no pictures from older BIFF generations, charts or cell-embedded rich-value images |
| OOXML extensions | Nondecorative source XML plus typed XML maps, metadata/dynamic-array flags, rich values and image relationships for verified forms | No schema/XPath execution or image fetching; arbitrary vendor schemas and ambiguous associations remain partial |
| Evidence queries | Bounded deterministic `sheets`, `inspect`, `find`, `read`, and `charts`; hashes, citations, pagination and text/collection recovery | A complete response does not prove complete extraction; canonical snapshots retain stored cells in memory |
| Cell evidence | `find` locates literal matches and can search comments and drawing text. `read --cells-only` returns cited cells with saved values, formula evidence, and sheet visibility | Use `read` or `inspect` for workbook and sheet metadata |
| Retrieval indexing | `chunks` and [Node snapshots](WASM.md#index-passages-from-one-snapshot) emit passages with workbook, sheet and cell locations, plus separate records for supported comments and drawing text. Picture metadata and readable context are opt-in | Label roles are tentative. Keep raw text, byte offsets and sources for verification. Use CLI session pages for a stream larger than the output limit |
| Tables and content export | Tentative sourced table suggestions; bounded Markdown/HTML; clean Markdown with saved results, readable recognized dates/times and HTML only for row groups requiring spans | Inferred tables are uncertain; no native layout equivalence; content-only export omits evidence metadata |
| Repeated queries | Bounded JSON-lines session over one immutable canonical workbook snapshot; optional disk cache on Unix | The model remains in memory; cache entries contain extracted content; password sessions bypass disk caching |

## Content scope

The maintained output is spreadsheet **context for agents**: saved values, text,
formulas and caches, citations, number formats, merges, visibility, comments,
drawing text, names, tables, filters, validation and pivot data. Decorative fonts,
colors, fills, borders, differential/table styles, conditional formatting and
sparklines and display row heights/column widths are omitted. Saved chart data
is available through `charts` and `extract --charts`. Package presence and unsupported-content diagnostics remain.

Number-format references remain because they distinguish dates, percentages,
currencies and other meaningful numeric representations. Existing `Styles` and
`CellStyle` API names now describe this narrower purpose. Original source hashes
and raw content-record bytes are preserved; opaque source bytes can still include
uninterpreted formatting indices.

## Bounded native formula support

Ordinary and repeated Cell8 NameX text uses saved physical NAME identity and
verified self-book/XTI context. The all-NAME byte/layout profile, physical
provenance, target scope/flags and capacity checks remain required. Qualifying
NameX operands render as `[0]!Name` or a quoted sheet-qualified name. External
books, marker names, reference-operator endpoints and named function callees
remain excluded. This supplies canonical text, not evaluation or later editing
semantics. NameX joins the existing restricted ordinary Name and local-3D subset.
Native Cell8 cell formulas can retain the coordinates and dollar flags of a
deleted local sheet reference when the saved XTI marks both endpoints as deleted.
Repeated formula text requires an eligible physical link catalog. The saved
formula result and original source citation remain available.

Ordinary/repeated native text also supports broken references and fully absolute
RefN/AreaN operands without rebasing; local 3-D errors require the existing
initial-catalog checks. Relative offsets and repeated shared-formula membership
remain withheld.

Cell8 row repetition can supply members of a saved array formula or data table.
The repetition applies while its source row is active in the worksheet stream.
Inactive repeat records stay in the diagnostic evidence.
The copy retains group membership within the rectangle linked by the physical
source formula. The reader checks complete coverage of that rectangle and
keeps each copy's original source bytes and saved value. Cell8 arrays and data tables can
contain an explicitly saved replacement formula or value at a member slot.
Untack reports the replacement without changing its formula kind or value.
Eligible repeated rows sourced from an array show bounded saved expressions
from the group anchor. Group membership outside the saved range remains
unknown. Repeated data-table expressions remain unavailable.

Repeated shared formulas can show canonical `ROW()`, `COLUMN()`, single
RefN, and relative AreaN with SUM text. Relative references use the requested
address for display. The saved results and source citations come from the
physical formula, and destination shared membership remains unknown.

Repeated ordinary formulas also admit bounded memory expressions and native
array constants with complete auxiliary data. Native MemoryN tokens are
transparent to ordinary/repeated, defined-name, physical shared/array and table
text; their two-byte payloads remain opaque, without range or operand claims.
The reference and origin rules for each mode still apply. Arrays preserve saved
dimensions,
finite numbers, quoted Unicode strings, Booleans and native errors. Embedded
NUL strings, unmatched native error spellings and opaque tails remain withheld.
Shared conversion limits, control boundaries and physical source citations
continue to apply; this adds no calculation or array-group membership claims.

Native tables retain definitions, column names, ranges, IDs, source-type and totals
function labels, finalized ID associations, bounded formula sections and filter
context. Bounded IF/CHOOSE token text preserves all saved branches without
execution. Valid IF/CHOOSE regions and exact noncontrol SUM/spacing attributes
can preserve initial Name/NameX/local-sheet identity through table imports.
Malformed control regions, unresolved catalogs and attributes in NAME
definitions remain excluded. Decorative style records and named DXF/style references are omitted.
Unresolved definitions, formulas and filter semantics retain explicit source
evidence rather than inferred effective behavior.

The [current status](CURRENT_STATUS.md) lists remaining content work. Dated
[research reports](README.md#historical-evidence-and-research) retain their original
measurements; their older font/style/chart feature claims do not apply to schema 2.

Generic XML evidence follows the same decoration exclusions: XF visual fields,
DrawingML text-box/group presentation, bullet font/color/size and paragraph
layout fields are omitted. Text, bullet markers, list levels, reading direction,
number-format/protection metadata and foreign names remain; no applied layout
or list appearance is inferred.
