# Compact Markdown export — 2026-10-20

Unmerged tables now use Markdown pipes even when their first row cannot serve
as a textual header. An empty header keeps all saved rows in the body without
inventing labels. Merged tables still use HTML to preserve spans and covered
values. Markdown punctuation uses backslash escapes instead of numeric entities.
Both `1.` and `1)` list markers are escaped when they begin literal text.

The public runner (`python3 scripts/check_project.py`) passed 691 Rust tests,
22 Python tests, fixture checks, and maintained-document links; 17 private Rust
tests were skipped. Regression cases cover numeric and incomplete first rows,
empty slots, formula caches, literal markup, merged values, and output limits.

## Original workbook comparison

All 17 available spreadsheet inputs in `fixtures/acquisition.json` were exported
using the retained baseline release and the new release. Their combined UTF-8
size fell from 810,108 to 659,003 bytes (18.65%). Examples:

| Input | Before bytes | After bytes |
| --- | ---: | ---: |
| 2048 | 8,869 | 3,995 |
| government-contract | 641,873 | 512,774 |
| legacy-fd446c1a | 49,617 | 34,124 |

A separate check of the large school workbook used by the earlier RAG export
report reduced 54,215 bytes to 54,018 bytes. Its merged tables dominate the
output, so this change has little effect on that file.

For each comparison, markdown-it rendered both documents with table support.
An HTML parser compared every nonempty text run in order, trimming surrounding
whitespace. All comparisons were equal, including 1,095 runs for the school
workbook. This checks visible text and repetition; it does not independently
prove cell geometry, whitespace fidelity, or full format coverage. Byte savings
are not tokenizer measurements. Extraction status remains partial where the
reader reports unresolved features.

Local outputs, per-file hashes and byte counts, and the comparison script are in
`data/compact-markdown-20261020/`. Original workbooks remain private. Release
binary SHA-256 identities:

- Before: `f1cb97821db4d7f59fe2b6919a4408b0fb081797620b6e6f7eab17044aa557d4`
- After: `8e017d540a9fbb47065c9ef7574a8b126419f8695b59eb3d61f73fd3d35d5742`

Cargo cleanup removed about 3.7 GiB of obsolete commit-check build artifacts.
The active debug/release builds and historical evidence binaries were retained.
Native FONT meanings, older reference identities, and other unresolved legacy
layouts remain outside this change; see the current gap report.
