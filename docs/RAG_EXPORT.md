# Content export and HTML view — 2026-10-16

`untack export input.cell --output output.md` now produces concise Markdown for retrieval and agent reading. `untack view input.cell --sheet NAME --range A1:J30 --output output.html` selects the existing HTML saved-values presentation. The previous `read-table` evidence interface remains available.

The content export retains sheet names, original text, numeric precision, zero/false values, saved formula results, errors, comments, hyperlinks and DrawingML shape text. It removes generated coordinates, provenance, formula expressions, cache details and empty-cell markers. Completely empty axes are removed; merged spans are remapped to the retained grid, and populated values beneath merge anchors are retained. Merged and ambiguous/headerless tables use HTML within Markdown; suitable ordinary tables use Markdown, and one-column content uses paragraphs. Export limits fail without truncating content or replacing an existing output.

New DrawingML support extracts text from worksheet shapes and groups, including runs, fields, line breaks and paragraph boundaries. This restores Korean instructions and button captions previously omitted from the largest workbook. Its drawing graphics and macros remain unsupported; text extraction does not execute controls. Content exports also support conservative clock-time and elapsed-duration formats, including the workbook's `h:mm;@` values: `0.375` becomes `09:00`, and `0.58333333333333337` becomes `14:00`. Existing canonical values remain intact.

The largest workbook contains 371 formulas, all with saved caches. Its 89 saved empty strings remain empty. Four `#NAME?` results refer to undefined workbook names, and one formula contains a broken `#REF!` reference. These are source workbook errors and remain visible; the exporter does not fabricate replacements. On other inputs, a formula lacking a saved result is marked `[Result unavailable]`. This change does not add a formula calculation engine or general native formatting support.

## Reviewed artifacts

- `largest-workbook.md`: **54,215 bytes**, reduced from 495,527 bytes in the preceding evidence export.
- `largest-workbook.html`: refreshed 29-sheet offline viewer, now including drawing text and a link to download the Markdown.

An independent subagent audited the final Markdown against original ZIP/XML, accounting for supported date/time presentation. It verified **1,022/1,022 populated cells** across **29 sheets**, including repeated values, numeric zero, multiline text, cached errors and both populated cells beneath merged regions. All **16 drawing text runs** are present. All **28 HTML tables** have valid spans and no completely empty rows or columns. The HTML view includes the six drawing shapes as 12 paragraphs. Formula metadata, source labels and generated coordinates are absent from the content export.

The Markdown SHA-256 is `caadca275fbf0fcf583a1692aac8f4041ee4573ead819f438bb697cf59f0d030`. Independent census/audit scripts and reports are under ignored `data/rag-export-review/`. This verifies the known textual content in this workbook; it does not claim preservation of native graphics, executable controls or all possible document features.

## Validation

All **238 workspace tests** and both private-input tests pass. Release validation passes **21 fixtures**, **526 independent XML facts**, **16 workflows**, **13 stress scenarios**, and all **174 corpus files**. New regressions cover clean output, zero/false values, precise numeric spellings, absent/empty formula caches, merged covered values, span compaction, content escaping, comments/links, resource ceilings, atomic output failure, HTML view compatibility, drawing extraction and time formatting.

The installed executable is `$HOME/.local/bin/hancell`, SHA-256 `6192e9a96f4bde7d0327bb492ee652f6b20aac7e5f16cda6f0979f72e1f46c4b`. The user's earlier `heritage.md`, `workbook.json` and `report.html` remain unchanged. Machine-readable identities, audit evidence and final validation are recorded in [RAG_EXPORT_RESULTS.json](RAG_EXPORT_RESULTS.json).

The new content-only command also successfully exported all **174/174 genuine corpus workbooks** with default limits. Per-file exit status, document size and content hashes are retained in the results. This corpus run verifies successful bounded export; the detailed independent value/layout audit above applies to the largest workbook.
