# Literal ampersands in compact export — 2026-10-21

Clean Markdown now retains ordinary ampersands when they cannot form character
references. For example, `R&amp;D` becomes `R&D`; guarded URL text can retain its
original query separators. The checked 717-original export set loses 178
redundant entities: 712 bytes and 168 / 174 tokens under `cl100k_base` /
`o200k_base`. Forty-four exports shrink and 673 remain byte-identical, with no
per-file token increases. The [result manifest](LITERAL_AMPERSANDS_20261021.json)
pins the implementation, binaries, measurements and validation artifacts.

## Context and preserved behavior

The renderer keeps every numeric-reference prefix and every semicolon-terminated
ASCII-alphanumeric name candidate protected in Markdown, including unknown names.
Raw HTML tables additionally protect all ASCII-alphanumeric prefixes because
HTML accepts some named references without a semicolon. This follows the distinct
[CommonMark reference grammar](https://spec.commonmark.org/0.31.2/#entity-and-numeric-character-references)
and [HTML character-reference states](https://html.spec.whatwg.org/multipage/parsing.html#character-reference-state).
Other ampersands remain literal, including before whitespace, punctuation and
non-ASCII text, or at the end of a value.

Lookahead examines only the following alphanumeric run. These runs cannot overlap
another ampersand's lookahead, so aggregate work remains linear, without an entity
registry or additional allocation. Existing URL-trigger guards stay in place:
GFM autolinks must not consume generated escapes as part of the saved address.
Merged values remain separated by generated breaks. Literal controls retain their
JSON spelling. Canonical data, source hashes, cursor bindings and table geometry
are unchanged.

## Verification

The independent retained-output transform uses parsed Markdown block boundaries
to distinguish Markdown from raw HTML. Both cmark-gfm and markdown-it, with tables
and strikethrough enabled, produce identical complete HTML5 trees before and
after every changed original export. No text, attributes or structural differences
are normalized away. Original source hashes are checked before and after export.

Authored SpreadsheetML inputs contain 2,406 values on four sheets, including all
2,231 spellings from Python's HTML5 named-reference table, numeric references,
unknown names, long candidates, URLs, email, whitespace and adjacent punctuation.
Independent source-value checks cover every Markdown table row and all 4,812 HTML
rows. Complete before/after trees and canonical models are identical. Eight
negative controls detect altered text, spans or reference interpretation. Two CLI
checks verify the exact output limit and atomic destination preservation one byte
below it.

Separate OOXML inputs retain twelve pairs of values inside full-width merges,
including covered-cell text and encoded literal controls. Both parsers reproduce
the independent expected paragraph text and complete prior trees; four deliberate
mutations are detected. Public regressions also exercise sheet headings, plain
prose, HTML/full-width merges, source immutability and exact byte budgets.

The full canonical comparison covers 1,572 paths: 1,522 readable responses are
identical, three remain locked and 47 remain expected rejections, with zero changes
or failures. Partial models can still contain unresolved-feature diagnostics;
identity does not establish complete format support.

All 32 hyperlink-original exports match the independent transform and complete
trees; six shrink and 26 remain byte-identical. Seven encrypted originals pass
output, exit-status and adjusted receipt checks; two shrink and five remain
byte-identical, saving another 8 / 12 tokens within that encrypted set. These sets
overlap the broader corpus and their file counts should not be added.

The public runner passes 830 Rust tests and 26 Python tests, with 17 private Rust
tests ignored, plus formatting, fixture and documentation-link checks. The
focused export suite passes 42 tests. Private original checks are separate from
the public runner.

## Measurements and reproduction

Alternating complete-export timings include process startup and run after warmup,
without concurrent verification jobs:

| Original workload | Measured pairs | Median before / after | Peak RSS median before / after |
| --- | ---: | ---: | ---: |
| Most affected ampersand original | 100 | 79.033 / 79.507 ms | 13,614 / 12,712 KiB |
| Largest retained Markdown export | 12 | 1,558.768 / 1,545.762 ms | 138,932 / 138,416 KiB |

The first workload is about 0.6% slower and the second about 0.8% faster in this
run. No general speed improvement is claimed. The earlier conservative experiment,
which allowed only non-alphanumeric/non-hash successors in either context, saved
62 tokens in each encoding; distinguishing Markdown from HTML provides the larger
verified reduction above.

Private scripts and artifacts are under `data/literal-ampersands-20261021/`.
`verify_exports.py`, `verify_authored.py`, `verify_merged.py`, `verify_links.py` and
`verify_encrypted_exports.py` retain their source and binary checks. The full-model
runner uses `data/education-native-20261021/combined-manifest.json`; the updated
717-export baseline is `data/literal-ampersands-20261021/export-manifest.json`.
Development-cache cleanup removed 1,193 files / 893.3 MiB while retaining original
inputs and release binaries. Originals are not redistributed. Existing native-format
gaps remain open.

Issue #104 tracks this change.
