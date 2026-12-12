# Evidence schema 2.0.0

Worksheet `drawing_text` is an additive array, omitted when empty and defaulted to empty when reading older models. Each entry contains optional `name`, saved object/group `hidden` flag and cell `anchor`, ordered `paragraphs` (including paragraph boundaries), and `source_part`. It represents supported DrawingML text shapes/groups and verified legacy Cell8 and BIFF8 TXO text. When a legacy TXO has an associated OfficeArt shape, Untack retains its saved placement and visibility fields where available. Legacy text without a verified cell anchor retains a null anchor. `drawing_text` coverage is separate from unsupported visual drawing behavior. Content-only `export` Markdown is a projection of this model and intentionally omits evidence metadata; it is not a canonical serialization.

Worksheet `charts` is an opt-in array, omitted when empty. Each chart has an
optional title and cell anchor, a source part, an optional byte offset within
a native stream, and ordered series. Each series records its chart kind, name
when present, and sparse category and value points. Point indexes are
zero-based positions in the chart data. For scatter and bubble charts,
category points carry the saved x values and value points carry the saved y
values. Bubble charts also carry saved size points in `bubble_sizes`, which
defaults to empty and is omitted when empty. Multilevel categories join
labels from root to leaf with ` / `, carrying parent groups through saved
positions until the next group at that level. A formula-backed reference
without a saved cache raises the sheet warning `chart_cache_unavailable`
and marks `chart_content` coverage incomplete. Available chart data is
retained without evaluating formulas.

The canonical representation is the serde `Workbook` in [model module](../crates/untack-core/src/model/mod.rs), with `schema_version` equal to `2.0.0`. JSON is UTF-8. Coordinates and ranges serialize as canonical A1 strings. Typed values have a `type` discriminator; raw scalar evidence has a `state` discriminator. Serialization follows each field's serde annotations: many original optional fields serialize as `null` and original collections remain present when empty, while additive fields commonly default on deserialization and are omitted when absent or empty. Consumers must accept both documented nulls and omitted additive fields; absence is not a claim that a feature was checked and found absent.

The model describes evidence the extractor can establish. It does not recalculate formulas, reproduce HanCell rendering, execute macros, or imply that an unsupported package feature was absent. A schema field does not by itself advertise reader support: inspect `coverage` and the [capability matrix](CAPABILITIES.md) for the implementation's tested scope.

| Layer | Fields and meaning |
| --- | --- |
| Document | `schema_version`; `source.sha256`, `source.size_bytes`, and optional filename; detected `format`; optional `format_version`, `producer`, and `core_properties`; extractor and backend identities; extraction status, coverage, diagnostics, package inventory |
| Workbook | Date system and original `date1904` attribute; scoped defined names; external references; global number-format definitions; selected cell-format and base-style records |
| Sheet | Stable `id`, original name and order, source sheet/relationship IDs, source part, visibility, declared and observed bounds, sparse cell records, merges, row/column records, hyperlinks, unattached comments, diagnostics |
| Cell | Address, stored type attribute and raw scalar, typed projection when supported, original formula and saved cache, style reference/number-format interpretation, supported comment text |
| Derived | Generated display/date/formula interpretations and later table suggestions, each with its method, version when known, supporting source ranges, and explicit assumptions |

`format` identifies the reader's interpretation of the input. Workbook
detection uses the contents, independent of the filename. Its variants are
`ooxml_spreadsheet`, `xml_spreadsheet2003`, `han_cell2010_binary`,
`biff8_spreadsheet`, `biff_spreadsheet`, `ole_compound`,
`zip_without_workbook` and `unknown`. Identification alone does not guarantee
successful extraction. `biff_spreadsheet` covers supported older BIFF
generations. `xml_spreadsheet2003` identifies Excel 2002/2003 XML Spreadsheet.
A BIFF8 Workbook stream can come from many applications. Use
`format_version` and coverage for verified extension markers.
`format_version` stays null unless identified from evidence. Producer
metadata cannot establish a HanCell release year.

Explicit [delimited input](CLI.md#csv-and-tsv) adds `csv` and `tsv`.
Rust consumers with exhaustive `DetectedFormat` matches must handle both
variants. Each has one visible sheet with zero-based order 0. The stable
triples of ID, name and logical part are `csv:1`, `CSV`, `data.csv` and
`tsv:1`, `TSV`, `data.tsv`. The source hash covers the original file.
Logical record and field numbers give the one-based row and column. The
stored scalar is the decoded string after unquoting. Empty fields retain
an empty string. Absent fields have no cell. Continuations bind the chosen
dialect because identical bytes can produce different sheets.

For OOXML worksheets, `rows_hidden_by_default: true` records
`sheetFormatPr/@zeroHeight` on the canonical sheet and in its inspect/read
`sheet` item. The flag is omitted when false and defaults to false when an
older model is deserialized. The `rows` collection holds explicit row
records, each with its own `hidden` value. Rust callers can use
`Sheet::new` or provide `rows_hidden_by_default` in a struct literal.

OOXML producer properties require a `Properties` root in the supported transitional or strict extended-properties namespace. Only direct `Application` and `AppVersion` children in that same namespace supply values; foreign lookalikes do not. Invalid roots and duplicate or nested scalar properties fail explicitly rather than supplying ambiguous producer evidence. Original producer text is preserved.

OOXML `core_properties` contains `source_part` and any saved `title`,
`creator`, `description`, `created`, and `modified` values. Extraction
prefers the package-level relationship, then a unique declared core properties
content type, then the conventional `docProps/core.xml` path. It matches
the OPC root and direct Dublin Core elements by namespace. Empty values
serialize as empty strings. Missing properties are omitted, and saved
timestamps retain their text without normalization. Ambiguous or malformed
optional metadata is reported in diagnostics while worksheet evidence remains
available. Resource limits still apply.

Legacy CFB producer metadata comes from a unique root `\u0005SummaryInformation` stream. Property 18 supplies `application`; native Cell8 (`0x1001`) property 254 supplies `version`. Property 255 is a separate file-version value and is not projected into either producer field. `source_part` retains the stream path. Supported Unicode and explicitly declared codepage strings preserve embedded NULs and other text while removing terminal NUL units. Present empty strings remain distinct from missing values. Malformed, ambiguous, or unsupported optional properties supply no value; resource-limit failures remain errors. The package part remains `present_but_unsupported` because this narrow producer projection does not interpret the complete property set.

## Agent-facing projections

When reading output from both releases, accept `untack.query.v1` and
`untack.sheets.v1` alongside their former tags `hancell.query.v1` and
`hancell.sheets.v1`. Canonical extraction uses `extractor.name: "untack-core"`
for every supported format and retains `schema_version: "2.0.0"`.

`extract` serializes the canonical workbook. `find` and `read` return query envelopes with the workbook hash, visibility policy, completion status, and recovery controls. Each match, context cell, and requested stored cell has a source citation. Cell data keeps the original formula text, reconstructed expression, and saved cache value in separate fields.

`chunks` emits independently usable JSON Lines records. Index the decoded `text` field or the optional `context_text` and retain the complete record. The contextual projection is for search and may repeat tentative labels. For cell passages, each entry in `cells` identifies a source address and a half-open UTF-8 byte range into `text`, even with context enabled. For a formula explanation, recover that address with `read --cells-only` and verify the workbook hash. See the [CLI guide](CLI.md#build-a-retrieval-index).

## Migration from schema 1

Schema 2 removes `Workbook.native_dxf_records`; `Styles.differential_formats`
and `differential_number_formats`; `RichTextRun.properties`; sheet drawing geometry,
chart/legacy-chart, conditional-formatting and sparkline collections; pivot table
style bodies and visual preset/font/color projections; row heights and column
widths; native table style records/properties/indices and named style/DXF
references. Run text, Unicode boundaries, phonetics and opaque binary framing
remain. XF attributes retain only number-format references and application flags.
Decoded rich-text runs omit font indices, and phonetic properties omit font and
alignment projections. Pronunciation text/type, character mappings and raw binary
framing remain; source bytes are not rewritten.
Generic extension trees omit recognized decoration, remapping mixed-text child
positions accordingly. Chart/theme parts retain inventory presence without decoded
content. Unknown extensions and raw content records can still contain opaque bytes.
This includes Excel 2003 Font/Interior/Borders/Alignment subtrees and pre-release
DrawingML shape/run properties. HTML text wrappers retain their content and
boundaries while known presentation attributes are omitted; foreign namespace
attributes and elements are preserved. Number-format definitions remain available.
VML fill, stroke and shadow subtrees and known color/outline/CSS attributes are
omitted. Textbox content, text-path strings, comment anchors, links and foreign
metadata remain saved evidence. Known HTML presentation attributes are also
omitted from XHTML and unqualified HTML tags inside VML. CSS is not interpreted;
this does not establish rendered VML visibility. Malformed VML retains the
existing opaque-byte fallback.

Restart older inspect, read, and find requests without their continuations.
Current request bindings include
`content_scope: agent_context_v2`, metadata `features_v69` and derived-formula
`cell8_repeated_formula_evidence_v28`. Old JSON is not a migration path for removed
features; re-extract originals to get the new scope and accounting.

## Stored-feature fields

The following fields use serde defaults and conditional omission. Their exact structures are defined in the [model module](../crates/untack-core/src/model/mod.rs) and its feature submodules. Retention of a record does not establish complete interpretation of its semantics.

| Model location | Fields | Saved evidence |
| --- | --- | --- |
| `Workbook` | `pivot_caches`, `binary_pivot_caches` | XML/native cache definitions, saved rows, grouping and verified auxiliary records |
| `Workbook` | `people`, `extension_content`, `opaque_extensions` | Comment people, namespace-aware extension trees and exact opaque content with source identities |
| `Workbook` | `xml_maps`, `cell_metadata`, `rich_value_parts` | Embedded schemas/map definitions, cell/value metadata and rich-value structures/relationships |
| `Sheet` | `data_validations`, `data_validation_extensions` | Saved validation targets, expressions, prompts and extension records; no rule execution |
| `Sheet` | `pivot_tables`, `binary_pivot_tables` | Saved table layouts, fields and native record evidence; no refresh |
| `Sheet` | `drawing_text` | Drawing text and verified cell anchors; no visual rendering |
| `Sheet` | `images` | Picture metadata (anchor, name, alternative text, format, pixel size, hash, hidden flag, `source`); the bytes stay in the source workbook. `source` is tagged by `kind`: `part` (`path`), `store` (`index`), `linked` (`target`) or `missing`. Omitted when empty |
| `Sheet` | `threaded_comments` | Saved authorship/thread references |
| `Sheet` | `xml_cell_bindings`, `xml_table_bindings` | XML-map associations with saved cell and table-column targets; no XPath evaluation |
| `Cell` | `metadata` | Original cell/value metadata references and selected associations; invalid or ambiguous targets remain diagnosed |
| `StoredCell`, `Comment` | `rich_text` | Ordered text/phonetic evidence with native run/extension bytes where supported |

`inspect` and ordinary `read` expose feature collections as separately sourced, paginated metadata items rather than embedding every collection in the workbook/sheet summary. Nested records, XML trees and saved rows use additional item kinds plus existing text/array/object windows. Query summaries include collection counts. `read --cells-only` omits these metadata items; use ordinary `read` or `inspect` for recovery. Restart requests with older metadata tokens because item sequences or bounded projections can change.

Explicit-password extraction keeps `Workbook.source` and all source hashes bound to the encrypted original. Its `decrypted_input` diagnostic explains that package contents and binary record offsets describe the in-memory decrypted workbook. Passwords are not model fields.

## Sparse cells and scalar distinctions

Legacy binary cells add optional `binary_source`, omitted for other cells and defaulted to absent when older JSON is read. Its `stream` identifies the compound stream, `offset` is the byte offset of the physical record header in that stream, and `record_id` is the original numeric identifier. `raw_hex` retains exact lowercase hexadecimal source bytes. Normally those bytes contain the complete physical record, including its header. A multi-cell record instead retains each cell's local style/value bytes; optional `raw_offset` gives their absolute stream offset while `offset` still identifies the containing record header. This avoids repeating the whole multi-cell record for every cell. Original input hashing always covers the complete compound file.

Binary numbers have no original decimal spelling. Their `raw_value` text is a numeric projection for existing saved-value consumers; `binary_source` retains the authoritative original RK or binary64 bytes. OOXML lexical-scalar distinctions below continue to describe the original XML evidence.

Cell8 repeated cells retain the source cell's `binary_source` bytes and physical
coordinates. Their `derived` entry with kind `binary_row_repetition` records
one-based `source_row`/`last_row`, the repetition `stream`, `offset`, `record_id`
and complete `raw_hex`; its provenance references the source-row cell. Chains
retain each repetition entry. Repeated row metadata adds
`binary_repeat_source_row`, `binary_repeat_record_offset` and
`binary_repeat_record_hex` attributes. These are stored repetitions, not merge
fill or inferred content. Repeated formula caches and tokens survive. A bounded
ordinary A1 token subset also retains its reconstructed expression unchanged,
with method `cell8_repeated_ordinary_a1_token_decode` and version `1`.
It admits ordinary Ref/Area operands, scalar literals, basic operators and a
fixed set of 151 built-in function IDs after successful decoding. It also admits
HanCell's fixed two-argument value token `41e001` for IFERROR and its saved
`_xlfn.IFERROR` call when the exact global NAME is the direct callee of a
value-class call with two operands. The expression retains the saved
`_xlfn.` prefix. Functions require verified native argument counts: IF needs at least two arguments, and
COUNTA, PRODUCT and SUMSQ need at least one. Saved FORMULA flags remain limited
to bits 0–1, with fully consumed supported ancillary bytes. Unlisted IDs, other named calls,
commands and unsupported argument tokens remain ineligible. Omitted arguments consumed by admitted calls
and exact attribute masks `0x01`, `0x10`, `0x20`, `0x21`, `0x40`, `0x41` are supported;
spacing kinds remain limited to 0–6. Exact IF/CHOOSE/SKIP masks `0x02`, `0x04`
and `0x08` additionally require complete, properly nested branches, verified
saved-byte targets and matching variable IF/CHOOSE calls. Each branch must
produce one operand without consuming its selector or previous branches.
IF admits one or two branches; CHOOSE admits 1–29. Control-bearing formulas
also require a converted token length of at most 12,288 bytes; string conversion
lengths are distinct from saved byte offsets. The sum of saved and converted
token lengths must fit 16 bits, bounding intermediate jump adjustments as well.
Invalid control structure withholds
only repeated text, preserving ordinary decoding. Other masks remain excluded.
The reviewed range extension admits `PtgRange` (`0x11`) only with Ref/Area,
eligible range or saved-parenthesis syntax on both sides. Left nesting and Area
leaves are allowed; a bare right-nested range is withheld because the renderer
adds parentheses there. Explicit saved parentheses around that range are allowed.
Calls remain ineligible as endpoints regardless of reference operand class; a
completed range can be an argument of an admitted call. Eligibility is monotonic
and retains all preceding function, flag, tail, control and resource gates.
This concerns added colon composition, not associativity, effective ranges or
new origin semantics; existing canonical leaf spelling limits remain.
The reviewed intersection/union extension adds `PtgIsect` (`0x0f`) and
`PtgUnion` (`0x10`). All three reference operators require reference-syntax
children with left precedence at least the parent and right precedence strictly
greater: Range 100, Isect 90, Union 80; Ref/Area and saved Paren are atoms at 110.
Calls, arithmetic and other value syntax do not become reference endpoints.
Every admitted call producer, including AttrSum and IF/CHOOSE terminals,
withholds repeated text for a direct bare Union argument; a saved Paren around
Union qualifies. Qualifying Union descendants beneath other admitted reductions
are not recursively banned, but failed eligibility cannot be restored. This is
canonical composed text, not a promise of saved arity after reparsing, effective
arity or evaluation. All prior leaf spelling, flag, tail, source, group, function,
control and resource limits remain. Implementation and runtime validation of
this extension pass.
References keep their stored coordinates and dollar flags;
the destination row does not shift them. The expression cites the physical
source formula cell, while `cell.derived` retains every repetition record and
source-row citation. This is canonical token text, not evaluated results or
proof of live application display.

A repeated Cell8 array or data-table cell retains its source's group `kind`,
`reference` and `range` when its destination lies in the verified group and every
coordinate of that group has saved coverage. In either group, an explicit
physical ordinary formula or nonblank scalar can occupy a replaced slot.
That cell keeps its own saved content. Untack reports
`legacy_array_member_overridden` or `legacy_data_table_member_overridden`.
The other slots require linked formula members or their in-range repeats. A repeated shared formula or a copy beyond the source array or data-table range has `kind: unknown`
with null `reference` and `range`.

Verified array expressions can supply derived text for repeated cells inside
and outside the saved range, including across a chain of repeats. Supported
forms include ROW of an area, SUM of an absolute area, multiplication and
division of an absolute area and an integer, a comparison of an absolute area
with an integer, the verified IF form with string results, and addition of two
absolute references. The method
`cell8_repeated_array_token_decode` uses the group anchor's expression and
retains the physical formula's cache. Outside the saved range, membership
remains unknown. Repeated data tables retain their saved values with group
text withheld.

For a physical Cell8 shared link, repeated `ROW()`, `COLUMN()`, a single
value-class RefN, or a two-relative-endpoint AreaN followed by the saved SUM
attribute can supply derived display text. The requested cell supplies the
coordinate used for relative references, including beyond the saved shared
range. The physical FORMULA record supplies the saved result. The text cites
that formula and its shared group anchor when the two differ. Its derivation
method is `cell8_repeated_shared_a1_token_decode`. The remaining shared
expressions are withheld.

A native unshared PtgExp follower can survive replacement of its physical
anchor and loss of the ARRAY header. When its saved target is an earlier
physical formula or scalar, Untack retains the follower's stored result and
tokens with `kind: unknown` and `binary_unlinked_group_anchor`. The missing
header is reported as `legacy_array_header_missing`. A Cell8 PtgTbl follower
whose TABLE header was removed by an anchor edit has the same earlier-target
requirement. Its raw target is retained as `binary_unlinked_table_anchor`
with diagnostic `legacy_data_table_header_missing` and kind `unknown`. The
replacement expression is evidence for its own cell.

The `binary_repeat_source_formula_kind`, `binary_repeat_source_formula_reference`
and `binary_repeat_source_formula_range` attributes describe the physical source.
Source `binary_group_*` and `binary_table_*` attributes become
`binary_repeat_source_group_*` and `binary_repeat_source_table_*`. Member counts
in these attributes count the physical links. Repeat chains retain these source
attributes, original cache, tokens and record bytes.
Each repeat starts from the active worksheet row. A later physical row or an
accepted interval advances that position. Repeat records naming inactive rows
retain their raw bytes and byte offsets in diagnostics. Existing query and
chunk continuations for the affected workbook require a restart.
Query cursor bindings use
`stored_cells: native_row_repetition_v2` and
`derived_formulas: cell8_repeated_formula_evidence_v28`; earlier continuations require
restart because bounded cell projections and formula-text matches can change
in inspect, read and find.

Native ordinary/repeated text also admits RefErr/AreaErr literals and local
RefErr3D/AreaErr3D under the same initial-link target checks. RefN/AreaN require
absolute row and column flags on every endpoint and native-grid coordinates;
no source or destination origin is added. Relative offsets remain unsupported
in ordinary cells. Error/offset operands do not become reference-operator
endpoints. Source flags, ancillary tails, control structure, group membership,
physical citations and resource gates remain unchanged.

Repeated ordinary text also admits bounded native memory scopes and array
constants. Native MemoryN tokens retain two opaque payload bytes and have no
operand or auxiliary effect in ordinary/repeated, defined-name, physical
shared/array and table token text. They do not establish a memory span or supply
a missing branch operand. Each mode retains its existing reference and
origin grammar. Memory caches are consumed as evidence, never substituted
for formula coordinates. Arrays retain saved dimensions and row-major
values with canonical
braces, separators, quoted strings, Booleans and native error literals. The
converted primary stream is limited to 12,288 bytes and combined array/memory
auxiliary data to 16,384 bytes; native staging, control/fixup bounds and full
consumption also apply. Embedded NUL strings and error 0x2b are withheld on
repeated projections while ordinary physical text retains its raw derivation.
Array constants do not establish repeated array-formula group membership.

`Sheet.cells` contains observed stored cells, including explicit native compressed-row repetitions, sorted by row then column. Declared worksheet dimensions are metadata: they neither create cells nor bound observations. `observed_bounds` encloses stored cells, including explicit stubs, and does not assert that every enclosed coordinate exists. An empty sheet has no observed bounds. Lookup or range access filters the sparse records; even `A1:XFD1048576` does not allocate its 17,179,869,184 possible positions.

An omitted row `r` index uses row 1 for the first row or the preceding row's index plus one in document order, including empty rows and explicit indices. Within a row, a cell whose `r` address is omitted is assigned column A when first, or the column immediately after the preceding cell in document order. Explicit and implicit cell addresses can be mixed. Duplicate row/cell coordinates, cells outside their containing row, and coordinates outside worksheet bounds still fail. This establishes a coordinate for an observed cell record and never creates an additional cell.

`stored.storage_type` classifies the storage representation. `stored.type_attribute` preserves whether `c@t` was explicitly present. An omitted OOXML type defaults to numeric storage; it is not evidence that a numeric value exists. `raw_value` describes the original `<v>` element, including its absence for inline strings. For shared strings it preserves the original `<v>` index. `source_text` separately retains the original flattened shared/inline string text, and `value` supplies a typed text projection. XML entities are decoded by XML parsing. Typed cell strings decode OOXML `_xHHHH_` sequences once, separately from `source_text`/`raw_value`. Escaped underscores are not decoded recursively; valid UTF-16 surrogate pairs become Unicode scalars, while malformed sequences and unpaired surrogates retain their spelling. Rich-text runs are decoded individually before concatenation, so an escape cannot be invented across run boundaries. Original formulas are never decoded as cell strings. Pivot-cache field projections described below decode their verified string attributes separately; other metadata escape contexts remain outside this decoding scope. Flattened `source_text` is separate from optional `stored.rich_text`, which retains ordered runs, text spans, phonetic annotations and supported native binary metadata. Comment `rich_text` uses the same structure. Run offsets count Unicode scalars; native phonetic indices preserve UTF-16 units. Decorative run properties and FONT sources are omitted.

| Original evidence | Representation |
| --- | --- |
| No cell record | No `Cell` exists at that address |
| Explicit blank/stub record | A `Cell` exists; raw scalar may be `missing`, with a typed `blank` when established |
| Literal empty string | `CellValue` is `{"type":"string","value":""}`; scalar element presence remains separate |
| Numeric zero | Raw scalar is `{"state":"text","text":"0"}`; numeric projection is `{"type":"number","value":0.0}` |
| Error | Original spelling remains in raw evidence and typed `{"type":"error","value":"#DIV/0!"}`; unknown error spellings receive diagnostics |
| Unsupported type or malformed scalar | Preserve the raw type/text and a typed `unsupported` projection or no projection, with coverage/diagnostics |
| Formula without `<v>` | Formula cache raw state `missing`, value null, freshness `unknown` |
| Formula with `<v/>` | Formula cache raw state `empty`; value null unless the storage type establishes a supported interpretation, such as an empty string |
| Formula with nonempty `<v>` | Formula cache raw state `text`, with its separately typed saved result when readable |

`RawValue` is exactly `{"state":"missing"}`, `{"state":"empty"}`, or `{"state":"text","text":"..."}`. These states describe element presence and payload before interpretation. `CellValue::Number` is a finite binary64 projection. The raw lexical scalar remains authoritative for precision-sensitive work, including very large integers, decimal rounding, and exponent spelling. Model serialization rejects nonfinite numbers instead of silently emitting null; readers retain their raw numeric evidence and diagnose unsupported projections.

Numeric `find` matching uses original raw text, rather than the binary64 projection. The response names `stored.raw_value` or `formula.cache.raw` as the matched field; numeric spelling is not normalized. Typed strings, errors, dates, and booleans keep their existing matching rules.

## Installation-relative workbook links

For ordinary external links, `target` retains the decoded path. The
legacy network-root compatibility form, encoded
with two leading separators, produces the same UNC target as the standard
network-volume form. Source diagnostics retain the original encoded identity.

`ExternalReference` can additionally contain `virtual_path`, with `base` equal to
`startup`, `alternate_startup`, or `library` and a decoded `relative_path`.
The installation-dependent base directory is not stored in the workbook, so
`target` remains null. `formula_index` is a canonical one-based position in this
workbook model's `external_references` array. It connects derived spellings such
as `[2]!WEEKNUM(B2,2)` or `'[2]Sheet'!$A$1` to the corresponding link even in paged
metadata. It is not the physical SUPBOOK index: `relationship_id` retains that
identity as `legacy-supbook-N`, including self/add-in entries omitted from the
exported list. Original encoded path strings remain in source diagnostics.

These additive fields are omitted when absent and default to absent when reading
older models. Numbered qualifiers describe derived formulas, not the author's
original spelling. BIFF8 names and verified sheet-reference layouts can use this
mapping; native Cell8 EXTERNNAME tokens still lack a verified layout. No directory
is guessed, link opened, UDF executed or cached result recalculated. Bracketed
path/sheet suffix forms and malformed path components remain unresolved.

## Formulas and saved results

BIFF8 references whose XTI explicitly marks both external sheet endpoints as
missing retain the known workbook qualifier and a `#REF` sheet marker in derived
expressions, for example `'[Book.xls]#REF'!$A$1`. A deleted cell/area token adds
its own `#REF!` operand. Stored tokens, external identities and caches remain
unchanged; this does not locate a missing sheet or repair a broken reference.
Unknown workbook identities, workbook-level `-2` scope, mixed sentinel endpoints
and native Cell8 missing-sheet semantics remain unresolved.

Deleted reference tokens preserve their saved operand class during binary
reconstruction. Reference-class `RefErr`/`AreaErr`, 3-D error references and
references through explicit missing-sheet XTIs can participate in bounded memory
unions/intersections/ranges while retaining `#REF!` text. Value/array-class
operands and scalar error constants do not acquire reference semantics. This
recovers the saved expression structure without repairing its broken references,
resolving a missing sheet, or evaluating the result.

Binary postfix formulas preserve an empty `formula.text` and `type_attribute: "binary_postfix"`; they do not invent an original infix spelling. Exact tokens and cache bytes remain in formula attributes and cell record evidence. Supported token sequences supply a separate `derived_expression` with its method, assumptions, and source citation. Evidence tables label this text as a derived binary formula and retain token/provenance details. `find --formulas` reports matches as `formula.derived_expression.value`, distinct from `formula.text`; read/inspect retain the original structured fields and recoverable text windows. Clean Markdown exports continue to use saved results. An undecoded token sequence remains visibly unavailable rather than supplying a fabricated expression.

Ordinary Cell8 and BIFF8 formula text preserves the order of both endpoints
of a saved local sheet span when each endpoint resolves to a known sheet.
For example, a saved `SUM('West:East'!A1)` keeps that order even when East
comes first in the workbook. The decoded expression accompanies the saved
result. Ordinary repeated Cell8 formulas also preserve both endpoint orders
when the initial local-link catalog supports the reference. Native table
sections require forward spans.

Cell8 memory annotations can wrap bounded reference expressions. Native cached
rectangles remain raw auxiliary evidence and never replace RPN operands;
`binary_formula_extra_bytes_used` records their consumed span. Invalid scopes
or truncated caches retain an expression diagnostic and the original saved
result.

The legacy function allowlist includes `GETPIVOTDATA` and `GET.CELL`, with
stored argument order and validated argument counts. These are inert derived
expressions; macro functions are never executed and saved results are never
recalculated.
Verified BIFF8 natural-language label/area pairs derive the explicitly saved
range rather than the label spelling. Original tokens and caches remain intact.

`formula.text` preserves the expression as stored, without adding `=` or rewriting shared-formula followers. `kind` is `normal`, `shared`, `array`, `data_table`, or `unknown`. `type_attribute`, original `reference`, optional parsed `range`, optional `shared_index`, and the complete observed formula attributes preserve metadata. A shared follower with empty text and `si="0"` retains empty text and index zero. Absent `si` remains null.

OOXML ordinary formulas, array formulas, and shared masters can have a
`derived_expression` of kind `ooxml_formula_expression`. Method
`ooxml_formula_xstring` decodes valid ST_Xstring escapes once and cites the
original cell. The saved XML text stays in `formula.text`. A literal escape
spelling remains literal after its leading underscore is decoded.

OOXML defined names decode valid ST_Xstring escapes in their `name` field.
The original attribute remains in `attributes.name`.

OOXML worksheet names decode complete ST_Xstring escapes once. The
`name_raw` field preserves the stored attribute when decoding changes it.
HanCell OOXML workbooks marked `appName="HCell"` use literal worksheet names.
Saved defined-name expressions keep their stored text in `definition`.
The range resolver decodes escapes in that text before reading its qualifier.

OOXML shared followers can carry a separate `derived_expression` of kind `shared_formula_expression`, with method `ooxml_shared_formula_a1_translation`, version `1`, and source citations for both master and follower. A unique master is selected by the sheet-local shared index; both cells must lie in its declared range. Relative A1 axes shift by the physical cell offset, while absolute axes, string literals, names and sheet qualifiers are retained. Cell ranges and ordinary whole-row/column ranges are supported. The translator compiles one template per group. It uses the master's decoded expression when available. Ranges are never enumerated. Derived text and provenance count against extraction limits.

The master also supplies the derivation when a follower retains its own nonempty text; that original text remains inspectable. Missing or duplicate masters, invalid ranges, structured references, ambiguous chained whole-axis ranges, unrecognized lexical syntax and shifts outside the worksheet grid remain unresolved. Unsupported translation is diagnosed without publishing a partial expression. This is lexical reconstruction, not formula-grammar validation, evaluation or a claim about cache freshness. Evidence tables label the derivation and retain the complete original formula record and provenance; clean Markdown still uses saved results.

Shared-formula group checks run after all sheet cells are read, so followers may precede their anchor. Missing or ambiguous anchors, followers outside declared ranges, missing anchor metadata, and array anchors outside their ranges receive source-cited warning diagnostics and partial formula-metadata coverage. Original text, attributes, ranges, indices, and cached results are retained. These checks do not parse expressions or detect calculation cycles.

Every observed formula has a `cache` with raw presence, optional typed value, and freshness. Extracted saved results always use freshness `unknown`. `independently_verified` is reserved for a future adapter or caller that can supply independent evidence; successful parsing and workbook calculation properties do not establish freshness. A formula's stored scalar and its cache may repeat the same raw lexical evidence; this duplication is intentional and counts against retained-text limits. Its typed result belongs in `formula.cache.value`.

Table `FormulaView::SavedValues` selects these existing caches for visible formula-cell values. It does not populate `derived_expression`, evaluate formulas, replace the canonical `Formula`, or change cache freshness. Numeric results retain raw lexical spelling unless the table date projection below applies; errors have a `[saved error]` label, and missing/present-empty and unsupported/uninterpreted states remain explicit. The original `Formula` record remains available in the document's cited details or notes.

Optional `Workbook.calculation_properties` contains `source_part` and the complete observed `calcPr` attribute map. Values remain lexical strings, including unknown attributes; schema defaults are not applied and settings are not executed. The field is omitted when no root-level calculation properties were observed, and older model JSON without the field deserializes as absent. `calculation_properties` coverage distinguishes extracted attributes, absent properties, and inventoried properties outside the supported extraction context.

`Workbook.binary_recalculation_ids` retains physical workbook-global BIFF8/Cell8
calculation identifiers in source order, including duplicates. Each item has
`kind` (`biff_recalc_id` or `hancell_calc_id`), an unsigned `identifier`, and
`source` with stream name, physical offset, record ID and complete `raw_hex`
(including the header). These are distinct identifier namespaces; no effective
value, recalculation policy or cache freshness is inferred. Empty collections
are omitted and older JSON defaults to empty. Binary records do not populate
the lexical OOXML `calculation_properties` map.

Bounded inspect/read metadata exposes `binary_recalculation_id` items with
`record_index` and document provenance. The workbook summary includes
`binary_recalculation_id_count` when nonzero. This metadata addition requires
prior inspect/read cursors to restart; the current binding is listed above.
Find cursors are unchanged by this feature.

## Formatting, dates, structure, and metadata

Optional `Sheet.binary_auto_filter_records` retains BIFF8/Cell8 filter records
in physical order, with `context`, `kind`, full binary `source`, optional
`column_index`/`column_count`/`flags`, `operands`, optional native
`criterion_type`/`text`/`text_flags`, and `trailing_bytes_hex`. Empty collections
are omitted and older models default to empty. Each operand retains
`value_type`, `comparison_code`, optional scalar `value`/`text_flags`, and its
ten source bytes as `raw_hex`. Top N operands are undefined and stay only in
the complete record source. The physical `column_index` is relative to the
saved filter range. Query kind `binary_auto_filter_record` adds `record_index`
and remains unanchored sheet metadata. Criteria never change stored cells or
row visibility.

Optional `Sheet.binary_worksheet_auto_filter` links a verified worksheet
filter to its saved `range`. `defined_name_index` addresses the workbook's
defined names, and `defined_name_source` retains the physical built-in
`_FilterDatabase` record. `info_record_index` and each criterion's `record_index`
address the sheet's `binary_auto_filter_records`. Each criterion also gives its
one-based `worksheet_column`. The link requires a unique sheet-local built-in
name with a single absolute area on the same sheet, a matching column count,
and consistent worksheet criterion indexes. Ambiguous, external, custom-view,
and table records do not establish a worksheet link. Older models omit the field.
`inspect` and metadata-bearing `read` emit `binary_worksheet_auto_filter` with
the saved range as its source. A disjoint range read omits the linked info and
criteria. The canonical physical records remain available.

BIFF8 and Cell8 worksheet `0x009e` records and native Cell8 table `0xb008`
records with the Top N flag expose optional `native_top_n`. This field holds
the saved `direction` (`top` or `bottom`), `unit` (`items` or `percent`), and
`quantity` (a nine-bit integer from 0 to 511). Other records omit the field.
Older JSON defaults the field to absent. The values describe the request
as stored, including out-of-range quantities. For native table filters,
the saved percentage flag identifies the request and the inspected loader
drops that bit. The reader retains the raw flags and undefined operand bytes.
Each object consumes one metadata item and adds zero owned text bytes.
The projection participates in inspect and read metadata continuation binding.

Native filter records additionally expose optional `native_table_context` with
method `unique_finalized_native_table_dispatch_v1`, `status`, nullable
`association_index` and nullable `latest_reference_record_index`. Ordinary
worksheet filters omit this object; older JSON defaults it to absent. Status
`linked` identifies the preceding uniquely linked entry in the same sheet's
`native_table_associations`. Status `unresolved_reference` retains the association
that introduced uncertainty. Status `no_reference` has no such basis. The latest
reference index addresses `Sheet.native_table_records` independently: a zero-ID
reference updates this index while preserving the entire preceding context.
Other unresolved references withhold a table until a later linked reference.
Worksheet boundaries reset context; B006 is transparent.

This object describes selected table dispatch context only. It does not prove
filter existence, accepted criteria, final filter ownership, matching results
or an effective range. Criteria can have known context without a prior B007 in
the worksheet. Prior inspect/read cursors require restart for this metadata
addition; find cursors remain compatible.

Optional `Workbook.native_table_records` and `Sheet.native_table_records`
preserve physical Cell8 table evidence in source order. Each record has `kind`,
`source`, optional `range`/`table_id`, positional `fields`/`strings`, optional
raw `flags`, and `opaque_tail_hex`. Empty collections are omitted and default
to empty for older JSON. Archive null markers remain distinct from empty strings.
Global definitions remain document evidence; sheet references retain only
their explicit IDs. Query kind `native_table_record` adds `record_index`
within its collection and supports ordinary field windows.

Definitions and columns expose optional `definition_properties` and
`column_properties` for content fields. Only their first three content strings
are decoded; subsequent decorative names are framed and skipped. Full source
records and positional integers remain opaque evidence. No table-style record,
style label or named DXF reference is projected.

`definition_properties.source_type` optionally names the saved `table_type_code`:
0 is `range`, 1 is `web_provider_list`, 2 is `xml_mapper`, and 3 is
`external_data_query`. These are native saved source roles established through
a shared XLS SourceType field, distinct from XML table-type ordinals. Unknown
codes retain their full raw integer and omit this annotation. Older JSON defaults
to absence without recomputing it. The annotation requires only the supported
Cell8 B005 definition layout, not a successful table association; it adds no
source refresh, connection validation, query execution or effective table state.
Raw fields, source bytes and existing budget charges remain unchanged.

`column_properties.totals_row_function` optionally names the saved
`totals_row_function_code`. Codes 0 through 9 map to `none`, `average`, `count`,
`count_numbers`, `maximum`, `minimum`, `sum`, `standard_deviation`, `variance`,
and `custom`. The full raw `u32` remains unchanged. Unknown codes omit the label;
older serialized models default to absence without inferring it. These are
saved enum meanings, not evaluated totals or reconstructed formulas.

Column records can also expose `formula_evidence`: a framing `status`
(`complete`, `unsupported`, or `truncated`), ordered `sections`,
`unparsed_tail_hex`, and an optional diagnostic `detail`. Each section retains
the zero-based column `flag_bit`, record-payload `payload_offset`, original
formula `flags`, `tokens_hex`, and `extra_hex`. The full `opaque_tail_hex` and
raw record remain unchanged. A section is committed only when its entire
token-driven auxiliary span is bounded; an unresolved section and all following
bytes remain in the unparsed tail. Unknown column bits prevent complete status.
Complete framing does not imply valid RPN, an expression, a cell origin, or
an effective calculated column. The optional field defaults to absent for
older JSON. A fully bounded section for column flag bit 1 can additionally
have `role: "custom_totals"` when the full native totals-function code is exactly
9. This names the saved section's verified role only; it does not supply an
expression, origin, or effective worksheet formula. Bit 0 and other codes have
no role label. Older serialized sections default to no role.

Selected native extended labels additionally support explicit import text.
Physical cell/group expressions use `cell8_native_import_token_decode`, version
1, with an assumption distinguishing converted ranges/errors from authored syntax
and calculation. NAME attributes use that `expression_origin` plus
`native_import_assumption`; repeated cells retain the assumption and physical
source chain. Table sections use `cell8_unbound_native_import_v1` for this
conversion.
Raw records, tokens and caches are unchanged, and clean exports still show saved
results. This does not establish table binding or repeated group membership.

Saved subtype-25 structured-reference errors additionally use
`cell8_structured_reference_error_token_decode` for physical cells, with an
assumption identifying the saved error flag and verified self-book link. Table
sections use `cell8_unbound_structured_error_v1`. Repeated text retains the
assumption and physical source chain. This emits `#REF!` without resolving table
ownership, names or ranges. Mixed compact-label expressions keep the import
method and both applicable cell assumptions.

A completely framed section can also carry `token_expression` with
`method: "cell8_unbound_a1_tokens_v18"` and `value`. This reconstructs inert
token text: literals, scalar operators, parentheses, omitted arguments, native
arrays, supported built-in calls, SUM attributes and ordinary
Ref/Area operands with their saved coordinates and dollar flags, plus supported
Range, Isect and Union compositions. Reference operators require reference-syntax
endpoints and grouping consistent with the reviewed native formatter. Direct
Union call arguments require saved parentheses. These coordinates
have no resolved worksheet binding and are never rebased. It supplies no formula
origin or evaluation result. Ordinary Name operands additionally require the
initial physical NAME catalog and every global table-formula wrapper to pass
explicit import profiles. Target provenance, full index 1..65535, flags, built-in
identifier and saved scope are checked; definitions are not evaluated or substituted.
Table imports admit exact noncontrol attribute masks 01/10/20/21/40/41;
each contributes four converted bytes and no auxiliary data. Invalid spacing
data can withhold its own text while leaving another catalog-dependent section
eligible. Noncontrol imports retain their effects-only profile. Imports with
IF/CHOOSE/SKIP additionally require complete control regions, isolated operand
floors, known fixed-call counts, exact targets and native conversion limits.
A stack-count pass supplies events to the shared control validator without
resolving names or evaluating values. NAME definitions use separately checked attribute/control, array, memory and
loaded-NameX conversion profiles. A failed catalog profile withholds named
expressions without disabling name-free text.
Local Ref3D/Area3D operands additionally require the complete initial local-link
profile: exact all-self SUPBOOK/XTI envelopes before NAME, supported sheets,
bounded builtin visitors, safe global archive/import records and a valid physical
target. Saved sheet names/spans and dollar flags are rendered without rebasing;
this does not locate the table itself. Name and 3-D operands are never
reference-operator endpoints; Name is never a named-function callee. Literal
self-book NameX also requires each global column's NameX links/supporting books
to be loaded before that column. It uses the low NAME word and saved NAME scope,
retains the upper word as raw evidence, explicitly qualifies labels and rejects
the U+0001 expansion marker. It cannot become a reference-operator endpoint or
named-function callee. NameX in NAME definitions requires its independently verified loaded XTI context. RefErr/AreaErr
render as `#REF!`; local RefErr3D/AreaErr3D retain an eligible saved sheet prefix.
Reserved error payload coordinates remain raw and do not select the error text.
RefN/AreaN are supported only when all coordinate flags are absolute and the
coordinates fit the native grid. Error/offset-family operands are not reference
operator endpoints. Relative offsets, external/add-in names,
general structured references, group tokens, unsupported attribute masks, named
functions and macro commands remain unsupported. Verified memory annotations
retain their bounded conversion and reference-operator checks. On failure the expression is absent and
`token_expression_issue` explains why; framing status is independent. Wrapper
flags do not establish an effective formula role or prevent this text projection.
Exact noncontrol attributes 01/10/20/21/40/41 and structurally validated
IF/CHOOSE/SKIP regions are supported; spacing annotations add no decorative
text. Control regions require valid saved boundaries, isolated branch operands,
matching terminal calls and checked native conversion limits. Arrays count as
13 converted token bytes, with auxiliary values separate. The initial NAME/link
import profile independently validates supported array/memory auxiliary payloads
and control structures. Table imports additionally admit saved subtype-25 errors;
NAME definitions exclude all extended labels. Other extended tokens and named
calls remain excluded. A failed import profile withholds catalog-dependent text
even when another section uses only a plain Name.
Both fields default to absence in older JSON, preserve the original tokens and
are available through normal query windows.

Optional `Sheet.native_table_associations` separately derives saved ID matches.
Each item has `method`, `status`, `table_id`, `reference_record_index`,
`definition_record_indices`, `column_record_indices`,
`end_record_indices`, and optional `range`. The reference index addresses the
sheet's physical collection; all other indices address the workbook collection.
Only a nonzero ID with one definition, one terminator and a column count equal
to its range width receives `status: "linked"` and a worksheet range. Other
statuses explain the unresolved condition. This does not reproduce effective
ownership, name registration, formulas or styles. Query kind
`native_table_association` adds `association_index`, uses a verified range when
available, and supports field windows.

Pivot evidence omits visual AutoFormat presets, named styles, font/color flags,
formatting/conditional-formatting/PivotChart-format subtrees and their decoded
binary auxiliary fields. Explicit number-format IDs and OLAP server format
indices remain, as do captions, cache values, filters, grouping and layout
references. Opaque binary source records retain their original bytes.

Global `styles.number_formats` retains meaningful numeric formats. Definitions preserve original IDs, original `format_code`, optional separately decoded code, and source part. `styles.cell_formats` preserve `cellXfs` indices, declared number-format references, `apply_number_format`, `xf_id`, and original number-format attributes. `styles.cell_style_formats` separately preserve base `cellStyleXfs` records, indexed within that base table; a cell-format `xf_id` refers to this table. `cell.style` retains the direct style/number-format reference and referenced code where available, with a custom, built-in, or unresolved origin. These raw fields remain unchanged. Optional `effective_number_format` identifies the selected cellXfs index, source (`cell`, `row`, `column`, or `default`), inherited base index, resolved number-format ID/code/origin. Precedence is explicit cell style, enabled row style, column style, then cellXfs 0. A row style requires `customFormat=true`; omitted `s` then selects index 0. An explicitly disabled cellXf number format inherits its base format; a missing direct format can also inherit unless the cellXf explicitly requests its own format. Conflicting nonzero formats with omitted application flags, invalid references, and conflicting overlapping column styles remain unresolved and diagnosed. This resolves number formats only, not fonts, fills, conditional formatting, or native layout. Normalized date rendering can use the resolved format. The reader selects one supported markup-compatibility branch in document order; it does not count both Choice and Fallback as styles. Declared style counts are not authoritative.

Numeric dates keep their original serials. Workbook `date_system` is `excel1900`,
`excel1904`, `gregorian1900`, or `unknown`. The Strict SpreadsheetML workbook root
with explicit unqualified `conformance="strict"` uses `gregorian1900` when
`date1904` is absent or false. A true `date1904` selects `excel1904`. The original
`date1904` spelling is stored in `date_system_attribute`. Rust consumers that
match `DateSystem` exhaustively need to handle `DateSystem::Gregorian1900`.
JSON clients that accept only the former values need to add `gregorian1900`
before reading evidence from these workbooks.

A number format suggesting dates, durations, percentages, currency, or leading zeros remains formatting metadata. Generated date/display interpretations belong in `derived`; they state date-system, locale, serial-60, precision, normalization, and timezone assumptions as applicable. Dates are not automatically forced into zoned timestamps. Table rendering may emit normalized ISO dates for recognized direct calendar-date formats, with the original serial and date system in HTML details or Markdown annotations. This is a presentation-only interpretation; it does not mutate canonical values or populate canonical `derived` records. Generated display text must identify its generator and must not claim exact HanCell display fidelity.

Merged ranges retain their top-left anchors. Merges never create or propagate stored cell values. Rows and columns retain their source intervals, visibility, grouping, number-format references and nondecorative original attributes. Display heights/widths, automatic sizing and thick-edge sizing attributes are omitted, including their generic XML projections. Opaque binary source bytes remain unchanged. Sheet visibility distinguishes visible, hidden, and very hidden. Scoped names preserve their full definitions, hidden flag, attributes, and any independently resolved source ranges; unresolved local-sheet scope remains explicit. External references retain relationship/target/part evidence and are never fetched. Hyperlinks retain target, internal location, display text, tooltip, relationship ID, and the source range. Comment text remains attached to a real stored cell when one exists; otherwise `sheet.unattached_comments` preserves its target address and text without fabricating a cell.

Unsigned integer, boolean, finite floating-point, and count attributes accept surrounding XML whitespace (space, tab, CR, and LF) during interpretation. Their retained original attribute spelling remains unchanged. This normalization does not trim raw cell values, saved caches, formula expressions, names, or producer text.

## Source references and extraction coverage

`SourceRef` has the shape `{"file_hash":"<64 lowercase hex>","sheet_id":"sheet:1","range":"B6:F24"}`. File hashes are SHA-256 of original input bytes, validated on construction and deserialization. The sheet ID is independent of the display name. Repeated extraction of unchanged bytes retains the same identity. A cell citation is a one-cell range. `SourceRef::citation()` renders `sha256:<hash>!<sheet_id>!<range>`; separators in a sheet ID are percent-escaped. A result from changed input must use its new hash, even when the filename and cells appear unchanged.

`extraction_status` is `complete_for_supported_scope`, `partial`, `unsupported`, or `failed`. Feature `coverage` is `extracted`, `present_but_unsupported`, `not_present`, or `unverified`, and carries affected parts/sheet IDs when known. `not_present` is used only after a relevant absence check. Coverage describes extraction evidence independently of request-specific clipping. Package inventory and relevant relationships/extensions are inspected separately from stored cells; an ordinary workbook main content type is not proof that macros or unsupported features are absent.

Calculation-chain presence is inventoried from paths, standard relationships, content types, and namespace-correct XML roots. It is unsupported feature evidence, not formula evaluation or a cache-freshness guarantee. A calculation chain's `c` elements do not count as worksheet cell evidence. Per-part coverage includes features found through relationships as well as the part itself, so corrected coverage records may differ without changing the underlying stored cell values.

Diagnostics identify a stable code, severity, message, affected package part where known, and source range when applicable. Derived values must have nonempty supporting source ranges, a method, and assumptions sufficient to distinguish evidence from inference. Source hashes in derived provenance must match the underlying document. These semantic invariants are the responsibility of the producing reader; the schema's serde implementation validates scalar hashes/coordinates but is not a general workbook validator.

## Bounded agent responses

The request layer exposes inspect, find, read, and charts separately from canonical extraction. Every response reports its operation, source file hash, hidden-content inclusion policy, extraction status/coverage, and independent request response status (`complete` or `truncated`). `complete` means the requested response scope is complete for the extracted evidence; it does not establish complete workbook support.

Inspection pages sheet inventories and bounded label previews. Search order is deterministic by original sheet order, row, column, then matched field. Range reads emit requested stored cells first, then relevant workbook/sheet metadata, preserving merges, visibility, comments, hyperlinks, and named definitions. Follow continuation to recover the full response. Hidden sheets, rows, and columns are included or excluded according to the reported policy. A range selection does not silently replace absent coordinates with cells or fill merged headers.

Inspect requests with `preview_cells > 0` require `options.text_limit <= Limits.max_preview_chars`, in addition to the ordinary content-window ceiling. Violations return `invalid_limit`; previews are not silently shortened to a different requested limit. `preview_cells: 0` permits metadata-only inspection even with a zero preview-character ceiling. Read/find requests are independent of that preview ceiling.

The current envelope uses `schema_version: "untack.query.v1"`, `operation`, `file_hash`, `extraction_status`, `coverage`, `include_hidden`, `response_status`, `total_items`, `start_index`, `items`, and `continuation`. The coverage overview counts records with `extracted`, `present_but_unsupported`, `not_present`, and `unverified` status. It sets `details_operation` to `inspect --charts` for chart queries and chart-enabled inspection, and to `inspect` for ordinary queries. Detailed feature coverage is paginated as inspect or read items. Each item has a `kind`, source locator, and bounded `data`. A source locator always has a hash. Sheet IDs and ranges are optional for package and workbook metadata. Cell and range citations use the stricter `SourceRef` described above.

Opt-in annotation search emits `annotation_match` items after cell matches on
each sheet. `data.kind` identifies a comment, threaded comment, or drawing
paragraph. `data.text` is the saved text, subject to field windows. The match
retains the source part and saved address or anchor when available. Unanchored
annotations have a sheet citation without a cell range.

The `formula-caches` operation emits one `formula_cache` item per selected
formula cell in worksheet order, then row and column order. Each `source`
cites the original workbook hash, sheet ID, and exact cell. `data.state`
classifies the original cache as `missing`, `empty`, `error`, or `value`.
The item keeps the canonical `CachedResult` fields under `data.cache`.
Missing and empty raw values determine their state before typed values are
considered. A nonempty cache is `error` when its typed value is an error and
`value` otherwise. Ordinary query windows apply to cache fields. Continuations
bind the state filter and sheet selector.

The `charts` operation emits one `chart` item per extracted chart in workbook
sheet order and saved chart order within the sheet. Each item's `source` has
the original file hash and sheet ID. When there is a saved cell anchor,
`source.range` and `data.anchor` give the same exact range. Otherwise
`source.range` is omitted and `data.anchor` is null. The remaining `data`
fields follow the canonical chart model, including `source_part` and
`source_offset`. Ordinary text and array windows apply to titles, series, and
points. Continuations bind the sheet selector, including the selector type,
and all window options. The CLI enables chart extraction for this operation.

Continuation is hex-encoded JSON containing version 1, original file hash, SHA-256 of the entire request except the continuation itself, and next deterministic item index. It binds the operation, filter/range/query/hidden policy, and all text/collection-window options. Read requests additionally bind their cells-first ordering revision; continuations from the preceding metadata-first order are rejected as `changed_request`. Applying continuation to changed input or a different request is an error, rather than a new page with an old citation identity. A page limit bounds returned items; the output-byte limit bounds the entire serialized response, including metadata, windows, continuation, and trailing newline. An output budget too small for a usable envelope is an explicit limit error, never a truncated page that cannot advance.

Read requests that exclude hidden content and include metadata bind the hyperlink
visibility rule. Older continuations for those requests return `changed_request`.
Repeat the request without a continuation token.

Very long content is returned as bounded text windows. Each window records an RFC 6901 field `path`, `original_path`, Unicode-scalar `offset`, `total_chars`, `returned_chars`, `complete`, and optional `next_offset`; the item provides the source locator. Text windows never split UTF-8 code points. Source IDs/hashes/ranges and semantic tags remain exact, including references inside provenance/name/context arrays. Large nested vectors use `array_windows` with `total_items`/`returned_items`; XML attribute maps and arbitrary derived JSON maps use `object_windows` with `total_entries`/`returned_entries`. Both also have `path`, `original_path`, `offset`, `complete`, and `next_offset`. Object entries use lexical key order. `path` points into returned data; `original_path` identifies the original field before any containing array was sliced. Raw text, interpreted text, formula text, caches, comments, hyperlinks, names, and other clipped metadata remain recoverable by repeating the operation with the indicated offsets/limits. Array/object windows default to 32 elements/entries; their requested limits cannot exceed the configured response-item ceiling.

For cell text, use `read --sheet <id> --range <address> --text-offset <next_offset> --text-limit <size> --expected-file-hash <original_hash>`. For flat arrays/maps use analogous array-offset/limit or object-offset/limit options. Repeat `--window-offset '/original/path=N'` to set individual text, array, or object offsets by `original_path`. The corresponding library option is `window_offsets: BTreeMap<String,u64>`. Text overrides count Unicode scalar values and take precedence over `text_offset`, including at `0`. Any nonzero text/collection offset requires an expected original hash; a mismatch reports changed input. Repeat the original operation with the new window offset and restart item pagination. Changing window options invalidates old page tokens. Response clipping must not modify the canonical stored workbook model. Canonical `extract` either writes its complete representation under the output budget or fails explicitly; it must not emit shortened JSON as if it were canonical extraction.

`ReadRequest.cells_only` defaults to false and is omitted from default request serialization, preserving existing default-read continuation identity. When true, `QueryResponse.read_scope` carries `cells_only`, `sheet_id`, `range`, `sheet_visibility`, `date_system` and `metadata_operation`; only cell items are returned. Metadata detail recovery uses ordinary read or inspect. The optional scope is omitted otherwise and counts against the exact byte budget. Continuations bind the cells-only choice.

The concrete response field names and CLI retrieval syntax are documented in [CLI.md](CLI.md). The budgets and enforcement boundary are documented in [LIMITS.md](LIMITS.md).

## Sheet inventory and table file receipts

The CLI's picture listing uses `schema_version: "untack.images.v1"`, `operation: "images"`, `file_hash`, `extraction_status`, `include_hidden`, optional `output_dir` and `images`. Each image is its `Sheet.images` record plus `sheet_id` and `sheet_name`, and, with `--output-dir`, either `saved_path` or `error`. `inspect` and `read` emit one `image` item per picture; workbooks with pictures bind a separate continuation revision, so earlier tokens for those workbooks restart.

Opt-in picture passages have `kind: "picture"`, `image_id`, `source_part`,
optional saved `anchor`, and the usual sheet, workbook, visibility, and
fragment metadata. `text_field` identifies the saved `name` or `description`
in `text`. The passage identifies the stored picture without carrying its bytes.

The CLI's complete sheet inventory uses `schema_version: "untack.sheets.v1"`, `operation: "sheets"`, `file_hash`, `extraction_status`, the same bounded `coverage` overview, `include_hidden`, `response_status: "complete"`, and `sheets`. Each sheet has `id`, `name`, `order`, `visibility`, nullable `declared_bounds` and `observed_bounds`, `stored_cell_count`, and `merged_range_count`. Counts include all stored records on listed sheets, even in hidden rows/columns. Sheet order is original order with ID as the tie-breaker. The inventory is complete for the selected sheets or fails the output budget. An optional nonempty `name_contains` field records the literal saved-name filter. The filter determines which summaries are listed while the source hash and extraction coverage still describe the workbook.

Paged sheet inventories use `schema_version: "untack.sheets.page.v1"` and add `total_items`, `start_index`, and `continuation`. Totals and indexes count the summaries selected by the visibility and name filters. The cursor binds those filters and the page size. Individual summaries have no text windows.

`read-table` retains its existing Markdown/HTML JSON envelopes by default. With `--output PATH`, the CLI saves only the rendered document and emits a receipt with `source` (`SourceRef`), `extraction_status`, `complete_for_requested_range`, `format` (`markdown` or `html`), `output_path`, and `bytes` (the saved UTF-8 document length). For direct output, the rendered document and receipt are each bounded before writing; no unused full envelope is constructed. Exit `2` still denotes partial extraction even when the file is saved and the requested range is complete.

Both table response structs have a serde-defaulted `formula_view: FormulaView`, with variants `Evidence` and `SavedValues`. The field is omitted from default evidence-view serialization; `--formula-view saved-values` adds `formula_view: "saved_values"` to the table envelope and the export receipt. This optional presentation field leaves the canonical workbook schema unchanged. Saved-values HTML embeds complete original formula records in collapsed details at the cited cell; Markdown appends per-formula cited records. Displayed result text and the serialized formula record share the cell budget, and their escaped document representation counts against the complete output budget.

Standalone Markdown and HTML state extraction status and sheet visibility, disambiguate literal textual values from generated state markers, and retain non-normal formula kind/shared index/reference metadata. Those changes affect rendered text and byte counts; the canonical cell model and default table envelope shape remain unchanged. See [TABLES.md](TABLES.md) for merge geometry and evidence-view limitations.

Rust API note: `Cell.formula` is now `Option<Box<Formula>>`, reducing storage for non-formula cells. JSON formula structure is unchanged. Library callers constructing cells use `Some(Box::new(formula))`; `as_deref()` yields `Option<&Formula>`.


Table envelopes and export receipts now include a serde-defaulted `presentation` object: `date_display` (currently `normalized_calendar_where_supported`), `normalized_date_cells`, `rendered_merges`, `covered_stored_cells`, `original_formula_records`, and `formulas_evaluated` (false). Counts describe the actual rendered range; the date count includes explicit serial-60 markers and excludes covered cells retained only as original evidence. Receipts also include `saved: true` and `exit_status_reason` (`partial_workbook_extraction` or `complete`).

Table discovery method `sparse_header_panels_v2` adds serde-defaulted candidate fields `preview_range: Option<SourceRef>`, `preview_omitted_stored_cells`, and `preview_omitted_formulas`. The preview encloses nonempty saved values and complete intersecting merges; the original full `source` remains available. Header suggestions cite the label first and supporting evidence afterward. These additions do not change the canonical workbook JSON.

## Compact content projection

`content::extract_path` and `content::extract_bytes` return `ContentWorkbook`, whose `.workbook()` is a content projection rather than canonical evidence. Safe empty records may be omitted while source identity and retained scalar/cache distinctions are preserved. The extractor backend and coverage identify this projection. Use the ordinary `extract` module when explicit blank record existence matters. `.report()` supplies backend selection, per-sheet fallback reasons, omitted-blank counts, value counters and stage timings separately from clean Markdown. Legacy content uses the native canonical binary model.

Those existing entry points retain OOXML shared-expression reconstruction.
`content::extract_saved_values_path` and `content::extract_saved_values_bytes`
provide a separate projection that skips it, including translation-only
diagnostics. Original formulas, caches and formula-metadata validation remain;
OOXML report/model backend names end in `-saved-values`. The corresponding
`password::extract_saved_values_path` and `password::extract_saved_values_bytes`
return a projected `Workbook` after in-memory decryption, with all citations
rebound to the original encrypted input. CLI `export` uses these entry points.
Legacy readers retain their existing behavior. Canonical APIs, serialized
fields and cursor bindings are unchanged.


Table method `sparse_header_panels_v4` retains the v3 fields. Vertical labels cite the adjacent supporting value in the same row. A second consecutive record in an aligned data column breaks a tentative alternating panel. Header roles and candidate boundaries remain derived suggestions. The JSON-lines session transport reuses ordinary query/sheet schemas against one immutable original-file hash; it does not introduce a new canonical model or cache format.

## Pivot-cache field text

OOXML `PivotCacheField.decoded_attributes` is an optional sparse map of one-pass
ST_Xstring projections for the unqualified `name`, `caption`, `formula` and
`propertyName` attributes. It contains only attributes whose decoded text differs
from their source spelling. Original `name`, `caption`, `formula` and `attributes`
remain unchanged. Read the projection when present and the original attribute
otherwise; absent attributes remain absent and present-empty attributes remain
empty. The map is omitted when empty and defaults to empty when reading older
JSON models. This is a retained evidence field, not formula evaluation.

Escaped underscores are processed once, valid surrogate pairs become Unicode
scalars, and invalid sequences/unpaired surrogates retain their spelling. A map
entry can therefore contain both decoded characters and an uninterpreted suffix.
Its keys and values consume the retained-text budget. Ordinary attributes do not
allocate duplicate decoded strings. Unknown attributes, qualified lookalikes,
other pivot elements and unselected XML branches are not decoded by this feature.
Raw escape-context counts retain the partial-coverage diagnostic wherever any
such context remains unsupported; fully handled cache-field attributes alone no
longer trigger that diagnostic. This does not claim pivot refresh or aggregation.

Inspect/read include the map in the existing `pivot_cache_field` item and retain
its cache/field identity and existing pagination order. Their request bindings add
`pivot_text: cache_field_xstring_v1`, requiring older continuations to restart
because bounded projections can change. Find searches worksheet content, so its
binding and matches are unchanged. Clean content export still uses saved cells.

### Generic XML presentation cleanup

Known SpreadsheetML font/fill/border/alignment and tab-color nodes are omitted
from generic evidence, as are XF font/fill/border references and their visual
application flags. Numeric-format references, protection and foreign names
remain. DrawingML generic evidence omits text-box/group presentation, bullet
font/color/size properties, paragraph spacing/tab stops and visual paragraph
attributes. Saved paragraph text, bullet characters and numbering markers,
list levels and reading direction remain. Mixed-text offsets count retained
children; original source-element indices still identify the saved XML.
This projection covers the recognized strict and pre-release namespaces. It
retains saved list metadata without inferring the applied appearance or layout.
