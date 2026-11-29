# Pivot-cache field text projections — 2026-10-21

The reader now exposes one-pass decoded text for verified PivotCache field
attributes while retaining their original spelling. An independent source scan
finds one affected clear original in the expanded corpus. Its complete model
matches a source-derived expected patch; all other readable models and all
checked Markdown exports remain unchanged. The [result manifest](PIVOT_CACHE_TEXT_20261021.json)
pins releases, sources, verification scripts and results.

## Evidence and scope

The Youngjin publisher originals include a
cache-field name containing `_x000A_` in
`xl/pivotCache/pivotCacheDefinition1.xml`. The source SHA-256 is
`74950e0887d5a7783283daa5c7c8bd8bc62d0086b8ddbd1d5f5d5e406a3bc1eb`;
the affected field is zero-based index 5 in cache 1. Original bytes remain
unchanged and are not redistributed.

Microsoft's [CacheField reference](https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.spreadsheet.cachefield?view=openxml-3.0.1)
defines `name`, `caption`, `formula` and `propertyName` as ST_Xstring attributes.
Only these unqualified attributes on extracted cache fields receive this
projection. Shared items, cache-record values, other pivot structures, qualified
lookalikes and unknown attributes retain their existing interpretation.

`PivotCacheField.decoded_attributes` contains only changed decoded values. For
example, a stored `Line_x000A_Two` name keeps that exact spelling in `name` and
`attributes`, with `Line\nTwo` in the decoded map. Missing and empty attributes
remain distinct; unchanged text does not allocate a duplicate projection. The
optional map defaults to empty when reading older serialized models.

The decoder processes escaped underscores once, combines valid UTF-16 surrogate
pairs, and preserves malformed sequences and unpaired surrogates. A partially
decoded attribute retains its unresolved spelling and partial-coverage warning.
Keys and decoded values consume the existing retained-text budget.

Raw XML inventory counts escaped attribute/text contexts, including streamed
nodes and unselected compatibility branches. Only fully decoded attributes in
actual extracted fields discharge those contexts. Counts persist across repeated
inventory of a part. Effective text is also checked after compatibility selection,
which can join fragments into a potential escape. Fully handled fields now have
extracted escape coverage; unrelated unsupported contexts still trigger warnings.

Inspect/read expose the map within the existing `pivot_cache_field` item. Its
cache identity, field index and ordering stay stable. Their cursor bindings add
`pivot_text: cache_field_xstring_v1` because bounded metadata projections change;
older continuations require a restart. Find's binding and worksheet matches stay
unchanged. See the [schema](SCHEMA.md#pivot-cache-field-text).

## Verification

| Check | Result |
| --- | --- |
| Full expanded corpus | 1,452 identical models; one independently verified change; zero failures across 1,502 paths |
| Remaining inputs | Three locked; 46 expected rejections |
| Original cache-field census | One changed attribute in one clear original |
| Clear Markdown exports | All 648 byte-identical, totaling 9,179,068 bytes |
| Encrypted exports | All seven outputs, statuses and receipts unchanged |
| Public runner | 825 Rust tests and 24 Python tests pass; 17 private Rust tests ignored |
| Development cache | 1,205 files / 929.3 MiB removed |

The independent census reads original ZIP/XML with Python's ElementTree and
uses a separate regular-expression decoder. It does not derive expectations from
the Rust model. The complete expected witness model adds the one source-derived
projection, updates escape coverage, and removes its obsolete warning. Every
other field must equal the baseline. Nine corruption controls detect changed
projection text, raw typed/attribute values, field identity, source part/hash,
worksheet cells, unrelated diagnostics and coverage parts.

Public regressions cover all four attributes, Korean text, escaped underscores,
NUL, surrogate pairs, invalid sequences, missing/empty/ordinary values, old JSON
loading, source hashes, metadata pagination, model immutability, exact retained
text budgets and cursor compatibility. They also check unknown/namespaced
attributes, nested lookalikes, shared items, raw text, compatibility text joins
and unselected branches. The public runner additionally checks formatting,
fixtures and documentation links. Private original verification is separate.

Alternating measurements ran after compilation and before verification jobs:

| Workload | Pairs after warmup | Median before / after | Peak RSS median before / after |
| --- | ---: | ---: | ---: |
| Affected original, complete extraction | 30 | 7.408 / 7.712 ms | 9,314 / 8,944 KiB |
| Largest retained Markdown export | 12 | 1,248.317 / 1,261.815 ms | 138,832 / 138,360 KiB |

These runs include process startup and output serialization. They measure about
4.1% and 1.1% slower respectively; no speed improvement is claimed. Ordinary
cache-field text avoids an extra string allocation. Release binaries and source
originals remain after development-cache cleanup.

This change does not refresh pivots, calculate aggregates, evaluate formulas,
or establish full pivot/format support. Existing partial diagnostics remain
where applicable. Private scripts and artifacts are under
`data/pivot-cache-text-20261021/`; full comparison uses
`scripts/compare_full_models.py` and the expanded 1,502-path manifest.
Issue #91 tracks the fix.
