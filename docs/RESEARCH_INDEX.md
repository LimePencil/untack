# Research and evidence index

Issue and pull request numbers in dated reports refer to private development
records. Paths to artifacts inside the workspace are relative to the repository
root.

The reports below describe their original builds. Font, style and chart-metadata
implementations described here were removed for the agent-context scope on
2026-11-05. Retained source studies are not current reader capabilities.

## Missing original sources

The [November 22 repeated-row search](MISSING_ORIGINAL_SOURCE_FOLLOWUP_20261028.md#native-repeated-row-search-2026-11-22)
records a native repetition in an embedded HanCell workbook, with steps to
reproduce the physical-record inventory from a public sample.

[Missing-original source follow-up — 2026-10-28](MISSING_ORIGINAL_SOURCE_FOLLOWUP_20261028.md)
records two acquired attachments, separate parser classifications and bounded
video/companion-catalog leads. No new native witness or issue closure follows.

## Additional original evidence

[Additional BIFF4 chart original — 2026-10-28](OLDER_CHART_XLMATH_20261028.md)
adds nine charts and verifies all 50 named links from original definitions. No
REFST/multiple-area witness or missing companion name is supplied; the historical
baseline and unresolved-link ledger remain unchanged.

[SpiroChart originals — 2026-10-27](SPIRO_CHART_ORIGINALS_20261027.md)
adds eight BIFF4 originals from independently reconstructed archive ranges,
checks eight exact companion matches and 17,440 saved cell values without evaluation.

## Refactoring evidence

The [full-model comparison](FULL_MODEL_VALIDATION_20261020.md) checks complete
JSON responses for all 1,266 readable paths. All responses are identical.
The [snapshot memory check](SNAPSHOT_MEMORY_20261020.md) records a 39.5% reduction
in peak RSS for the largest workbook. Its full-model comparison also passed.

[Structure and documentation refactor — 2026-10-20](REFACTOR_VALIDATION_20261020.md)
records behavior-preservation checks separately from format coverage campaigns.
The subsequent [full corpus recheck](FULL_CORPUS_REFACTOR_VALIDATION_20261020.md)
confirms all 1,266 historically readable paths still pass.

## Content export

[Literal ampersands in compact export — 2026-10-21](LITERAL_AMPERSANDS_20261021.md)
keeps plain ampersands when no character reference can form, saving 168 / 174
tokens across 717 original exports while preserving complete parsed trees.

[Gregorian cycle date rendering — 2026-10-21](CALENDAR_CYCLES_20261021.md)
removes per-year calendar loops, improving numeric-date export performance with
exhaustive calendar checks and byte-identical output across 717 originals.

[Isolated literal tildes — 2026-10-21](SINGLE_TILDES_20261021.md)
omits redundant escapes in 69 of 702 original exports, preserving complete
parsed trees while saving 184 / 187 tokens. Paired tildes stay protected.

[List markers inside Markdown tables — 2026-10-21](TABLE_LIST_MARKERS_20261021.md)
removes redundant backslashes after the first column, preserving complete parsed
trees across 648 original exports while saving 383 / 212 tokens.

[Deferred hyperlink value comparisons — 2026-10-21](LAZY_LINK_VALUES_20261021.md)
avoids copying large saved values for redundant links, with exact output parity
and a measured improvement on the authored repeated-link workload.

[Repeated hyperlink export text — 2026-10-21](HYPERLINK_DEDUP_20261021.md)
keeps exact link details once per cell despite comments or repeated records,
preserving distinct destinations and canonical link evidence.

[Saved-value export reader — 2026-10-21](SAVED_VALUES_READER_20261021.md)
skips invisible OOXML shared-expression reconstruction in clean Markdown export,
fixing a retained-text budget failure while preserving canonical evidence APIs.

[Compact literal angle escapes — 2026-10-21](ANGLE_ESCAPES_20261021.md)
shortens Markdown punctuation while retaining entities inside merged HTML tables.

[Compact Markdown table separators — 2026-10-21](TABLE_SEPARATORS_20261021.md)
uses shorter delimiter cells while retaining every column and identical
rendered HTML in both tested parsers.

[Compact Markdown table boundaries — 2026-10-21](TABLE_BOUNDARIES_20261021.md)
removes optional outer pipes and trailing empty body slots, saving about 63,600
tokens per measured encoding while retaining identical rendered HTML.

[Compact Markdown table padding — 2026-10-21](TABLE_PADDING_20261021.md)
removes generated cell padding while preserving source whitespace and protecting
terminal backslashes from consuming pipe delimiters.

[Compact HTML cells in Markdown — 2026-10-21](OPTIONAL_CELL_TAGS_20261021.md)
omits redundant cell end tags, saving about 26,500 tokens in each measured
encoding across 576 originals, with identical parsed HTML5 trees.

[Literal URLs and compact identifiers — 2026-10-21](LITERAL_URLS_20261021.md)
fixes GFM URL text corruption in 46 originals and removes redundant identifier
escapes, with source checks and token measurements across 576 exports.

[Batched literal text writes — 2026-10-20](EXPORT_WRITES_20261020.md)
reduces rendering overhead for long text while preserving exact output bytes
and limit diagnostics.

[Compact empty Markdown cells — 2026-10-20](EMPTY_CELLS_20261020.md)
removes redundant padding, saving 161,228 tokens across 461 original exports
with byte-identical rendered HTML.

[Literal Markdown preservation — 2026-10-20](LITERAL_MARKDOWN_20261020.md)
fixes bare list-marker text loss, with source-derived punctuation checks and
identical rendered HTML across 461 originals.

[Compact separated content blocks — 2026-10-20](BLOCK_EXPORT_20261020.md)
removes empty columns locally, with original-content checks on 461 workbooks.

[Compact merged-sheet export — 2026-10-20](MERGED_MARKDOWN_20261020.md) limits
HTML to rows that need spans and records token and geometry checks.

[Compact Markdown export — 2026-10-20](COMPACT_MARKDOWN_20261020.md) records
smaller unmerged tables, literal-text fixes, and original-workbook comparisons.

## Historical implementation and evaluation

Commit `fb8b193` preserves the original extraction-trial scripts. Read
`docs/NEXT_IMPROVEMENTS.md` at that commit to reproduce the
[improvement measurements](NEXT_IMPROVEMENTS_RESULTS.json).

- [Follow-up results](FOLLOWUP_RESULTS.json) and [agent evaluation record](CURRENT_AGENT_EVALUATION.json): frozen follow-up measurements and task review.
- [Validation](VALIDATION.md) and [results](VALIDATION_RESULTS.json): original deterministic release checks.
- [Blind evaluation](EVALUATION.md), [results](EVALUATION_RESULTS.json), [answer template](EVALUATION_ANSWER_TEMPLATE.json), and [agent tasks](AGENT_TASKS.md): frozen task protocol and scores.
- [Improvement measurements](NEXT_IMPROVEMENTS_RESULTS.json) and [table evaluation results](TABLE_EVALUATION_RESULTS.json): genuine-table and agent evaluation evidence.
- [Table usability results](TABLE_USABILITY_RESULTS.json): secondary headers, previews and presentation summaries.
- [Improvement results](IMPROVEMENT_RESULTS.json): earlier implementation measurements.

## Historical readers, exports and performance

- [Reader comparison](READER_COMPARISON.md) and [results](READER_COMPARISON_RESULTS.json).
- [RAG export](RAG_EXPORT.md) and [results](RAG_EXPORT_RESULTS.json).
- [Calamine integration](CALAMINE_INTEGRATION.md) and [results](CALAMINE_INTEGRATION_RESULTS.json).
- [Calamine legacy validation results](CALAMINE_LEGACY_VALIDATION_RESULTS.json).
- [Performance follow-up](PERFORMANCE_FOLLOWUP.md) and [results](PERFORMANCE_RESULTS.json).
- [Profile-guided optimization](PROFILE_OPTIMIZATION.md) and [results](PROFILE_OPTIMIZATION_RESULTS.json).

## Raw logs

Raw historical [table-task logs](table-task-logs/) retain the original workflow outputs. Local original workbooks and private artifacts referenced by reports may require separate acquisition and are not redistributed here.
